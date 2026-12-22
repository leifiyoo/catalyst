mod dialogs;
mod view;

use std::sync::Arc;

use gpui_kit::{
    component::{
        dialog::DialogId,
        input::{EditorState, InputEvent, InputState},
    },
    *,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{design::text, run};

const LIST: &str = "listServerFiles";
const READ: &str = "readServerFile";
const WRITE: &str = "writeServerFile";
const EDIT_LIMIT: usize = 2 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    name: SharedString,
    is_directory: bool,
    size: u64,
    modified_at: String,
    #[serde(skip)]
    folded_name: String,
}

struct OpenFile {
    path: String,
    input: Entity<EditorState>,
    revision: u64,
    saved_revision: u64,
    saved_content: String,
    /// Reading may have replaced bytes that aren't UTF-8; the engine then refuses to save.
    lossy: bool,
    _changes: Subscription,
}

impl OpenFile {
    fn dirty(&self) -> bool {
        self.revision != self.saved_revision
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sort {
    Name,
    Size,
    Modified,
}

pub struct Files {
    app: Arc<catalyst::App>,
    id: String,
    generation: u64,
    dir: String,
    entries: Vec<Entry>,
    visible: Vec<usize>,
    search: Entity<InputState>,
    query: String,
    sort: Sort,
    descending: bool,
    scroll: UniformListScrollHandle,
    load_root: bool,
    listing: bool,
    list_error: Option<(String, String)>,
    reading: Option<String>,
    editor: Option<OpenFile>,
    saving: bool,
    editor_error: Option<String>,
    saved: bool,
    changing: bool,
    dialog: Option<dialogs::FileDialog>,
    close_dialog: Option<DialogId>,
    _search_changes: Subscription,
}

impl Files {
    /// The open folder and file, for the assistant's view of the page.
    pub(super) fn describe(&self) -> String {
        let folder = if self.dir.is_empty() {
            "/"
        } else {
            self.dir.as_str()
        };
        match &self.editor {
            Some(file) => format!(
                "folder /{}, file /{} open in the editor",
                folder.trim_start_matches('/'),
                file.path
            ),
            None => format!("folder /{} (no file open)", folder.trim_start_matches('/')),
        }
    }

    pub fn new(
        app: Arc<catalyst::App>,
        server: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search…"));
        let search_changes = cx.subscribe(&search, |this, search, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = search.read(cx).value().trim().to_lowercase();
                this.filter(true);
                cx.notify();
            }
        });
        Self {
            app,
            id: text(server, "id").into(),
            generation: 0,
            dir: String::new(),
            entries: Vec::new(),
            visible: Vec::new(),
            search,
            query: String::new(),
            sort: Sort::Name,
            descending: false,
            scroll: UniformListScrollHandle::default(),
            load_root: true,
            listing: false,
            list_error: None,
            reading: None,
            editor: None,
            saving: false,
            editor_error: None,
            saved: false,
            changing: false,
            dialog: None,
            close_dialog: None,
            _search_changes: search_changes,
        }
    }

    pub fn dirty(&self, _: &gpui_kit::App) -> bool {
        self.is_dirty()
    }

    fn is_dirty(&self) -> bool {
        self.editor.as_ref().is_some_and(OpenFile::dirty)
    }

    pub fn mutating(&self) -> bool {
        self.saving || self.changing
    }

    pub fn invalidate(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.dir.clear();
        self.entries.clear();
        self.visible.clear();
        self.scroll = UniformListScrollHandle::default();
        self.load_root = true;
        self.listing = false;
        self.list_error = None;
        self.reading = None;
        self.editor = None;
        self.saving = false;
        self.editor_error = None;
        self.saved = false;
        self.changing = false;
        self.close_dialog = self.dialog.take().map(|dialog| dialog.id);
        cx.notify();
    }

    fn ready(&self) -> bool {
        !self.mutating() && self.reading.is_none() && self.dialog.is_none()
    }

