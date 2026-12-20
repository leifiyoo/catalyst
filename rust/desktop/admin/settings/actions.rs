use crate::desktop::tray::TrayExt;

use super::*;

impl Admin {
    pub(super) fn open_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.opening_folder {
            return;
        }
        self.settings.opening_folder = true;
        self.settings.detail_feedback = Feedback::None;
        self.request(
            "openServerFolder",
            json!([self.id()]),
            window,
            cx,
            |this, result, _, _| {
                this.settings.opening_folder = false;
                if let Err(message) = result {
                    this.settings.detail_feedback = Feedback::fail("open server folder", message);
                }
            },
        );
    }

    pub(super) fn choose_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.file_operation() || self.restoring() {
            return;
        }
        self.settings.file_operation = Some(FileOperation::ChooseExport);
        self.settings.detail_feedback = Feedback::None;
        self.request(
            "pickExportPath",
            json!([text(&self.server, "name")]),
            window,
            cx,
            |this, result, window, cx| {
                this.settings.file_operation = None;
                match result {
                    Ok(Value::String(path)) => this.export(path, window, cx),
                    Ok(_) => {}
                    Err(message) => {
                        this.settings.detail_feedback =
                            Feedback::fail("open the export dialog", message)
                    }
                }
            },
        );
    }

    pub(super) fn export(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.file_operation = Some(FileOperation::Export);
        self.request(
            "exportServer",
            json!([self.id(), path]),
            window,
            cx,
            move |this, result, _, _| {
                this.settings.file_operation = None;
                this.settings.detail_feedback = match result {
                    Ok(mut data) => {
                        this.settings.exported_path = Some(match data["path"].take() {
                            Value::String(path) => path,
                            _ => path,
                        });
                        Feedback::Saved("Server exported.")
                    }
                    Err(message) => Feedback::fail("export server", message),
                };
            },
        );
    }

    pub(super) fn confirm_delete_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.can_change_files().is_err() {
            return;
        }
        let target = cx.weak_entity();
        let generation = self.generation;
        let name = text(&self.server, "name").to_owned();
        let input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&input, window, |_, _, event, window, _| {
            if matches!(event, InputEvent::Change) {
                window.refresh();
            }
        })
        .detach();
        window.open_tray(cx, move |dialog, _, cx| {
            let ready = input.read(cx).value().as_ref() == name.as_str();
            let target = target.clone();
            let input = input.clone();
            dialog.title("Delete Server?").close_button(false).overlay_closable(false)
                .child(format!("Permanently delete “{name}” and its files, logs and backups? This can't be undone."))
                .child(field("Type the Server Name to Confirm", naked_input(&input, cx).aria_label("Type the server name to confirm"), cx))
                .footer(row().justify_end().gap_2().child(cancel_dialog())
                    .child(capsule("delete-server").danger().label("Delete Server").disabled(!ready)
                        .on_click(move |_, window, cx| {
                            let _ = target.update(cx, |this, cx| {
                                if this.generation == generation && input.read(cx).value().as_ref() == text(&this.server, "name") {
                                    window.close_dialog(cx);
                                    this.delete_server(window, cx);
                                }
                            });
                        })))
        });
    }

    pub(super) fn delete_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(message) = self.can_change_files() {
            self.settings.delete_feedback = Feedback::Error(message.into());
            cx.notify();
            return;
        }
        self.settings.file_operation = Some(FileOperation::Delete);
        self.settings.delete_feedback = Feedback::None;
        self.request(
            "deleteServer",
            json!([self.id()]),
            window,
            cx,
            |this, result, _, _| {
                this.settings.file_operation = None;
                this.settings.delete_feedback = match result {
                    Ok(_) => Feedback::Saved("Server deleted."),
                    Err(message) => Feedback::fail("delete server", message),
                };
            },
        );
    }
}
