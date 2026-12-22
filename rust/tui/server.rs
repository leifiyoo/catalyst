use crate::{
    analytics::Analytics,
    app::{Tui, View},
    backups::BackupsTab,
    console::Console,
    content::Content,
    files::Files,
    home::expand,
    players::Players,
    props::Props,
    settings::SettingsTab,
    ui::{self, ACCENT, GOOD, Modal, WARN, bytes, dim, kv, kv_styled, status_color},
};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::{Constraint, Layout, Rect},
    prelude::*,
    widgets::{Gauge, Paragraph, Tabs},
};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Overview,
    Console,
    Properties,
    Players,
    Files,
    Backups,
    Content,
    Analytics,
    Settings,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Console => "Console",
            Tab::Properties => "Properties",
            Tab::Players => "Players",
            Tab::Files => "Files",
            Tab::Backups => "Backups",
            Tab::Content => "Content",
            Tab::Analytics => "Analytics",
            Tab::Settings => "Settings",
        }
    }
}

fn export_requires_stop(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    [
        "server is running",
        "server must be stopped",
        "stop the server",
    ]
    .iter()
    .any(|message| error.contains(message))
}

pub struct ServerView {
    pub id: String,
    pub instance: Arc<()>,
    pub tab: Tab,
    pub stats: Value,
    pub tunnel: Value,
    pub disk: Option<u64>,
    pub port: Option<u16>,
    pub console: Console,
    pub props: Props,
    pub players: Players,
    pub files: Files,
    pub backups: BackupsTab,
    pub content: Content,
    pub analytics: Analytics,
    pub settings: SettingsTab,
    pub reveal: bool,
    pub tab_hits: Vec<(Rect, Tab)>,
    polled: Instant,
}

impl ServerView {
    pub fn new(id: String) -> Self {
        Self {
            id,
            instance: Arc::new(()),
            tab: Tab::Overview,
            stats: Value::Null,
            tunnel: Value::Null,
            disk: None,
            port: None,
            console: Console::default(),
            props: Props::default(),
            players: Players::default(),
            files: Files::default(),
            backups: BackupsTab::default(),
            content: Content::default(),
            analytics: Analytics::default(),
            settings: SettingsTab::default(),
            reveal: false,
            tab_hits: Vec::new(),
            polled: Instant::now() - Duration::from_secs(5),
        }
    }

    #[cfg(test)]
    pub fn poll_now(&mut self) {
        let due = Instant::now() - Duration::from_secs(5);
        (self.polled, self.console.polled, self.backups.polled) = (due, due, due);
    }

    pub fn typing(&self) -> bool {
        match self.tab {
            Tab::Console => true,
            Tab::Properties => self.props.typing(),
            Tab::Files => self.files.typing(),
            Tab::Content => self.content.typing(),
            _ => false,
        }
    }
}

impl Tui {
    pub fn server_tabs(&self) -> Vec<Tab> {
        let framework = self
            .server
            .as_ref()
            .and_then(|s| self.record(&s.id))
            .map(|r| ui::text(r, "framework"))
            .unwrap_or_default();
        let mut tabs = vec![
            Tab::Overview,
            Tab::Console,
            Tab::Properties,
            Tab::Players,
            Tab::Files,
            Tab::Backups,
        ];
        if matches!(framework.as_str(), "Paper" | "Purpur" | "Fabric" | "Forge") {
            tabs.push(Tab::Content);
        }
        if matches!(framework.as_str(), "Paper" | "Purpur") {
            tabs.push(Tab::Analytics);
        }
        tabs.push(Tab::Settings);
        tabs
    }

    pub fn sid(&self) -> String {
        self.server
            .as_ref()
            .map(|s| s.id.clone())
            .unwrap_or_default()
    }

    pub fn server_enter(&mut self) {
        let id = self.sid();
        self.load("getServerDiskUsage", json!([id.clone()]), {
            let id = id.clone();
            move |t, r| {
                if let (Ok(value), Some(s)) = (r, t.server.as_mut().filter(|s| s.id == id)) {
                    s.disk = value["bytes"].as_u64();
                }
            }
        });
        self.load("getServerProperties", json!([id.clone()]), move |t, r| {
            if let (Ok(Value::Array(props)), Some(s)) =
                (r, t.server.as_mut().filter(|s| s.id == id))
            {
                s.port = props
                    .iter()
                    .find(|p| p["key"] == "server-port")
                    .and_then(|p| p["value"].as_str()?.parse().ok());
            }
        });
        self.poll_stats();
    }

