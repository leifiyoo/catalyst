use crate::{
    app::{Tui, View},
    create::Create,
    prefs::Prefs,
    server::ServerView,
    ui::{self, ACCENT, Modal, dim, kv, list, status_color},
};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::{Constraint, Layout, Rect},
    prelude::*,
    widgets::Paragraph,
};
use serde_json::json;

impl Tui {
    pub fn open_server(&mut self, id: &str) {
        self.server = Some(ServerView::new(id.to_owned()));
        self.view = View::Server;
        self.server_enter();
    }

    pub fn home_key(&mut self, key: KeyEvent) {
        let count = self.servers.len();
        if ui::mv(&mut self.selected, count, &key) {
            return;
        }
        let id = self
            .servers
            .get(self.selected)
            .map(|server| ui::text(server, "id"));
        match key.code {
            KeyCode::Enter => {
                if let Some(id) = id {
                    self.open_server(&id);
                }
            }
            KeyCode::Char('n') => {
                self.create = Create::new(&self.system);
                self.create_enter();
                self.view = View::Create;
            }
            KeyCode::Char('i') => {
                self.modal = Some(Modal::input(
                    "Import server",
                    "Path to a Catalyst export (.zip)",
                    "",
                    |t, path| {
                        if path.is_empty() {
                            return;
                        }
                        t.notify("Importing…");
                        t.run("importServer", json!([expand(&path), ""]), |t, r| {
                            t.report(r, "Imported");
                            t.refresh();
                        });
                    },
                ));
            }
            KeyCode::Char('s') => {
                if let Some(id) = id {
                    self.start_server(id);
                }
            }
            KeyCode::Char('x') => {
                if let Some(id) = id {
                    self.stop_server(id);
                }
            }
            KeyCode::Char('a') => {
                self.chat.server = None;
                self.assistant_enter();
                self.view = View::Assistant;
            }
            KeyCode::Char('p') => {
                self.prefs = Prefs::default();
                self.prefs_enter();
                self.view = View::Prefs;
            }
            KeyCode::Char('q') => self.request_quit(),
            _ => {}
        }
    }

    pub fn home_draw(&mut self, frame: &mut Frame, area: Rect) {
        let [summary, rows] =
            Layout::vertical([Constraint::Length(6), Constraint::Fill(1)]).areas(area);
        let online = self
            .servers
            .iter()
            .filter(|server| ui::text(server, "status") == "Online")
            .count();
        let reserved: f64 = self
            .servers
            .iter()
            .filter(|server| matches!(ui::text(server, "status").as_str(), "Online" | "Starting"))
            .filter_map(|server| server["ramMB"].as_f64())
            .sum();
        let total = self.system["totalMemoryMB"].as_u64().unwrap_or(0);
        frame.render_widget(
            Paragraph::new(vec![
                kv(
                    "Servers",
                    format!("{} total, {online} online", self.servers.len()),
                ),
                kv(
                    "Memory",
                    format!(
                        "{:.1} GB reserved of {:.1} GB",
                        reserved.abs() / 1024.0,
                        total as f64 / 1024.0
                    ),
                ),
            ])
            .block(ui::block("Overview")),
            summary,
        );
        if self.servers.is_empty() {
            ui::notice(
                frame,
                "Servers",
                "No servers yet.\n\nPress n to create one, or i to import an export.",
                rows,
            );
            return;
        }
        let rows_data: Vec<Line> = self
            .servers
            .iter()
            .map(|server| {
                let status = ui::text(server, "status");
                Line::from(vec![
                    Span::styled(
                        format!("● {:<9}", status),
                        Style::new().fg(status_color(&status)),
                    ),
                    Span::styled(
                        format!("{:<26}", truncate(&ui::text(server, "name"), 25)),
                        ui::bold(),
                    ),
                    Span::raw(format!(
                        "{:<9}{:<10}",
                        ui::text(server, "framework"),
                        ui::text(server, "version")
                    )),
                    Span::styled(
                        format!("{:>7} players  ", ui::text(server, "players")),
                        dim(),
                    ),
                    Span::styled(
                        format!("{} MB", server["ramMB"].as_f64().unwrap_or(0.0)),
                        Style::new().fg(ACCENT),
                    ),
                ])
            })
            .collect();
        list(frame, rows, "Servers", rows_data, self.selected);
    }
}

pub fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        format!(
            "{}…",
            text.chars().take(max.saturating_sub(1)).collect::<String>()
        )
    }
}

pub fn expand(path: &str) -> String {
    let path = path.trim().trim_matches('"').trim_matches('\'');
    if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\"))
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest).to_string_lossy().into_owned();
    }
    path.to_owned()
}
