mod operations;
mod view;

use std::time::Duration;

use gpui_kit::component::{
    Disableable, IconName, WindowExt,
    button::{Button, ButtonVariants},
    input::{InputEvent, InputState},
    progress::Progress,
    switch::Switch,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Admin, Feedback, Page, cancel_dialog, confirm, muted, naked_input, timestamp};
use crate::desktop::design::{
    Metrics, Palette, TypeRole, capsule, column, field, group, list_row, row, size, soft_capsule,
    text, typography,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Backup {
    name: String,
    filename: String,
    size: u64,
    created_at: String,
    #[serde(rename = "type")]
    kind: Kind,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Manual,
    Auto,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Schedule {
    enabled: bool,
    hours: u64,
}

impl Schedule {
    fn from_record(server: &Value) -> Self {
        let config = &server["backupConfig"];
        Self {
            enabled: config["enabled"].as_bool() == Some(true),
            hours: config["intervalHours"].as_u64().unwrap_or(24),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Create,
    Restore,
    Delete,
}

impl Operation {
    fn action(self) -> &'static str {
        match self {
            Self::Create => "createBackup",
            Self::Restore => "restoreBackup",
            Self::Delete => "deleteBackup",
        }
    }

    fn phrase(self) -> &'static str {
        match self {
            Self::Create => "create backup",
            Self::Restore => "restore backup",
            Self::Delete => "delete backup",
        }
    }
}

pub(super) struct Backups {
    observed: Schedule,
    saved: Schedule,
    enabled: bool,
    hours: Entity<InputState>,
    backup_name: Entity<InputState>,
    saving: bool,
    last_automatic: String,
    schedule_feedback: Feedback,
    history: Vec<Backup>,
    list_loading: bool,
    list_requested: bool,
    list_stale: bool,
    list_feedback: Feedback,
    status_loading: bool,
    status_feedback: Feedback,
    poll: Option<Task<()>>,
    progress: Option<Value>,
    revision: u64,
    operation: Option<Operation>,
    operation_feedback: Feedback,
    cancelling: bool,
    cancel_pending: bool,
}

impl Backups {
    pub(super) fn new(server: &Value, window: &mut Window, cx: &mut Context<Admin>) -> Self {
        let saved = Schedule::from_record(server);
        let hours = cx.new(|cx| InputState::new(window, cx).default_value(saved.hours.to_string()));
        let backup_name = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&hours, window, |admin, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => admin.save_schedule(window, cx),
            InputEvent::Change => {
                admin.backups.schedule_feedback = Feedback::None;
                cx.notify();
            }
            _ => {}
        })
        .detach();
        cx.subscribe_in(&backup_name, window, |admin, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                window.close_dialog(cx);
                admin.create_backup(window, cx);
            }
        })
        .detach();
        Self {
            observed: saved,
            saved,
            enabled: saved.enabled,
            hours,
            backup_name,
            saving: false,
            last_automatic: text(&server["backupConfig"], "lastBackupAt").into(),
            schedule_feedback: Feedback::None,
            history: Vec::new(),
            list_loading: false,
            list_requested: false,
            list_stale: false,
            list_feedback: Feedback::None,
            status_loading: false,
            status_feedback: Feedback::None,
            poll: None,
            progress: None,
            revision: 0,
            operation: None,
            operation_feedback: Feedback::None,
            cancelling: false,
            cancel_pending: false,
        }
    }

    pub(super) fn dirty(&self, cx: &gpui_kit::App) -> bool {
        self.enabled != self.saved.enabled
            || (self.enabled
                && self.hours.read(cx).value().trim().parse::<u64>().ok() != Some(self.saved.hours))
    }

    pub(super) fn restoring(&self) -> bool {
        self.operation == Some(Operation::Restore)
    }

    pub(super) fn working(&self) -> bool {
        self.operation.is_some()
            || self.progress.is_some()
            || self.cancelling
            || self.cancel_pending
    }
}

impl Admin {
    pub(super) fn observe_backups(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backup = &mut self.backups;
        let schedule = Schedule::from_record(&self.server);
        if schedule != backup.observed && !backup.saving {
            if backup.enabled == backup.saved.enabled {
                backup.enabled = schedule.enabled;
            }
            if backup.hours.read(cx).value().trim().parse::<u64>().ok() == Some(backup.saved.hours)
                && backup.saved.hours != schedule.hours
            {
                backup.hours.update(cx, |input, cx| {
                    input.set_value(schedule.hours.to_string(), window, cx)
                });
            }
            backup.saved = schedule;
            backup.observed = schedule;
        }
        let last = text(&self.server["backupConfig"], "lastBackupAt");
        if backup.last_automatic != last {
            backup.last_automatic.clear();
            backup.last_automatic.push_str(last);
            backup.list_stale = true;
        }
    }