    fn poll_stats(&mut self) {
        let id = self.sid();
        self.load("getServerStats", json!([id.clone()]), {
            let id = id.clone();
            move |t, r| {
                if let (Ok(value), Some(s)) = (r, t.server.as_mut().filter(|s| s.id == id)) {
                    s.stats = value;
                }
            }
        });
        self.load("getNgrokStatus", json!([id.clone()]), move |t, r| {
            if let (Ok(value), Some(s)) = (r, t.server.as_mut().filter(|s| s.id == id)) {
                s.tunnel = value;
            }
        });
    }

    pub fn set_tab(&mut self, tab: Tab) {
        if let Some(s) = self.server.as_mut() {
            if s.tab != tab {
                s.content.leave();
            }
            s.tab = tab;
        }
        match tab {
            Tab::Overview => self.server_enter(),
            Tab::Console => self.console_enter(),
            Tab::Properties => self.props_enter(),
            Tab::Players => self.players_enter(),
            Tab::Files => self.files_enter(),
            Tab::Backups => self.backups_enter(),
            Tab::Content => self.content_enter(),
            Tab::Analytics => self.analytics_enter(),
            Tab::Settings => self.settings_enter(),
        }
    }

    fn shift_tab(&mut self, step: isize) {
        let tabs = self.server_tabs();
        let current = self.server.as_ref().map_or(Tab::Overview, |s| s.tab);
        let index = tabs.iter().position(|tab| *tab == current).unwrap_or(0) as isize;
        let next = (index + step).rem_euclid(tabs.len() as isize) as usize;
        self.set_tab(tabs[next]);
    }

    pub fn server_tick(&mut self) {
        let Some(server) = self.server.as_ref() else {
            return;
        };
        let tab = server.tab;
        // A slow disk or a hanging ngrok must not collect one more thread per poll.
        let busy = match tab {
            Tab::Overview => ["getServerStats", "getNgrokStatus"]
                .iter()
                .any(|action| self.loading(&server.id, action)),
            Tab::Files => self.loading(&server.id, "listServerFiles"),
            _ => false,
        };
        if !busy && server.polled.elapsed() > Duration::from_millis(1500) {
            if let Some(s) = self.server.as_mut() {
                s.polled = Instant::now();
            }
            match tab {
                Tab::Overview => self.poll_stats(),
                Tab::Files => self.files_refresh(),
                _ => {}
            }
        }
        match tab {
            Tab::Console => self.console_tick(),
            Tab::Backups => self.backups_tick(),
            _ => {}
        }
    }

    pub fn server_key(&mut self, key: KeyEvent) {
        let Some(server) = self.server.as_ref() else {
            self.view = View::Home;
            return;
        };
        let tab = server.tab;
        let typing = server.typing();
        let dirty = server.files.dirty();
        let alt = key
            .modifiers
            .contains(ratatui::crossterm::event::KeyModifiers::ALT);
        let empty_console = tab == Tab::Console && server.console.input.text.is_empty();
        if (alt || !typing || empty_console) && matches!(key.code, KeyCode::Left | KeyCode::Right) {
            self.shift_tab(if key.code == KeyCode::Left { -1 } else { 1 });
            return;
        }
        let consumed = match tab {
            Tab::Overview => self.overview_key(&key),
            Tab::Console => self.console_key(&key),
            Tab::Properties => self.props_key(&key),
            Tab::Players => self.players_key(&key),
            Tab::Files => self.files_key(&key),
            Tab::Backups => self.backups_key(&key),
            Tab::Content => self.content_key(&key),
            Tab::Analytics => self.analytics_key(&key),
            Tab::Settings => self.settings_key(&key),
        };
        if consumed {
            return;
        }
        match key.code {
            KeyCode::Tab => self.shift_tab(1),
            KeyCode::BackTab => self.shift_tab(-1),
            KeyCode::Esc => {
                if dirty {
                    self.modal = Some(Modal::confirm(
                        "Leave server",
                        "Discard unsaved file edits and return to the dashboard?",
                        Self::leave_server,
                    ));
                } else {
                    self.leave_server();
                }
            }
            KeyCode::Char('A') if !typing => {
                if let Some(s) = &mut self.server {
                    s.content.leave();
                }
                self.assistant_enter(Some(self.sid()));
                self.view = View::Assistant;
            }
            KeyCode::Char(ch) if !typing && ch.is_ascii_digit() && ch != '0' => {
                let tabs = self.server_tabs();
                if let Some(tab) = tabs.get(ch as usize - '1' as usize) {
                    self.set_tab(*tab);
                }
            }
            _ => {}
        }
    }

