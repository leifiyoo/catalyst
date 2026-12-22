use crate::desktop::tray::TrayExt;

use gpui_kit::{
    component::{
        Disableable, WindowExt,
        button::ButtonVariants,
        dialog::{Dialog, DialogId},
        input::{InputEvent, InputState},
    },
    prelude::FluentBuilder as _,
    *,
};
use serde_json::json;

use super::{Files, at_or_below, join};
use crate::desktop::{
    admin::naked_input,
    design::{Palette, capsule, column, error, field, row},
    run,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mutation {
    Rename,
    Duplicate,
    Delete,
}

impl Mutation {
    pub(super) const ALL: [Self; 3] = [Self::Rename, Self::Duplicate, Self::Delete];

    fn action(self) -> &'static str {
        match self {
            Self::Rename => "renameServerFile",
            Self::Duplicate => "copyServerFile",
            Self::Delete => "deleteServerFile",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Rename => "Rename",
            Self::Duplicate => "Duplicate",
            Self::Delete => "Delete",
        }
    }
}

pub(super) enum Intent {
    Read {
        path: String,
        reload: bool,
        unknown: bool,
    },
    Mutate {
        kind: Mutation,
        name: SharedString,
        folder: bool,
    },
}

pub(super) struct FileDialog {
    pub(super) id: DialogId,
    intent: Intent,
    name: Option<Entity<InputState>>,
    error: Option<String>,
    _events: Option<Subscription>,
}

