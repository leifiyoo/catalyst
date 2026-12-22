use crate::{
    app::Tui,
    ui::{self, ACCENT, Modal, dim, list},
};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
    prelude::*,
};
use serde_json::{Value, json};

const PRIORITIES: [&str; 3] = ["Low", "Normal", "High"];

#[derive(Default)]
pub struct SettingsTab {
    selected: usize,
    java: Vec<(String, u64)>,
}

#[derive(Clone, Copy)]
enum Row {
    Name,
    Memory,
    Java,
    Priority,
    Tunnel,
    Analytics,
}

impl Tui {
    pub fn settings_enter(&mut self) {
        let id = self.sid();
        self.run("discoverJava", json!([]), move |t, r| {
            if let (Ok(Value::Array(found)), Some(s)) =
                (r, t.server.as_mut().filter(|s| s.id == id))
            {
                s.settings.java = found
                    .iter()
                    .map(|j| (ui::text(j, "path"), j["version"].as_u64().unwrap_or(0)))
                    .collect();
            }
        });
    }

    fn settings_rows(&self) -> Vec<Row> {
        let plugin = self
            .server
            .as_ref()
            .and_then(|s| self.record(&s.id))
            .is_some_and(|r| matches!(ui::text(r, "framework").as_str(), "Paper" | "Purpur"));
        let mut rows = vec![
            Row::Name,
            Row::Memory,
            Row::Java,
            Row::Priority,
            Row::Tunnel,
        ];
        if plugin {
            rows.push(Row::Analytics);
        }
        rows
    }

    fn update_settings(&mut self, patch: Value, done: &'static str) {
        let id = self.sid();
        self.run("updateServerSettings", json!([id, patch]), move |t, r| {
            t.report(r, done);
            t.refresh();
        });
    }

    pub fn settings_key(&mut self, key: &KeyEvent) -> bool {
        let rows = self.settings_rows();
        let id = self.sid();
        let Some(server) = self.server.as_mut() else {
            return false;
        };
        if ui::mv(&mut server.settings.selected, rows.len(), key) {
            return true;
        }
        if !matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
            return false;
        }
        let Some(record) = self.record(&id).cloned() else {
            return true;
        };
        let row = rows[self
            .server
            .as_ref()
            .map_or(0, |s| s.settings.selected)
            .min(rows.len() - 1)];
        match row {
            Row::Name => {
                self.modal = Some(Modal::input(
                    "Server name",
                    "",
                    ui::text(&record, "name"),
                    |t, name| {
                        if !name.is_empty() {
                            t.update_settings(json!({"name": name}), "Name changed");
                        }
                    },
                ));
            }
            Row::Memory => {
                let range = match self.system["maxRamMB"].as_u64() {
                    Some(max) => format!("512 to {max} MB"),
                    None => "At least 512 MB".into(),
                };
                self.modal = Some(Modal::input(
                    "Memory in MB",
                    format!("{range}. Restart the server to apply."),
                    record["ramMB"].as_f64().unwrap_or(2048.0).to_string(),
                    |t, text| match text.parse::<u64>() {
                        Ok(ram) => {
                            t.update_settings(json!({"ramMB": ram}), "Saved · restart to apply")
                        }
                        Err(_) => t.fail("Invalid number"),
                    },
                ));
            }
            Row::Java => {
                let java = self
                    .server
                    .as_ref()
                    .map(|s| s.settings.java.clone())
                    .unwrap_or_default();
                let mut labels = vec!["Automatic (Catalyst installs the right Java)".to_owned()];
                labels.extend(
                    java.iter()
                        .map(|(path, version)| format!("Java {version}  {path}")),
                );
                labels.push("Enter a custom path…".into());
                self.modal = Some(Modal::select("Java", labels, move |t, index| {
                    if index == 0 {
                        t.update_settings(json!({"javaPath": ""}), "Java set to automatic");
                    } else if index <= java.len() {
                        t.update_settings(json!({"javaPath": java[index - 1].0}), "Java changed");
                    } else {
                        t.modal = Some(Modal::input(
                            "Java executable",
                            "Full path to java",
                            "",
                            |t, path| {
                                if !path.is_empty() {
                                    t.update_settings(json!({"javaPath": path}), "Java changed");
                                }
                            },
                        ));
                    }
                }));
            }
            Row::Priority => {
                self.modal = Some(Modal::select(
                    "Process priority",
                    PRIORITIES.iter().map(|p| (*p).to_owned()).collect(),
                    |t, index| {
                        t.update_settings(
                            json!({"priority": PRIORITIES[index]}),
                            "Priority changed",
                        );
                    },
                ));
            }
            Row::Tunnel => {
                let on = record["useNgrok"].as_bool().unwrap_or(true);
                self.update_settings(json!({"useNgrok": !on}), "Public tunnel setting changed");
            }
            Row::Analytics => {
                let on = record["analyticsEnabled"].as_bool() == Some(true);
                self.update_settings(json!({"analyticsEnabled": !on}), "Saved · restart to apply");
            }
        }
        true
    }

    pub fn settings_draw(&mut self, frame: &mut Frame, area: Rect) {
        let Some(server) = self.server.as_ref() else {
            return;
        };
        let Some(record) = self.record(&server.id) else {
            return;
        };
        let flag = |value: &Value| {
            if value.as_bool() == Some(true) {
                "on"
            } else {
                "off"
            }
        };
        let rows: Vec<Line> = self
            .settings_rows()
            .into_iter()
            .map(|row| {
                let (label, value) = match row {
                    Row::Name => ("Name", ui::text(record, "name")),
                    Row::Memory => (
                        "Memory",
                        format!("{} MB", record["ramMB"].as_f64().unwrap_or(0.0)),
                    ),
                    Row::Java => ("Java", {
                        let path = ui::text(record, "javaPath");
                        if path.is_empty() {
                            "automatic".into()
                        } else {
                            path
                        }
                    }),
                    Row::Priority => ("Process priority", {
                        let p = ui::text(record, "priority");
                        if p.is_empty() { "Normal".into() } else { p }
                    }),
                    Row::Tunnel => (
                        "Share with ngrok",
                        if record["useNgrok"].as_bool().unwrap_or(true) {
                            "on (follows global settings)"
                        } else {
                            "off"
                        }
                        .into(),
                    ),
                    Row::Analytics => {
                        ("Analytics plugin", flag(&record["analyticsEnabled"]).into())
                    }
                };
                Line::from(vec![
                    Span::styled(format!("{label:<20}"), dim()),
                    Span::styled(value, Style::new().fg(ACCENT)),
                ])
            })
            .collect();
        list(frame, area, "Settings", rows, server.settings.selected);
    }
}