    fn leave_server(&mut self) {
        self.server = None;
        self.view = View::Home;
        self.refresh();
    }

    /// Mouse wheel inside a server page. Returns true when the tab handled it.
    pub fn server_scroll(&mut self, up: bool) -> bool {
        let Some(server) = self.server.as_mut() else {
            return true;
        };
        match server.tab {
            Tab::Console => {
                let console = &mut server.console;
                console.scroll = if up {
                    console.scroll.saturating_add(1)
                } else {
                    console.scroll.saturating_sub(1)
                };
                true
            }
            _ => false,
        }
    }

    pub fn server_click(&mut self, column: u16, row: u16) {
        let hit = self.server.as_ref().and_then(|server| {
            server
                .tab_hits
                .iter()
                .find(|(area, _)| area.contains(Position::new(column, row)))
                .map(|(_, tab)| *tab)
        });
        if let Some(tab) = hit {
            self.set_tab(tab);
        }
    }

    pub fn server_hints(&self) -> String {
        let tab = self.server.as_ref().map_or(Tab::Overview, |s| s.tab);
        let own = match tab {
            Tab::Overview => {
                "s start · x stop · r restart · t tunnel · v show address · E export · D delete"
            }
            Tab::Console => "Enter send command · PgUp/PgDn scroll · End follow",
            Tab::Properties => "Enter edit · Space toggle · a add · d remove · / search",
            Tab::Players => "w whitelist · b banlist · a add · d remove",
            Tab::Files => "Enter open · ⌫ up · n new file · d delete · m rename · c copy",
            Tab::Backups => "b backup · r restore · d delete · c cancel · a schedule",
            Tab::Content => "m browse/installed · / search · Enter install · u update · d remove",
            Tab::Analytics => "r reload · ↑↓ players",
            Tab::Settings => "Enter change",
        };
        let tabs = if self.server.as_ref().is_some_and(ServerView::typing) {
            "Alt+←→ tabs"
        } else {
            "←→ tabs"
        };
        format!("{own} · {tabs} · Esc back")
    }

