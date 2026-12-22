use crate::{
    app::Tui,
    ui::{self, ACCENT, Modal, bytes, dim, kv, list},
};
use catalyst::{DEFAULT_BACKUP_HOURS, valid_backup_interval};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::{Constraint, Layout, Rect},
    prelude::*,
    widgets::{Gauge, Paragraph},
};
use serde_json::{Value, json};
use std::time::Instant;

pub struct BackupsTab {
    entries: Vec<Value>,
    selected: usize,
    status: Value,
    pub polled: Instant,
}

impl Default for BackupsTab {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            selected: 0,
            status: Value::Null,
            polled: Instant::now(),
        }
    }
}

impl Tui {
    pub fn backups_enter(&mut self) {
        self.backups_load();
    }

    fn backups_load(&mut self) {
        let id = self.sid();
        self.load("getBackups", json!([id.clone()]), move |t, r| {
            if let (Ok(Value::Array(entries)), Some(s)) =
                (r, t.server.as_mut().filter(|s| s.id == id))
            {
                s.backups.entries = entries;
                s.backups.selected = s
                    .backups
                    .selected
                    .min(s.backups.entries.len().saturating_sub(1));
            }
        });
    }

    pub fn backups_tick(&mut self) {
        let id = self.sid();
        if self.loading(&id, "getBackupStatus") {
            return;
        }
        let Some(server) = self.server.as_mut() else {
            return;
        };
        if server.backups.polled.elapsed().as_millis() < 800 {
            return;
        }
        server.backups.polled = Instant::now();
        self.load("getBackupStatus", json!([id.clone()]), move |t, r| {
            if let (Ok(status), Some(s)) = (r, t.server.as_mut().filter(|s| s.id == id)) {
                let was = s.backups.status["inProgress"].as_bool() == Some(true);
                let now = status["inProgress"].as_bool() == Some(true);
                s.backups.status = status;
                if was && !now {
                    t.backups_load();
                }
            }
        });
    }

    fn backup_op(&mut self, action: &'static str, args: Value, done: &'static str) {
        self.run(action, args, move |t, r| {
            t.report(r, done);
            t.backups_load();
            t.refresh();
        });
    }

    pub fn backups_key(&mut self, key: &KeyEvent) -> bool {
        let id = self.sid();
        let Some(server) = self.server.as_mut() else {
            return false;
        };
        let backups = &mut server.backups;
        let len = backups.entries.len();
        if ui::mv(&mut backups.selected, len, key) {
            return true;
        }
        let entry = backups.entries.get(backups.selected).cloned();
        match key.code {
            KeyCode::Char('r') => {
                let Some(entry) = entry else { return true };
                let file = ui::text(&entry, "filename");
                self.modal = Some(Modal::confirm(
                    "Restore backup",
                    format!(
                        "Restore “{}”?\nThe server must be stopped. A safety backup of the current state is created first.",
                        ui::text(&entry, "name")
                    ),
                    move |t| {
                        t.notify("Restoring…");
                        t.backup_op("restoreBackup", json!([id, file]), "Backup restored");
                    },
                ));
            }
            KeyCode::Char('R') => self.backups_load(),
            KeyCode::Char('b') => {
                self.modal = Some(Modal::input(
                    "New backup",
                    "Optional name",
                    "",
                    move |t, name| {
                        t.notify("Backing up…");
                        t.backup_op("createBackup", json!([id, name]), "Backup created");
                    },
                ));
            }
            KeyCode::Char('d') | KeyCode::Delete => {
                let Some(entry) = entry else { return true };
                let file = ui::text(&entry, "filename");
                self.modal = Some(Modal::confirm(
                    "Delete backup",
                    format!("Delete “{}”?", ui::text(&entry, "name")),
                    move |t| t.backup_op("deleteBackup", json!([id, file]), "Backup deleted"),
                ));
            }
            KeyCode::Char('c') => self.backup_op("cancelBackup", json!([id]), "Cancelled"),
            KeyCode::Char('a') => {
                let record = self.record(&id).cloned().unwrap_or_default();
                let enabled = record["backupConfig"]["enabled"].as_bool() == Some(true);
                let hours = match record["backupConfig"]["intervalHours"].as_f64() {
                    Some(hours) => hours,
                    None if enabled => DEFAULT_BACKUP_HOURS,
                    None => 6.0,
                };
                self.modal = Some(Modal::select(
                    "Automatic backups",
                    vec![
                        if enabled {
                            "Turn automatic backups off".into()
                        } else {
                            "Turn automatic backups on".into()
                        },
                        format!("Change interval (now every {hours} h)"),
                    ],
                    move |t, choice| {
                        if choice == 0 {
                            let config = json!({"enabled": !enabled, "intervalHours": hours});
                            t.run(
                                "updateServerSettings",
                                json!([id, {"backupConfig": config}]),
                                |t, r| {
                                    t.report(r, "Backup schedule updated");
                                    t.refresh();
                                },
                            );
                        } else {
                            t.modal = Some(Modal::input(
                                "Backup interval",
                                "Hours between backups",
                                hours.to_string(),
                                move |t, text| {
                                    let Ok(value) = text.parse::<f64>() else {
                                        return t.fail("Invalid number");
                                    };
                                    if !valid_backup_interval(value) {
                                        return t.fail("Enter 0.1 to 8760 hours");
                                    }
                                    let config =
                                        json!({"enabled": enabled, "intervalHours": value});
                                    t.run(
                                        "updateServerSettings",
                                        json!([id, {"backupConfig": config}]),
                                        |t, r| {
                                            t.report(r, "Backup schedule updated");
                                            t.refresh();
                                        },
                                    );
                                },
                            ));
                        }
                    },
                ));
            }
            _ => return false,
        }
        true
    }

