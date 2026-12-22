use crate::desktop::tray::TrayExt;

use super::*;

impl Admin {
    pub(super) fn new_backup_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.backups.working() || self.settings.deleting() {
            return;
        }
        let target = cx.weak_entity();
        let generation = self.generation;
        let input = self.backups.backup_name.clone();
        let autofocus = std::cell::Cell::new(true);
        window.open_tray(cx, move |dialog, window, cx| {
            if autofocus.replace(false) {
                input.focus_handle(cx).focus(window, cx);
            }
            let target = target.clone();
            dialog
                .title("Create Backup")
                .close_button(false)
                .overlay_closable(false)
                .child(field(
                    "Backup Name (Optional)",
                    naked_input(&input, cx).aria_label("Backup name"),
                    cx,
                ))
                .footer(
                    row().justify_end().gap_2().child(cancel_dialog()).child(
                        capsule("create-backup")
                            .primary()
                            .label("Create Backup")
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                let _ = target.update(cx, |this, cx| {
                                    if this.generation == generation {
                                        this.create_backup(window, cx);
                                    }
                                });
                            }),
                    ),
                )
        });
    }

    pub(super) fn create_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.backups.backup_name.read(cx).value();
        let name = name.trim();
        self.perform_backup(
            Operation::Create,
            (!name.is_empty()).then_some(name),
            window,
            cx,
        );
    }

    pub(super) fn restore_block(&self) -> Option<&'static str> {
        if !self.stopped() {
            return Some("Stop the server before restoring a backup.");
        }
        self.can_change_files().err()
    }

    pub(super) fn confirm_backup(
        &mut self,
        operation: Operation,
        filename: String,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let generation = self.generation;
        let (title, message, label) = if operation == Operation::Restore {
            (
                "Restore Backup?",
                format!(
                    "Catalyst will validate “{name}”, create a safety backup and replace the current server files."
                ),
                "Create Safety Backup and Restore",
            )
        } else {
            (
                "Delete Backup?",
                format!("Permanently delete “{name}”? This can't be undone."),
                "Delete Backup",
            )
        };
        confirm(
            window,
            cx,
            title,
            message,
            label,
            move |this, window, cx| {
                if this.generation == generation {
                    this.perform_backup(operation, Some(&filename), window, cx);
                }
            },
        );
    }

    pub(super) fn perform_backup(
        &mut self,
        operation: Operation,
        arg: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(message) = if operation == Operation::Restore {
            self.restore_block()
        } else if self.backups.working() || self.settings.deleting() {
            Some("Wait for the current operation to finish.")
        } else {
            None
        } {
            self.backups.operation_feedback = Feedback::Error(message.into());
            cx.notify();
            return;
        }
        self.backups.operation = Some(operation);
        self.backups.operation_feedback = Feedback::None;
        self.backups.revision = self.backups.revision.wrapping_add(1);
        self.request(
            operation.action(),
            json!([self.id(), arg]),
            window,
            cx,
            move |this, result, window, cx| {
                let backup = &mut this.backups;
                backup.operation = None;
                backup.progress = None;
                backup.cancel_pending = false;
                backup.cancelling = false;
                backup.revision = backup.revision.wrapping_add(1);
                backup.list_stale = true;
                let restored = operation == Operation::Restore && result.is_ok();
                backup.operation_feedback = match result {
                    Ok(_) => Feedback::Saved(match operation {
                        Operation::Create => {
                            backup
                                .backup_name
                                .update(cx, |input, cx| input.set_value("", window, cx));
                            "Backup created."
                        }
                        Operation::Restore => {
                            "Backup restored. The safety backup is listed in History."
                        }
                        Operation::Delete => "Backup deleted.",
                    }),
                    Err(error)
                        if operation == Operation::Create
                            && error.eq_ignore_ascii_case("backup cancelled") =>
                    {
                        Feedback::Saved("Backup cancelled.")
                    }
                    Err(error)
                        if operation == Operation::Restore && error == "Restore cancelled" =>
                    {
                        Feedback::Saved("Restore cancelled.")
                    }
                    Err(message) => Feedback::fail(operation.phrase(), message),
                };
                if restored {
                    this.restore_finished(window, cx);
                }
                this.refresh_backup_history(window, cx);
                this.schedule_status_poll(window, cx);
            },
        );
        if operation != Operation::Delete {
            self.read_backup_status(window, cx);
        }
    }

    pub(super) fn cancel_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.backups.cancelling || self.backups.cancel_pending || self.backups.progress.is_none()
        {
            return;
        }
        self.backups.cancelling = true;
        let revision = self.backups.revision;
        self.request(
            "cancelBackup",
            json!([self.id()]),
            window,
            cx,
            move |this, result, window, cx| {
                let backup = &mut this.backups;
                if backup.revision != revision {
                    return;
                }
                backup.cancelling = false;
                match result {
                    Ok(_) => backup.cancel_pending = backup.working(),
                    Err(message) => {
                        backup.operation_feedback = Feedback::fail("cancel backup", message)
                    }
                }
                this.read_backup_status(window, cx);
            },
        );
    }
}
