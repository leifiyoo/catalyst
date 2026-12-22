use crate::{
    app::{Tui, View},
    server::Tab,
    ui::{self, ACCENT, Modal, bytes, dim, list},
};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    prelude::*,
    widgets::Paragraph,
};
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Default)]
pub struct Files {
    path: String,
    entries: Vec<Value>,
    selected: usize,
    editor: Option<Editor>,
    opening: bool,
}

pub struct Editor {
    path: String,
    lines: Vec<Vec<char>>,
    row: usize,
    col: usize,
    top: usize,
    left: usize,
    /// Whether each line break is a Windows one, so a save changes only what was edited.
    breaks: Vec<bool>,
    /// Bytes that are not UTF-8 were already replaced for display; saving would lose them.
    read_only: bool,
    dirty: bool,
    quitting: bool,
    expected: String,
    revision: usize,
    saving: bool,
    conflicted: bool,
}

impl Editor {
    fn new(path: String, content: &str, read_only: bool) -> Self {
        let mut lines: Vec<Vec<char>> = content
            .split('\n')
            .map(|line| line.chars().collect())
            .collect();
        let last = lines.len() - 1;
        let breaks = lines[..last]
            .iter_mut()
            .map(|line| line.pop_if(|ch| *ch == '\r').is_some())
            .collect();
        Self {
            path,
            lines,
            row: 0,
            col: 0,
            top: 0,
            left: 0,
            breaks,
            read_only,
            dirty: false,
            quitting: false,
            expected: content.to_owned(),
            revision: 0,
            saving: false,
            conflicted: false,
        }
    }

    fn text(&self) -> String {
        let mut text = String::new();
        for (index, line) in self.lines.iter().enumerate() {
            text.extend(line);
            match self.breaks.get(index) {
                Some(true) => text.push_str("\r\n"),
                Some(false) => text.push('\n'),
                None => {}
            }
        }
        text
    }

    fn clamp(&mut self) {
        self.col = self.col.min(self.lines[self.row].len());
    }

    fn key(&mut self, key: &KeyEvent) {
        self.quitting = false;
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Up if self.row > 0 => {
                self.row -= 1;
                self.clamp();
            }
            KeyCode::Down if self.row + 1 < self.lines.len() => {
                self.row += 1;
                self.clamp();
            }
            KeyCode::PageUp => {
                self.row = self.row.saturating_sub(15);
                self.clamp();
            }
            KeyCode::PageDown => {
                self.row = (self.row + 15).min(self.lines.len() - 1);
                self.clamp();
            }
            KeyCode::Left => {
                if self.col > 0 {
                    self.col -= 1;
                } else if self.row > 0 {
                    self.row -= 1;
                    self.col = self.lines[self.row].len();
                }
            }
            KeyCode::Right => {
                if self.col < self.lines[self.row].len() {
                    self.col += 1;
                } else if self.row + 1 < self.lines.len() {
                    self.row += 1;
                    self.col = 0;
                }
            }
            KeyCode::Home => self.col = 0,
            KeyCode::End => self.col = self.lines[self.row].len(),
            KeyCode::Enter => {
                let rest = self.lines[self.row].split_off(self.col);
                let crlf = self.breaks.get(self.row).or(self.breaks.last());
                let crlf = crlf.copied().unwrap_or(false);
                self.breaks.insert(self.row, crlf);
                self.row += 1;
                self.lines.insert(self.row, rest);
                self.col = 0;
                self.edited();
            }
            KeyCode::Backspace => {
                if self.row == 0 && self.col == 0 {
                    return;
                }
                if self.col > 0 {
                    self.col -= 1;
                    self.lines[self.row].remove(self.col);
                } else {
                    let line = self.lines.remove(self.row);
                    self.row -= 1;
                    self.breaks.remove(self.row);
                    self.col = self.lines[self.row].len();
                    self.lines[self.row].extend(line);
                }
                self.edited();
            }
            KeyCode::Delete => {
                if self.col < self.lines[self.row].len() {
                    self.lines[self.row].remove(self.col);
                } else if self.row + 1 < self.lines.len() {
                    let next = self.lines.remove(self.row + 1);
                    self.breaks.remove(self.row);
                    self.lines[self.row].extend(next);
                } else {
                    return;
                }
                self.edited();
            }
            KeyCode::Tab => {
                for _ in 0..2 {
                    self.lines[self.row].insert(self.col, ' ');
                    self.col += 1;
                }
                self.edited();
            }
            KeyCode::Char(ch) if !control || key.modifiers.contains(KeyModifiers::ALT) => {
                self.lines[self.row].insert(self.col, ch);
                self.col += 1;
                self.edited();
            }
            _ => {}
        }
    }

    /// Scrolls sideways so that the cursor stays inside `width` columns.
    fn follow_cursor(&mut self, width: usize) {
        let mut used = 0;
        let first = self.lines[self.row][..self.col]
            .iter()
            .rposition(|ch| {
                used += ui::char_width(*ch);
                used >= width
            })
            .map_or(0, |index| index + 1);
        self.left = if first == 0 {
            0
        } else {
            self.left.clamp(first, self.col)
        };
    }

    fn edited(&mut self) {
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
    }
}