impl Files {
    pub(super) fn open_dialog(
        &mut self,
        intent: Intent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.ready() {
            return;
        }
        let initial_name = match &intent {
            Intent::Mutate {
                kind: Mutation::Rename,
                name,
                ..
            } => Some(name.clone()),
            Intent::Mutate {
                kind: Mutation::Duplicate,
                name,
                folder,
            } => Some(copy_name(name, *folder).into()),
            _ => None,
        };
        let name =
            initial_name.map(|name| cx.new(|cx| InputState::new(window, cx).default_value(name)));
        let events = name.as_ref().map(|name| {
            cx.subscribe_in(name, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.submit_dialog(window, cx),
                InputEvent::Change => {
                    if let Some(dialog) = &mut this.dialog
                        && dialog.error.take().is_some()
                    {
                        cx.notify();
                    }
                }
                _ => {}
            })
        });
        let view = cx.weak_entity();
        let id = window.open_tray(cx, move |dialog, _, cx| {
            let Some(view) = view.upgrade() else {
                return dialog;
            };
            view.read(cx)
                .render_file_dialog(dialog, view.downgrade(), cx)
        });
        if let Some(name) = name.clone() {
            cx.defer_in(window, move |_, window, cx| {
                name.update(cx, |input, cx| {
                    input.focus(window, cx);
                    input.select_all(window, cx);
                });
            });
        }
        self.dialog = Some(FileDialog {
            id,
            intent,
            name,
            error: None,
            _events: events,
        });
        cx.notify();
    }

    fn close_file_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.changing
            && let Some(dialog) = self.dialog.take()
        {
            window.close_dialog_by_id(dialog.id, cx);
            cx.notify();
        }
    }

    fn submit_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.changing {
            return;
        }
        let Some(dialog) = &self.dialog else {
            return;
        };
        let (kind, name) = match &dialog.intent {
            Intent::Read { path, .. } => {
                let path = path.clone();
                self.close_file_dialog(window, cx);
                self.read(path, window, cx);
                return;
            }
            Intent::Mutate { kind, name, .. } => (*kind, name),
        };
        let source = join(&self.dir, name);
        let destination = if let Some(input) = &dialog.name {
            let value = input.read(cx).value();
            let candidate = value.trim();
            if !valid_basename(candidate) {
                self.dialog_error(
                    "Enter a name without slashes or other reserved characters.",
                    cx,
                );
                return;
            }
            if kind == Mutation::Rename && candidate == name.as_ref() {
                self.close_file_dialog(window, cx);
                return;
            }
            if self.entries.iter().any(|entry| {
                !(kind == Mutation::Rename && entry.name == *name)
                    && names_match(&entry.name, candidate)
            }) {
                self.dialog_error(
                    "An item already has that name. Choose a different name.",
                    cx,
                );
                return;
            }
            Some(candidate.to_owned())
        } else {
            None
        };
        let args = match &destination {
            Some(destination) => json!([self.id, source, destination]),
            None => json!([self.id, source]),
        };
        self.changing = true;
        if let Some(dialog) = &mut self.dialog {
            dialog.error = None;
        }
        let generation = self.generation;
        run(
            self.app.clone(),
            kind.action(),
            args,
            window,
            cx,
            move |this, result, window, cx| {
                if this.generation != generation {
                    return;
                }
                this.changing = false;
                match result {
                    Ok(_) => {
                        if let Some(editor) = &mut this.editor
                            && let Some(suffix) = at_or_below(&editor.path, &source)
                        {
                            match (kind, destination) {
                                (Mutation::Rename, Some(destination)) => {
                                    editor.path =
                                        format!("{}{suffix}", join(&this.dir, &destination));
                                }
                                (Mutation::Delete, _) => {
                                    this.editor = None;
                                    this.editor_error = None;
                                    this.saved = false;
                                }
                                _ => {}
                            }
                        }
                        this.close_file_dialog(window, cx);
                        this.list(this.dir.clone(), window, cx);
                    }
                    Err(message) => this.dialog_error(
                        format!("Couldn't {}: {message}", kind.label().to_ascii_lowercase()),
                        cx,
                    ),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn dialog_error(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        if let Some(dialog) = &mut self.dialog {
            dialog.error = Some(message.into());
            cx.notify();
        }
    }

    fn render_file_dialog(&self, dialog: Dialog, view: WeakEntity<Self>, cx: &App) -> Dialog {
        let Some(state) = &self.dialog else {
            return dialog;
        };
        let dirty = self.is_dirty();
        let p = Palette::of(cx);
        let (title, label, destructive, content) = match &state.intent {
            Intent::Read {
                path,
                reload,
                unknown,
            } => (
                if *reload {
                    "Reload File?"
                } else {
                    "Open File?"
                }
                .to_owned(),
                if *reload && dirty {
                    "Discard and Reload"
                } else if dirty {
                    "Discard and Open"
                } else {
                    "Open File"
                }
                .to_owned(),
                dirty,
                column()
                    .gap_2()
                    .child(div().text_color(p.muted).child(path.clone()))
                    .when(*unknown, |el| {
                        el.child("This file type may not contain plain text.")
                    })
                    .when(dirty, |el| {
                        el.child("Unsaved changes will be discarded if the file opens.")
                    }),
            ),
            Intent::Mutate { kind, name, folder } => {
                let target = if *folder { "Folder" } else { "File" };
                let label = format!("{} {target}", kind.label());
                let mut content = column().gap_2();
                if let Some(input) = &state.name {
                    let name_label = if *kind == Mutation::Rename {
                        "New Name"
                    } else {
                        "Copy Name"
                    };
                    content = content
                        .child(
                            div()
                                .text_color(p.muted)
                                .child(format!("Current name: {name}")),
                        )
                        .child(field(
                            name_label,
                            naked_input(input, cx)
                                .aria_label(name_label)
                                .disabled(self.changing),
                            cx,
                        ));
                } else {
                    content = content.child(if *folder {
                        format!("Permanently delete “{name}” and everything inside it?")
                    } else {
                        format!("Permanently delete “{name}”?")
                    });
                    if dirty
                        && self.editor.as_ref().is_some_and(|editor| {
                            at_or_below(&editor.path, &join(&self.dir, name)).is_some()
                        })
                    {
                        content =
                            content.child("This will also discard unsaved changes in the editor.");
                    }
                }
                (
                    if *kind == Mutation::Delete {
                        format!("{label}?")
                    } else {
                        label.clone()
                    },
                    label,
                    *kind == Mutation::Delete,
                    content,
                )
            }
        };
        let cancel = view.clone();
        let escape = view.clone();
        let submit = capsule("confirm-file-action").label(label);
        let submit = if destructive {
            submit.danger()
        } else {
            submit.primary()
        };
        dialog
            .title(title)
            .width(px(430.))
            .close_button(false)
            .overlay_closable(false)
            .keyboard(!self.changing)
            // Enter would close the dialog behind this view's back and leave the page
            // waiting for it. A name field submits through its own Enter event.
            .on_ok(|_, _, _| false)
            .on_cancel(move |_, _, cx| {
                escape
                    .update(cx, |this, cx| {
                        if this.changing {
                            return false;
                        }
                        this.dialog = None;
                        cx.notify();
                        true
                    })
                    .unwrap_or(true)
            })
            .child(
                content.children(
                    state
                        .error
                        .as_ref()
                        .map(|message| error(message.clone(), cx)),
                ),
            )
            .footer(
                row()
                    .gap_2()
                    .justify_end()
                    .child(
                        capsule("cancel-file-action")
                            .label("Cancel")
                            .disabled(self.changing)
                            .on_click(move |_, window, cx| {
                                let _ = cancel
                                    .update(cx, |this, cx| this.close_file_dialog(window, cx));
                            }),
                    )
                    .child(
                        submit
                            .loading(self.changing)
                            .disabled(self.changing)
                            .on_click(move |_, window, cx| {
                                let _ = view.update(cx, |this, cx| this.submit_dialog(window, cx));
                            }),
                    ),
            )
    }
}

fn copy_name(name: &str, directory: bool) -> String {
    if !directory
        && let Some((stem, ext)) = name.rsplit_once('.')
        && !stem.is_empty()
    {
        format!("{stem}_copy.{ext}")
    } else {
        format!("{name}_copy")
    }
}

fn names_match(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

fn valid_basename(name: &str) -> bool {
    !name.is_empty()
        && !matches!(name, "." | "..")
        && !name.ends_with('.')
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !name.chars().any(char::is_control)
}