    pub fn backups_draw(&mut self, frame: &mut Frame, area: Rect) {
        let Some(server) = self.server.as_ref() else {
            return;
        };
        let backups = &server.backups;
        let record = self.record(&server.id);
        let config = record.map(|r| &r["backupConfig"]).filter(|c| c.is_object());
        let schedule = match config {
            Some(c) if c["enabled"].as_bool() == Some(true) => {
                let hours = c["intervalHours"].as_f64().unwrap_or(DEFAULT_BACKUP_HOURS);
                format!("every {hours} h")
            }
            _ => "off".into(),
        };
        let progress = backups.status["inProgress"].as_bool() == Some(true);
        let [top, body] = Layout::vertical([
            Constraint::Length(if progress { 4 } else { 6 }),
            Constraint::Fill(1),
        ])
        .areas(area);
        if progress {
            let [info, bar] =
                Layout::vertical([Constraint::Length(1), Constraint::Length(3)]).areas(top);
            frame.render_widget(Paragraph::new(kv("Automatic", schedule)), info);
            frame.render_widget(
                Gauge::default()
                    .block(ui::field(ui::text(&backups.status, "stage")))
                    .gauge_style(Style::new().fg(ACCENT))
                    .percent(
                        backups.status["percent"]
                            .as_f64()
                            .unwrap_or(0.0)
                            .clamp(0.0, 100.0) as u16,
                    ),
                bar,
            );
        } else {
            frame.render_widget(
                Paragraph::new(vec![
                    kv("Automatic", schedule),
                    kv("Stored", format!("{} backups", backups.entries.len())),
                ])
                .block(ui::block("Schedule")),
                top,
            );
        }
        if backups.entries.is_empty() {
            ui::notice(
                frame,
                "Backups",
                "No backups yet. Press b to create one.",
                body,
            );
            return;
        }
        let rows: Vec<Line> = backups
            .entries
            .iter()
            .map(|entry| {
                Line::from(vec![
                    Span::raw(format!(
                        "{:<34}",
                        crate::home::truncate(&ui::text(entry, "name"), 33)
                    )),
                    Span::styled(format!("{:<8}", ui::text(entry, "type")), dim()),
                    Span::raw(format!(
                        "{:>10}  ",
                        bytes(entry["size"].as_u64().unwrap_or(0))
                    )),
                    Span::styled(
                        ui::text(entry, "createdAt")
                            .replace('T', " ")
                            .chars()
                            .take(19)
                            .collect::<String>(),
                        dim(),
                    ),
                ])
            })
            .collect();
        list(frame, body, "Backups", rows, backups.selected);
    }
}