/// The terminal drops tabs and other control characters, which would shift the cursor.
fn printable(chars: &[char]) -> String {
    chars
        .iter()
        .map(|ch| if ch.is_control() { ' ' } else { *ch })
        .collect()
}

impl Files {
    pub fn typing(&self) -> bool {
        self.editor.is_some()
    }

    pub fn dirty(&self) -> bool {
        self.editor.as_ref().is_some_and(|editor| editor.dirty)
    }
}

fn join(base: &str, name: &str) -> String {
    if base.is_empty() {
        name.to_owned()
    } else {
        format!("{base}/{name}")
    }
}

impl Tui {
    pub fn files_enter(&mut self) {
        self.files_load();
    }

    pub fn files_refresh(&mut self) {
        if self
            .server
            .as_ref()
            .is_some_and(|s| s.files.editor.is_none() && self.modal.is_none())
        {
            self.files_load();
        }
    }

    fn files_load(&mut self) {
        let id = self.sid();
        let path = self
            .server
            .as_ref()
            .map(|s| s.files.path.clone())
            .unwrap_or_default();
        self.load(
            "listServerFiles",
            json!([id.clone(), path.clone()]),
            move |t, r| {
                let Some(s) = t
                    .server
                    .as_mut()
                    .filter(|s| s.id == id && s.files.path == path)
                else {
                    return;
                };
                // Entries of another folder must not stay selectable under this path.
                let (entries, error) = match r {
                    Ok(Value::Array(entries)) => (entries, None),
                    Ok(_) => (Vec::new(), Some("Could not read this folder.".to_owned())),
                    Err(error) => (Vec::new(), Some(error)),
                };
                s.files.selected = s.files.selected.min(entries.len().saturating_sub(1));
                s.files.entries = entries;
                if let Some(error) = error {
                    t.fail(error);
                }
            },
        );
    }

    fn files_open(&mut self, path: String) {
        let Some(s) = &mut self.server else {
            return;
        };
        s.files.opening = true;
        let instance = s.instance.clone();
        let args = json!([s.id, path]);
        self.run("readServerFile", args, move |t, r| {
            let Some(s) = t
                .server
                .as_mut()
                .filter(|s| Arc::ptr_eq(&s.instance, &instance))
            else {
                return;
            };
            s.files.opening = false;
            match r {
                Ok(value) => match value["content"].as_str() {
                    Some(content) => {
                        let lossy = value["lossy"].as_bool() == Some(true);
                        s.files.editor = Some(Editor::new(path, content, lossy));
                    }
                    None => t.fail("Could not read the file contents."),
                },
                Err(error) => t.fail(error),
            }
        });
    }

    fn files_save(&mut self, overwrite: bool) {
        let Some(s) = &mut self.server else {
            return;
        };
        let Some(editor) = s.files.editor.as_mut().filter(|editor| !editor.saving) else {
            return;
        };
        let instance = s.instance.clone();
        let text = editor.text();
        let revision = editor.revision;
        let mut args = json!([s.id, editor.path, text]);
        if !overwrite {
            args.as_array_mut().unwrap().push(json!(editor.expected));
        }
        editor.quitting = false;
        editor.saving = true;
        self.run("writeServerFile", args, move |t, r| {
            let Some(s) = t
                .server
                .as_mut()
                .filter(|s| Arc::ptr_eq(&s.instance, &instance))
            else {
                return;
            };
            let Some(editor) = &mut s.files.editor else {
                return;
            };
            editor.saving = false;
            match r {
                Ok(_) => {
                    editor.expected = text;
                    editor.conflicted = false;
                    editor.dirty = editor.revision != revision;
                    t.notify("Saved");
                }
                Err(error) if error.contains("changed on disk") => {
                    editor.conflicted = true;
                    if t.view == View::Server && s.tab == Tab::Files && t.modal.is_none() {
                        t.files_conflict();
                    } else {
                        t.notify("File changed on disk · Ctrl-S for options");
                    }
                }
                Err(error) => t.fail(error),
            }
        });
    }