    fn browse_ready(&self) -> bool {
        self.ready() && !self.listing && !self.load_root
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query.clear();
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
    }

    fn list(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.listing = true;
        self.list_error = None;
        let generation = self.generation;
        run(
            self.app.clone(),
            LIST,
            json!([self.id, path]),
            window,
            cx,
            move |this, result, window, cx| {
                if this.generation != generation {
                    return;
                }
                this.listing = false;
                match result.and_then(|data| {
                    serde_json::from_value::<Vec<Entry>>(data).map_err(|error| error.to_string())
                }) {
                    Ok(mut entries) => {
                        let changed_dir = this.dir != path;
                        if changed_dir {
                            this.clear_search(window, cx);
                        }
                        this.dir = path;
                        for entry in &mut entries {
                            entry.folded_name = entry.name.to_lowercase();
                        }
                        this.entries = entries;
                        this.sort_entries(changed_dir);
                    }
                    Err(message) => {
                        this.list_error = Some((path, format!("Couldn't list files: {message}")))
                    }
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn sort_entries(&mut self, reset_scroll: bool) {
        let (sort, descending) = (self.sort, self.descending);
        self.entries.sort_unstable_by(|a, b| {
            b.is_directory.cmp(&a.is_directory).then_with(|| {
                let names = || {
                    a.folded_name
                        .cmp(&b.folded_name)
                        .then_with(|| a.name.as_ref().cmp(b.name.as_ref()))
                };
                let order = match sort {
                    Sort::Name => names(),
                    Sort::Size => a.size.cmp(&b.size),
                    Sort::Modified => a.modified_at.cmp(&b.modified_at),
                };
                (if descending { order.reverse() } else { order }).then_with(names)
            })
        });
        self.filter(reset_scroll);
    }

    fn filter(&mut self, reset_scroll: bool) {
        self.visible.clear();
        self.visible.extend(
            self.entries
                .iter()
                .enumerate()
                .filter_map(|(index, entry)| {
                    (self.query.is_empty() || entry.folded_name.contains(&self.query))
                        .then_some(index)
                }),
        );
        if reset_scroll && !self.visible.is_empty() {
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
    }

    fn open(
        &mut self,
        name: &str,
        directory: bool,
        bytes: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.browse_ready() {
            return;
        }
        let path = join(&self.dir, name);
        if directory {
            self.list(path, window, cx);
            return;
        }
        if self
            .editor
            .as_ref()
            .is_some_and(|editor| editor.path == path)
        {
            return;
        }
        let extension = name
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase());
        if bytes > EDIT_LIMIT as u64
            || matches!(
                extension.as_deref(),
                Some("jar" | "zip" | "exe" | "dat" | "lock" | "gz" | "tar")
            )
        {
            self.saved = false;
            self.editor_error = Some(
                if bytes > EDIT_LIMIT as u64 {
                    "The editor can open files up to 2 MB."
                } else {
                    "Binary files can't be opened in the text editor."
                }
                .into(),
            );
            cx.notify();
            return;
        }
        let unknown = !matches!(
            extension.as_deref(),
            None | Some(
                "txt"
                    | "json"
                    | "yml"
                    | "yaml"
                    | "properties"
                    | "log"
                    | "md"
                    | "toml"
                    | "sh"
                    | "bat"
                    | "xml"
                    | "ini"
                    | "cfg"
                    | "conf"
            )
        );
        self.open_or_confirm(path, false, unknown, window, cx);
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ready()
            && let Some(editor) = &self.editor
        {
            self.open_or_confirm(editor.path.clone(), true, false, window, cx);
        }
    }

    fn open_or_confirm(
        &mut self,
        path: String,
        reload: bool,
        unknown: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_dirty() || unknown {
            self.open_dialog(
                dialogs::Intent::Read {
                    path,
                    reload,
                    unknown,
                },
                window,
                cx,
            );
        } else {
            self.read(path, window, cx);
        }
    }

    fn read(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.editor_error = None;
        self.saved = false;
        self.reading = Some(path.clone());
        let generation = self.generation;
        run(
            self.app.clone(),
            READ,
            json!([self.id, path]),
            window,
            cx,
            move |this, result, window, cx| {
                if this.generation != generation {
                    return;
                }
                this.reading = None;
                this.editor_error = match result {
                    Ok(mut value) => match value["content"].take() {
                        Value::String(content) => {
                            let lossy = value["lossy"].as_bool() == Some(true);
                            let input = cx.new(|cx| {
                                EditorState::new(window, cx).default_value(content.clone())
                            });
                            let changes = cx.subscribe(&input, |this, input, event, cx| {
                                if matches!(event, InputEvent::Change)
                                    && let Some(editor) = &mut this.editor
                                    && editor.input == input
                                {
                                    editor.revision += 1;
                                    this.saved = false;
                                    this.editor_error = None;
                                    cx.notify();
                                }
                            });
                            this.editor = Some(OpenFile {
                                path,
                                input,
                                revision: 0,
                                saved_revision: 0,
                                lossy,
                                saved_content: content,
                                _changes: changes,
                            });
                            None
                        }
                        _ => Some("The file did not return any text.".into()),
                    },
                    Err(error) => Some(format!("Couldn't open {path}: {error}")),
                };
                cx.notify();
            },
        );
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A folder that is still loading must not swallow a save.
        if !self.ready() {
            return;
        }
        let Some(editor) = self.editor.as_ref().filter(|editor| editor.dirty()) else {
            return;
        };
        let input = editor.input.read(cx);
        if input.text().len() > EDIT_LIMIT {
            return;
        }
        let content = input.value();
        let args = write_args(&self.id, &editor.path, &content, &editor.saved_content);
        let revision = editor.revision;
        let generation = self.generation;
        self.editor_error = None;
        self.saved = false;
        self.saving = true;
        run(
            self.app.clone(),
            WRITE,
            args,
            window,
            cx,
            move |this, result, window, cx| {
                if this.generation != generation {
                    return;
                }
                this.saving = false;
                match result {
                    Ok(_) => {
                        if let Some(editor) = &mut this.editor {
                            editor.saved_revision = revision;
                            editor.saved_content = content.to_string();
                            this.saved = !editor.dirty();
                        }
                        // A folder opened just before the save is still on its way.
                        if !this.listing {
                            this.list(this.dir.clone(), window, cx);
                        }
                    }
                    Err(error) => {
                        this.editor_error = Some(if error.contains("changed on disk") {
                            "This file changed on disk. Your edits are still here. Use Reload to review the disk version.".into()
                        } else {
                            format!("Couldn't save file: {error}")
                        });
                    }
                }
                cx.notify();
            },
        );
        cx.notify();
    }
}

fn write_args(id: &str, path: &str, draft: &str, original: &str) -> Value {
    json!([id, path, draft, original])
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

fn at_or_below<'a>(path: &'a str, target: &str) -> Option<&'a str> {
    path.strip_prefix(target)
        .filter(|suffix| suffix.is_empty() || suffix.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::{at_or_below, write_args};

    #[::core::prelude::v1::test]
    fn file_save_sends_the_original_text_with_the_draft() {
        let args = write_args(
            "server",
            "server.properties",
            "max-players=20\r\nmotd=Draft\r\n",
            "max-players=20\r\n",
        );
        assert_eq!(args[2], "max-players=20\r\nmotd=Draft\r\n");
        assert_eq!(args[3], "max-players=20\r\n");
    }

    #[::core::prelude::v1::test]
    fn folder_mutations_only_affect_the_target_and_its_descendants() {
        assert_eq!(at_or_below("config", "config"), Some(""));
        assert_eq!(
            at_or_below("config/mods/settings.toml", "config"),
            Some("/mods/settings.toml")
        );
        assert_eq!(at_or_below("config-old/settings.toml", "config"), None);
    }
}