    pub fn server_draw(&mut self, frame: &mut Frame, area: Rect) {
        let [tabs_area, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
        let gap = u16::from(body.height > 0);
        let body = Rect {
            y: body.y + gap,
            height: body.height - gap,
            ..body
        };
        let plugins = self
            .server
            .as_ref()
            .and_then(|s| self.record(&s.id))
            .is_some_and(|r| matches!(ui::text(r, "framework").as_str(), "Paper" | "Purpur"));
        let tabs = self.server_tabs();
        let current = self.server.as_ref().map_or(Tab::Overview, |s| s.tab);
        let labels: Vec<String> = tabs
            .iter()
            .map(|tab| match tab {
                Tab::Content if plugins => "Plugins".to_owned(),
                Tab::Content => "Mods".to_owned(),
                _ => tab.label().to_owned(),
            })
            .collect();
        if let Some(server) = self.server.as_mut() {
            let mut x = tabs_area.x;
            server.tab_hits = tabs
                .iter()
                .zip(&labels)
                .map(|(tab, label)| {
                    let width = label.chars().count() as u16 + 2;
                    let hit = Rect::new(x, tabs_area.y, width, 1);
                    x += width + 1;
                    (hit, *tab)
                })
                .collect();
        }
        frame.render_widget(
            Tabs::new(labels)
                .select(tabs.iter().position(|tab| *tab == current).unwrap_or(0))
                .highlight_style(
                    Style::new()
                        .fg(ui::ON_ACCENT)
                        .bg(ACCENT)
                        .add_modifier(Modifier::BOLD),
                )
                .divider(" "),
            tabs_area,
        );
        match current {
            Tab::Overview => self.overview_draw(frame, body),
            Tab::Console => self.console_draw(frame, body),
            Tab::Properties => self.props_draw(frame, body),
            Tab::Players => self.players_draw(frame, body),
            Tab::Files => self.files_draw(frame, body),
            Tab::Backups => self.backups_draw(frame, body),
            Tab::Content => self.content_draw(frame, body),
            Tab::Analytics => self.analytics_draw(frame, body),
            Tab::Settings => self.settings_draw(frame, body),
        }
    }

    fn overview_key(&mut self, key: &KeyEvent) -> bool {
        let id = self.sid();
        let Some(record) = self.record(&id).cloned() else {
            return false;
        };
        match key.code {
            KeyCode::Char('s') => self.start_server(id),
            KeyCode::Char('x') => self.stop_server(id),
            KeyCode::Char('r') => self.restart_server(id),
            KeyCode::Char('t') => self.toggle_tunnel(),
            KeyCode::Char('v') => {
                if let Some(s) = self.server.as_mut() {
                    s.reveal = !s.reveal;
                }
            }
            KeyCode::Char('E') => {
                if matches!(
                    record["status"].as_str(),
                    Some("Online" | "Starting" | "Stopping")
                ) {
                    self.fail("Stop the server before exporting it.");
                    return true;
                }
                let name: String = ui::text(&record, "name")
                    .chars()
                    .map(|c| {
                        if c.is_alphanumeric() || c == '-' || c == '_' {
                            c
                        } else {
                            '-'
                        }
                    })
                    .collect();
                self.modal = Some(Modal::input(
                    "Export server",
                    "Where to save the .zip file",
                    format!("{name}-export.zip"),
                    move |t, path| {
                        if path.is_empty() {
                            return;
                        }
                        t.notify("Exporting…");
                        t.run("exportServer", json!([id, expand(&path)]), |t, r| match r {
                            Err(error) if export_requires_stop(&error) => {
                                t.fail("Stop the server before exporting it.");
                            }
                            result => {
                                t.report(result, "Exported");
                            }
                        });
                    },
                ));
            }
            KeyCode::Char('I') => {
                self.modal = Some(Modal::input(
                    "Server icon",
                    "Path to a PNG, JPG, WebP or GIF picture",
                    "",
                    move |t, path| {
                        if path.is_empty() {
                            return;
                        }
                        t.run("setServerIcon", json!([id, expand(&path)]), |t, r| {
                            t.report(r, "Icon set");
                            t.refresh();
                        });
                    },
                ));
            }
            KeyCode::Char('C') => {
                self.modal = Some(Modal::confirm(
                    "Remove icon",
                    "Delete this server's icon?",
                    move |t| {
                        t.run("clearServerIcon", json!([id]), |t, r| {
                            t.report(r, "Icon removed");
                            t.refresh();
                        });
                    },
                ));
            }
            KeyCode::Char('D') => {
                self.modal = Some(Modal::confirm(
                    "Delete server",
                    format!(
                        "Delete “{}” and all of its files permanently?",
                        ui::text(&record, "name")
                    ),
                    move |t| {
                        t.run("deleteServer", json!([id.clone()]), move |t, r| {
                            // Another server may be open by now, with unsaved edits.
                            if t.report(r, "Deleted") && t.sid() == id {
                                t.server = None;
                                if t.view == View::Server {
                                    t.view = View::Home;
                                }
                            }
                            t.refresh();
                        });
                    },
                ));
            }
            _ => return false,
        }
        true
    }

    fn toggle_tunnel(&mut self) {
        let Some(server) = self.server.as_ref() else {
            return;
        };
        let id = server.id.clone();
        let port = server.port.unwrap_or(25565);
        if server.tunnel["tunnelActive"].as_bool() == Some(true) {
            self.run("stopNgrok", json!([id]), |t, r| {
                t.report(r, "Tunnel closed");
            });
            return;
        }
        self.notify("Opening tunnel…");
        self.run("isNgrokAuthtokenConfigured", json!([]), move |t, r| {
            if r.is_ok_and(|v| v.as_bool() == Some(true)) {
                t.run("installNgrok", json!([]), move |t, r| {
                    if let Err(error) = r {
                        return t.fail(error);
                    }
                    t.run("startNgrok", json!([id, port]), |t, r| match r {
                        Ok(v) => t.notify(format!("Online: {}", ui::text(&v, "publicUrl"))),
                        Err(error) => t.fail(error),
                    });
                });
            } else {
                t.fail("Add ngrok token in Preferences");
            }
        });
    }

    fn overview_draw(&mut self, frame: &mut Frame, area: Rect) {
        let Some(server) = self.server.as_ref() else {
            return;
        };
        let Some(record) = self.record(&server.id) else {
            return;
        };
        let [left, right] =
            Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)])
                .areas(area);
        let status = ui::text(record, "status");
        let port = server.port.unwrap_or(25565);
        let mut lines = vec![
            kv("Name", ui::text(record, "name")),
            kv(
                "Framework",
                format!(
                    "{} {}",
                    ui::text(record, "framework"),
                    ui::text(record, "version")
                ),
            ),
            kv_styled(
                "Status",
                Span::styled(
                    format!("● {status}"),
                    Style::new().fg(status_color(&status)),
                ),
            ),
            kv("Players", ui::text(record, "players")),
            kv(
                "Memory",
                format!("{} MB", record["ramMB"].as_f64().unwrap_or(0.0)),
            ),
            kv(
                "Local address",
                if server.reveal {
                    format!(
                        "{}:{port}",
                        if self.lan_ip.is_empty() {
                            "localhost"
                        } else {
                            &self.lan_ip
                        }
                    )
                } else {
                    "hidden (press v to show)".to_owned()
                },
            ),
        ];
        if let Some(url) = server.tunnel["publicUrl"].as_str() {
            lines.push(kv_styled(
                "Public address",
                Span::styled(url.to_owned(), Style::new().fg(GOOD)),
            ));
        } else if server.tunnel["tunnelActive"].as_bool() == Some(true) {
            lines.push(kv("Public address", "connecting…"));
        }
        lines.push(kv("Disk", server.disk.map_or("…".into(), bytes)));
        lines.push(kv(
            "EULA",
            if record["eulaAccepted"].as_bool() == Some(false) {
                "not accepted yet"
            } else {
                "accepted"
            },
        ));
        lines.push(kv("Folder", ui::text(record, "serverPath")));
        frame.render_widget(Paragraph::new(lines).block(ui::block("Server")), left);

        let [live, names] =
            Layout::vertical([Constraint::Length(9), Constraint::Fill(1)]).areas(right);
        let stats = &server.stats;
        let online = !stats.is_null();
        let used = stats["memoryUsedMB"].as_f64().unwrap_or(0.0);
        let max = stats["memoryMaxMB"].as_f64().unwrap_or(0.0);
        let block = ui::block("Live");
        let inner = block.inner(live);
        frame.render_widget(block, live);
        let [text_area, gauge_area] =
            Layout::vertical([Constraint::Length(3), Constraint::Length(1)]).areas(inner);
        let tps = stats["tps"].as_f64();
        frame.render_widget(
            Paragraph::new(vec![
                kv(
                    "TPS",
                    match (online, tps) {
                        (true, Some(tps)) => format!("{tps:.1}"),
                        (true, None) => "n/a".into(),
                        _ => "–".into(),
                    },
                ),
                kv(
                    "Memory used",
                    if online {
                        format!("{used:.0} / {max:.0} MB")
                    } else {
                        "–".into()
                    },
                ),
            ]),
            text_area,
        );
        frame.render_widget(
            Gauge::default()
                .gauge_style(Style::new().fg(if max > 0.0 && used / max > 0.85 {
                    WARN
                } else {
                    ACCENT
                }))
                .ratio(if max > 0.0 {
                    (used / max).clamp(0.0, 1.0)
                } else {
                    0.0
                }),
            gauge_area,
        );
        let players: Vec<Line> = stats["onlinePlayers"]
            .as_array()
            .map(|names| {
                names
                    .iter()
                    .filter_map(|n| n.as_str())
                    .map(|n| Line::raw(format!(" {n}")))
                    .collect()
            })
            .unwrap_or_default();
        let empty = players.is_empty();
        frame.render_widget(
            Paragraph::new(if empty {
                vec![Line::styled(" nobody online", dim())]
            } else {
                players
            })
            .block(ui::block("Online players")),
            names,
        );
    }
}