    fn files_conflict(&mut self) {
        self.modal = Some(Modal::select(
            "File changed on disk",
            vec![
                "Keep your draft".into(),
                "Overwrite with your draft".into(),
                "Reload and discard your draft".into(),
            ],
            |t, choice| {
                if choice == 1 {
                    t.files_save(true);
                } else if choice == 2
                    && let Some(editor) = t.server.as_ref().and_then(|s| s.files.editor.as_ref())
                {
                    t.files_open(editor.path.clone());
                }
            },
        ));
    }

    fn files_op(
        &mut self,
        action: &'static str,
        path: String,
        argument: Value,
        done: &'static str,
    ) {
        let id = self.sid();
        self.run(action, json!([id, path, argument]), move |t, r| {
            t.report(r, done);
            t.files_load();
        });
    }

    pub fn files_key(&mut self, key: &KeyEvent) -> bool {
        let Some(server) = self.server.as_mut() else {
            return false;
        };
        let files = &mut server.files;
        if files.opening {
            // A file on a hanging drive may never open, so the way out stays usable.
            return !matches!(key.code, KeyCode::Esc | KeyCode::Tab | KeyCode::BackTab);
        }
        if let Some(editor) = files.editor.as_mut() {
            match key.code {
                KeyCode::Char('s')
                    if key.modifiers.contains(KeyModifiers::CONTROL) && !editor.read_only =>
                {
                    if !editor.saving {
                        if editor.conflicted {
                            editor.quitting = false;
                            self.files_conflict();
                        } else {
                            self.files_save(false);
                        }
                    }
                }
                KeyCode::Esc if editor.saving => self.notify("Wait for the file save to finish."),
                KeyCode::Esc => {
                    if editor.dirty && !editor.quitting {
                        editor.quitting = true;
                        self.notify("Unsaved · Esc again discards");
                    } else {
                        files.editor = None;
                    }
                }
                KeyCode::Up
                | KeyCode::Down
                | KeyCode::Left
                | KeyCode::Right
                | KeyCode::PageUp
                | KeyCode::PageDown
                | KeyCode::Home
                | KeyCode::End => editor.key(key),
                _ if editor.read_only => {
                    self.notify("Read-only: this file is not UTF-8 text");
                }
                _ => editor.key(key),
            }
            return true;
        }
        let len = files.entries.len();
        if ui::mv(&mut files.selected, len, key) {
            return true;
        }
        let entry = files.entries.get(files.selected).cloned();
        let path = files.path.clone();
        match key.code {
            KeyCode::Enter => {
                let Some(entry) = entry else { return true };
                let target = join(&path, &ui::text(&entry, "name"));
                if entry["isDirectory"].as_bool() == Some(true) {
                    files.path = target;
                    files.selected = 0;
                    files.entries.clear();
                    self.files_load();
                } else {
                    self.files_open(target);
                }
            }
            KeyCode::Backspace => {
                if !path.is_empty() {
                    files.path = path
                        .rsplit_once('/')
                        .map(|(parent, _)| parent.to_owned())
                        .unwrap_or_default();
                    files.selected = 0;
                    files.entries.clear();
                    self.files_load();
                }
            }
            KeyCode::Char('r') => self.files_load(),
            KeyCode::Char('n') => {
                self.modal = Some(Modal::input("New file", "File name", "", move |t, name| {
                    if name.is_empty() {
                        return;
                    }
                    let target = join(&path, &name);
                    let Some(s) = &mut t.server else {
                        return;
                    };
                    s.files.opening = true;
                    let instance = s.instance.clone();
                    let args = json!([s.id, target]);
                    t.run("createServerFile", args, move |t, r| {
                        let Some(s) = t
                            .server
                            .as_mut()
                            .filter(|s| Arc::ptr_eq(&s.instance, &instance))
                        else {
                            return;
                        };
                        s.files.opening = false;
                        if r.is_ok() {
                            t.files_load();
                            t.files_open(target);
                        } else if let Err(error) = r {
                            t.fail(error);
                        }
                    });
                }));
            }
            KeyCode::Char('d') | KeyCode::Delete => {
                let Some(entry) = entry else { return true };
                let name = ui::text(&entry, "name");
                let target = join(&path, &name);
                self.modal = Some(Modal::confirm(
                    "Delete",
                    format!("Delete {name} permanently?"),
                    move |t| {
                        t.files_op("deleteServerFile", target, Value::Null, "Deleted");
                    },
                ));
            }
            KeyCode::Char('m') | KeyCode::Char('c') => {
                let Some(entry) = entry else { return true };
                let name = ui::text(&entry, "name");
                let copy = key.code == KeyCode::Char('c');
                let target = join(&path, &name);
                self.modal = Some(Modal::input(
                    if copy { "Copy to" } else { "Rename to" },
                    "New name in the same folder",
                    name,
                    move |t, new| {
                        if new.is_empty() {
                            return;
                        }
                        let action = if copy {
                            "copyServerFile"
                        } else {
                            "renameServerFile"
                        };
                        t.files_op(
                            action,
                            target,
                            json!(new),
                            if copy { "Copied" } else { "Renamed" },
                        );
                    },
                ));
            }
            _ => return false,
        }
        true
    }