    fn save_schedule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mutating() || self.backups.saving || !self.backups.dirty(cx) {
            return;
        }
        let backup = &mut self.backups;
        let hours = if backup.enabled {
            let Ok(hours) = backup.hours.read(cx).value().trim().parse::<u64>() else {
                backup.schedule_feedback =
                    Feedback::Error("Enter a backup interval from 1 to 168 hours.".into());
                cx.notify();
                return;
            };
            if !(1..=168).contains(&hours) {
                backup.schedule_feedback =
                    Feedback::Error("Enter a backup interval from 1 to 168 hours.".into());
                cx.notify();
                return;
            }
            hours
        } else {
            backup.saved.hours
        };
        let schedule = Schedule {
            enabled: backup.enabled,
            hours,
        };
        backup.saving = true;
        backup.schedule_feedback = Feedback::None;
        self.request("updateServerSettings", json!([self.id(), { "backupConfig": { "enabled": schedule.enabled, "intervalHours": schedule.hours } }]), window, cx,
            move |this, result, window, cx| {
                let backup = &mut this.backups;
                backup.saving = false;
                backup.schedule_feedback = match result {
                    Ok(_) => {
                        backup.saved = schedule;
                        backup.hours.update(cx, |input, cx| input.set_value(schedule.hours.to_string(), window, cx));
                        Feedback::Saved("Backup schedule saved.")
                    }
                    Err(message) => Feedback::fail("save backup schedule", message),
                };
                if this.page == Page::Backups && this.backups.saved.enabled { this.read_backup_status(window, cx); }
            });
    }

    fn refresh_backup_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.backups.list_loading {
            return;
        }
        self.backups.list_loading = true;
        self.backups.list_requested = true;
        self.backups.list_stale = false;
        self.backups.list_feedback = Feedback::None;
        self.request(
            "getBackups",
            json!([self.id()]),
            window,
            cx,
            |this, result, window, cx| {
                let backup = &mut this.backups;
                backup.list_loading = false;
                match result.and_then(|rows| {
                    serde_json::from_value(rows).map_err(|error| error.to_string())
                }) {
                    Ok(history) => backup.history = history,
                    Err(message) => {
                        backup.list_feedback = Feedback::fail("load backup history", message)
                    }
                }
                if backup.list_stale {
                    this.refresh_backup_history(window, cx);
                }
            },
        );
    }

    fn schedule_status_poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.backups.poll.is_some() {
            return;
        }
        let delay = if self.backups.working() {
            Duration::from_secs(1)
        } else if self.page == Page::Backups && self.backups.saved.enabled {
            Duration::from_secs(4)
        } else {
            return;
        };
        let timer = cx.background_executor().timer(delay);
        self.backups.poll = Some(cx.spawn_in(window, async move |this, cx| {
            timer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.backups.poll = None;
                if this.backups.working()
                    || (this.page == Page::Backups && this.backups.saved.enabled)
                {
                    this.read_backup_status(window, cx);
                }
            });
        }));
    }

    pub(super) fn read_backup_status(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.backups.status_loading {
            return;
        }
        self.backups.poll = None;
        self.backups.status_loading = true;
        let revision = self.backups.revision;
        self.request(
            "getBackupStatus",
            json!([self.id()]),
            window,
            cx,
            move |this, result, window, cx| {
                let backup = &mut this.backups;
                backup.status_loading = false;
                if backup.revision != revision {
                    this.schedule_status_poll(window, cx);
                    return;
                }
                match result {
                    Ok(data) => {
                        backup.status_feedback = Feedback::None;
                        if data["inProgress"].as_bool() == Some(true) {
                            backup.progress = Some(data);
                        } else {
                            if backup.progress.take().is_some() && backup.operation.is_none() {
                                backup.list_stale = true;
                                if backup.cancel_pending {
                                    backup.operation_feedback =
                                        Feedback::Saved("Backup cancelled.");
                                }
                            }
                            if backup.operation.is_none() {
                                backup.cancel_pending = false;
                            }
                        }
                    }
                    Err(message) => {
                        backup.status_feedback = Feedback::fail("check backup progress", message)
                    }
                }
                if backup.list_stale && this.page == Page::Backups {
                    this.refresh_backup_history(window, cx);
                }
                this.schedule_status_poll(window, cx);
            },
        );
    }
}
