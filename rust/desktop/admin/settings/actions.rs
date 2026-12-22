use crate::desktop::tray::TrayExt;

use super::*;

impl Admin {
    /// Picks a picture and makes it the server icon, here and in Minecraft's server list.
    pub(super) fn choose_icon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.choosing_icon {
            return;
        }
        self.settings.choosing_icon = true;
        self.settings.detail_feedback = Feedback::None;
        cx.notify();
        self.request(
            "pickServerIcon",
            json!([]),
            window,
            cx,
            |this, result, window, cx| match result {
                Ok(Value::String(path)) => {
                    let id = this.id().to_owned();
                    this.request(
                        "setServerIcon",
                        json!([id, path]),
                        window,
                        cx,
                        |this, result, _, cx| {
                            this.settings.choosing_icon = false;
                            match result {
                                Ok(record) if record.is_object() => this.server = record,
                                Ok(_) => {}
                                Err(message) => {
                                    this.settings.detail_feedback =
                                        Feedback::fail("set the icon", message)
                                }
                            }
                            cx.notify();
                        },
                    );
                }
                Ok(_) => {
                    this.settings.choosing_icon = false;
                    cx.notify();
                }
                Err(message) => {
                    this.settings.choosing_icon = false;
                    this.settings.detail_feedback =
                        Feedback::fail("open the picture dialog", message);
                    cx.notify();
                }
            },
        );
    }

    pub(super) fn clear_icon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id().to_owned();
        self.request(
            "clearServerIcon",
            json!([id]),
            window,
            cx,
            |this, result, _, cx| {
                match result {
                    Ok(record) if record.is_object() => this.server = record,
                    Ok(_) => {}
                    Err(message) => {
                        this.settings.detail_feedback = Feedback::fail("remove the icon", message)
                    }
                }
                cx.notify();
            },
        );
    }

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
        if self.settings.file_operation() || self.files_mutating || self.backups.working() {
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
                // Enter in the name field must not dismiss the dialog as if it had worked.
                .on_ok(|_, _, _| false)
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
