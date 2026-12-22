use crate::{
    app::Tui,
    ui::{self, ACCENT, dim, kv, list},
};
use ratatui::{
    Frame,
    crossterm::event::KeyEvent,
    layout::{Constraint, Layout, Rect},
    prelude::*,
    widgets::{Paragraph, Sparkline},
};
use serde_json::{Value, json};

#[derive(Default)]
pub struct Analytics {
    data: Value,
    error: Option<String>,
    selected: usize,
    loaded: bool,
}

fn series(data: &Value, key: &str, field: &str) -> Vec<u64> {
    data[key]
        .as_array()
        .map(|rows| {
            rows.iter()
                .rev()
                .take(80)
                .rev()
                .map(|row| (row[field].as_f64().unwrap_or(0.0) * 10.0) as u64)
                .collect()
        })
        .unwrap_or_default()
}

impl Tui {
    pub fn analytics_enter(&mut self) {
        let id = self.sid();
        if let Some(s) = &mut self.server {
            s.analytics.loaded = false;
            s.analytics.error = None;
        }
        self.load("getAnalyticsData", json!([id.clone()]), move |t, r| {
            if let Some(s) = t.server.as_mut().filter(|s| s.id == id) {
                s.analytics.loaded = true;
                match r {
                    Ok(value) => {
                        s.analytics.data = value["data"].clone();
                        s.analytics.error = None;
                    }
                    Err(error) => {
                        s.analytics.error = Some(if error == "no-data" {
                            "No data yet. Start the server with the CatalystAnalytics plugin enabled (Settings tab) and let a player join.".into()
                        } else {
                            error
                        });
                    }
                }
            }
        });
    }

    pub fn analytics_key(&mut self, key: &KeyEvent) -> bool {
        let Some(server) = self.server.as_mut() else {
            return false;
        };
        let analytics = &mut server.analytics;
        let len = analytics.data["players"].as_array().map_or(0, Vec::len);
        if ui::mv(&mut analytics.selected, len, key) {
            return true;
        }
        if key.code == ratatui::crossterm::event::KeyCode::Char('r') {
            self.analytics_enter();
            return true;
        }
        false
    }

    pub fn analytics_draw(&mut self, frame: &mut Frame, area: Rect) {
        let Some(server) = self.server.as_ref() else {
            return;
        };
        let analytics = &server.analytics;
        if let Some(error) = &analytics.error {
            ui::notice(frame, "Analytics", error, area);
            return;
        }
        if !analytics.loaded {
            ui::notice(frame, "Analytics", "Loading…", area);
            return;
        }
        let data = &analytics.data;
        let overview = &data["overview"];
        let [top, bottom] =
            Layout::vertical([Constraint::Length(11), Constraint::Fill(1)]).areas(area);
        let [stats, charts] =
            Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)]).areas(top);
        let mut lines = Vec::new();
        for (label, key) in [
            ("Chat messages", "totalChatMessages"),
            ("Commands used", "totalCommandsExecuted"),
            ("Blocks placed", "totalBlocksPlaced"),
            ("Blocks broken", "totalBlocksBroken"),
            ("Deaths", "totalDeaths"),
            ("Kills", "totalKills"),
        ] {
            lines.push(kv(label, ui::text(overview, key)));
        }
        lines.push(kv(
            "Players seen",
            data["players"].as_array().map_or(0, Vec::len).to_string(),
        ));
        frame.render_widget(Paragraph::new(lines).block(ui::block("Totals")), stats);
        let [tps, memory, joined] = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Fill(1),
            Constraint::Fill(1),
        ])
        .areas(charts);
        for (area, title, values) in [
            (tps, "TPS", series(data, "tps", "tps")),
            (
                memory,
                "Memory (MB)",
                data["memory"].as_array().map_or_else(Vec::new, |_| {
                    series(data, "memory", "usedMB")
                        .into_iter()
                        .map(|v| v / 10)
                        .collect()
                }),
            ),
            (
                joined,
                "Players online",
                series(data, "timeline", "players"),
            ),
        ] {
            frame.render_widget(
                Sparkline::default()
                    .block(ui::field(title))
                    .data(&values)
                    .style(Style::new().fg(ACCENT)),
                area,
            );
        }
        let mut players: Vec<&Value> = data["players"]
            .as_array()
            .map(|p| p.iter().collect())
            .unwrap_or_default();
        players.sort_by(|a, b| {
            b["totalPlayTimeSeconds"]
                .as_f64()
                .unwrap_or(0.0)
                .total_cmp(&a["totalPlayTimeSeconds"].as_f64().unwrap_or(0.0))
        });
        let rows: Vec<Line> = players
            .iter()
            .map(|p| {
                let online = p["online"].as_bool() == Some(true);
                Line::from(vec![
                    Span::styled(
                        if online { "● " } else { "○ " },
                        Style::new().fg(if online { ui::GOOD } else { ui::MUTED }),
                    ),
                    Span::raw(format!("{:<20}", ui::text(p, "name"))),
                    Span::styled(format!("{:<18}", ui::text(p, "clientBrand")), dim()),
                    Span::styled(ui::text(p, "country"), dim()),
                ])
            })
            .collect();
        if rows.is_empty() {
            ui::notice(frame, "Players", "No players recorded yet.", bottom);
        } else {
            list(
                frame,
                bottom,
                "Players (by playtime)",
                rows,
                analytics.selected,
            );
        }
    }
}