    pub fn files_draw(&mut self, frame: &mut Frame, area: Rect) {
        let Some(server) = self.server.as_mut() else {
            return;
        };
        let files = &mut server.files;
        if let Some(editor) = files.editor.as_mut() {
            let title = format!(
                "{}{}  Ln {}, Col {}  ({} · Esc close)",
                editor.path,
                if editor.dirty { " ●" } else { "" },
                editor.row + 1,
                editor.col + 1,
                if editor.read_only {
                    "read-only"
                } else {
                    "Ctrl-S save"
                }
            );
            let block = ui::block(title);
            let inner = block.inner(area);
            frame.render_widget(block, area);
            if inner.is_empty() {
                return;
            }
            let height = usize::from(inner.height);
            if editor.row < editor.top {
                editor.top = editor.row;
            }
            if editor.row >= editor.top + height {
                editor.top = editor.row + 1 - height;
            }
            let number_width = editor.lines.len().to_string().len();
            let width = usize::from(inner.width).saturating_sub(number_width + 1);
            editor.follow_cursor(width);
            let left = editor.left;
            let lines: Vec<Line> = editor
                .lines
                .iter()
                .enumerate()
                .skip(editor.top)
                .take(height)
                .map(|(index, line)| {
                    Line::from(vec![
                        Span::styled(format!("{:>number_width$} ", index + 1), dim()),
                        Span::raw(printable(
                            &line[left.min(line.len())..(left + width).min(line.len())],
                        )),
                    ])
                })
                .collect();
            frame.render_widget(Paragraph::new(lines), inner);
            let prefix = printable(&editor.lines[editor.row][left..editor.col]);
            let offset = number_width + 1 + ui::width(&prefix);
            let x = inner.x + offset.min(usize::from(inner.width - 1)) as u16;
            let y = inner.y + (editor.row - editor.top) as u16;
            frame.set_cursor_position((x, y));
            return;
        }
        let rows: Vec<Line> = files
            .entries
            .iter()
            .map(|entry| {
                let directory = entry["isDirectory"].as_bool() == Some(true);
                let name = ui::text(entry, "name");
                Line::from(vec![if directory {
                    Span::styled(
                        format!("{name}/"),
                        Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
                    )
                } else {
                    Span::raw(name)
                }])
                .tap_size(entry, directory)
            })
            .collect();
        let title = format!("/{}", files.path);
        if rows.is_empty() {
            ui::notice(frame, &title, "This folder is empty.", area);
        } else {
            list(frame, area, &title, rows, files.selected);
        }
    }
}

trait TapSize {
    fn tap_size(self, entry: &Value, directory: bool) -> Self;
}

impl TapSize for Line<'static> {
    fn tap_size(mut self, entry: &Value, directory: bool) -> Self {
        let name_len: usize = self.spans.iter().map(|s| s.content.chars().count()).sum();
        let pad = 44usize.saturating_sub(name_len);
        self.spans.push(Span::raw(" ".repeat(pad)));
        if !directory {
            self.spans.push(Span::styled(
                bytes(entry["size"].as_u64().unwrap_or(0)),
                dim(),
            ));
        }
        self
    }
}
