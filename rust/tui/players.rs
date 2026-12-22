use crate::{
    app::Tui,
    ui::{self, Modal, dim, list},
};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::{Constraint, Layout, Rect},
    prelude::*,
    widgets::Tabs,
};
use serde_json::json;

const READ: [&str; 2] = ["getWhitelist", "getBanlist"];

#[derive(Default)]
pub struct Players {
    lists: [Vec<String>; 2],
    loaded: [bool; 2],
    banned: bool,
    selected: usize,
}

impl Tui {
    pub fn players_enter(&mut self) {
        let id = self.sid();
        for (index, action) in READ.into_iter().enumerate() {
            if self.list_busy(&id, action) {
                continue;
            }
            if let Some(s) = &mut self.server {
                s.players.loaded[index] = false;
            }
            let id = id.clone();
            self.run_list(action, action, json!([id.clone()]), move |t, r| {
                if let Some(s) = t.server.as_mut().filter(|s| s.id == id)
                    && let Ok(names) = r.and_then(|value| {
                        serde_json::from_value(value)
                            .map_err(|_| "Could not read the player list.".to_owned())
                    })
                {
                    s.players.lists[index] = names;
                    s.players.loaded[index] = true;
                }
            });
        }
    }

    fn players_save(&mut self, banned: bool, list: Vec<String>) {
        let id = self.sid();
        let index = usize::from(banned);
        let action = if banned {
            "saveBanlist"
        } else {
            "saveWhitelist"
        };
        self.run_list(READ[index], action, json!([id, list]), move |t, r| {
            if t.report(r, "Saved")
                && let Some(s) = t.server.as_mut().filter(|s| s.id == id)
            {
                s.players.lists[index] = list;
                s.players.loaded[index] = true;
            }
        });
    }

    pub fn players_key(&mut self, key: &KeyEvent) -> bool {
        let Some(server) = self.server.as_ref() else {
            return false;
        };
        let current = usize::from(server.players.banned);
        if matches!(key.code, KeyCode::Char('a' | 'd') | KeyCode::Delete)
            && (!server.players.loaded[current] || self.list_busy(&server.id, READ[current]))
        {
            self.notify("Wait for the list to load or save. Press r to retry a failed load.");
            return true;
        }
        let server = self.server.as_mut().unwrap();
        let players = &mut server.players;
        let len = players.lists[current].len();
        if ui::mv(&mut players.selected, len, key) {
            return true;
        }
        match key.code {
            KeyCode::Char('w') => {
                players.banned = false;
                players.selected = 0;
            }
            KeyCode::Char('b') => {
                players.banned = true;
                players.selected = 0;
            }
            KeyCode::Char('r') => self.players_enter(),
            KeyCode::Char('a') => {
                let banned = players.banned;
                let existing = players.lists[current].clone();
                self.modal = Some(Modal::input(
                    if banned {
                        "Ban player"
                    } else {
                        "Whitelist player"
                    },
                    "Minecraft username",
                    "",
                    move |t, name| {
                        if name.is_empty() || existing.iter().any(|n| n.eq_ignore_ascii_case(&name))
                        {
                            return;
                        }
                        let mut list = existing;
                        list.push(name);
                        t.players_save(banned, list);
                    },
                ));
            }
            KeyCode::Char('d') | KeyCode::Delete => {
                let banned = players.banned;
                let mut list = players.lists[current].clone();
                if players.selected < list.len() {
                    let name = list.remove(players.selected);
                    self.modal = Some(Modal::confirm(
                        "Remove player",
                        format!("Remove {name}?"),
                        move |t| {
                            t.players_save(banned, list);
                        },
                    ));
                }
            }
            _ => return false,
        }
        true
    }

    pub fn players_draw(&mut self, frame: &mut Frame, area: Rect) {
        let Some(server) = self.server.as_ref() else {
            return;
        };
        let players = &server.players;
        let [tabs, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
        frame.render_widget(
            Tabs::new(vec![
                format!("Whitelist ({})", players.lists[0].len()),
                format!("Banlist ({})", players.lists[1].len()),
            ])
            .select(usize::from(players.banned))
            .highlight_style(
                Style::new()
                    .fg(ui::ACCENT)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            )
            .style(dim()),
            tabs,
        );
        let index = usize::from(players.banned);
        let current = &players.lists[index];
        if !players.loaded[index] || current.is_empty() {
            let message = if self.list_busy(&server.id, READ[index]) {
                "Loading or saving…"
            } else if players.loaded[index] {
                "Empty. Press a to add a player."
            } else {
                "Could not load the list. Press r to retry."
            };
            ui::notice(
                frame,
                if players.banned {
                    "Banlist"
                } else {
                    "Whitelist"
                },
                message,
                body,
            );
            return;
        }
        let rows = current.iter().map(|name| Line::raw(name.clone())).collect();
        list(
            frame,
            body,
            if players.banned {
                "Banned players"
            } else {
                "Whitelisted players"
            },
            rows,
            players.selected,
        );
    }
}
