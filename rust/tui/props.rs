use crate::{
    app::Tui,
    ui::{self, ACCENT, Input, Modal, dim, list},
};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::{Constraint, Layout, Rect},
    prelude::*,
    widgets::Paragraph,
};
use serde_json::{Value, json};

const READ: &str = "getServerProperties";

#[derive(Default)]
pub struct Props {
    items: Vec<Value>,
    selected: usize,
    search: Input,
    searching: bool,
    loaded: bool,
}

const DEFAULTS: [(&str, &str); 14] = [
    ("server-port", "25565"),
    ("max-players", "20"),
    ("motd", "A Minecraft Server"),
    ("difficulty", "easy"),
    ("gamemode", "survival"),
    ("online-mode", "true"),
    ("pvp", "true"),
    ("white-list", "false"),
    ("view-distance", "10"),
    ("simulation-distance", "10"),
    ("level-seed", ""),
    ("server-ip", ""),
    ("allow-flight", "false"),
    ("spawn-protection", "16"),
];

fn choices(key: &str) -> &'static [&'static str] {
    match key {
        "difficulty" => &["peaceful", "easy", "normal", "hard"],
        "gamemode" => &["survival", "creative", "adventure", "spectator"],
        _ => &[],
    }
}

fn integer(key: &str) -> bool {
    matches!(
        key,
        "server-port"
            | "max-players"
            | "view-distance"
            | "simulation-distance"
            | "spawn-protection"
            | "query.port"
            | "rcon.port"
            | "max-world-size"
            | "player-idle-timeout"
    )
}

fn with_defaults(mut items: Vec<Value>) -> Vec<Value> {
    for (key, value) in DEFAULTS {
        if !items.iter().any(|item| item["key"] == key) {
            items.push(json!({"key": key, "value": value}));
        }
    }
    items
}

impl Props {
    pub fn typing(&self) -> bool {
        self.searching
    }

    fn shown(&self) -> Vec<usize> {
        let needle = self.search.text.to_lowercase();
        self.items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                item["comment"].as_str().is_none_or(str::is_empty)
                    && !item["key"].as_str().unwrap_or("").is_empty()
                    && {
                        let key = item["key"].as_str().unwrap_or("").to_lowercase();
                        key.contains(&needle)
                    }
            })
            .map(|(index, _)| index)
            .collect()
    }
}

impl Tui {
    pub fn props_enter(&mut self) {
        let id = self.sid();
        if self.list_busy(&id, READ) {
            return;
        }
        if let Some(s) = &mut self.server {
            s.props.loaded = false;
        }
        self.run_list(READ, READ, json!([id.clone()]), move |t, r| {
            if let (Ok(Value::Array(items)), Some(s)) =
                (r, t.server.as_mut().filter(|s| s.id == id))
            {
                s.props.items = with_defaults(items);
                s.props.loaded = true;
            }
        });
    }

    fn props_save(&mut self, items: Vec<Value>) {
        let id = self.sid();
        self.run_list(
            READ,
            "saveServerProperties",
            json!([id, items]),
            move |t, r| {
                if t.report(r, "Saved · restart to apply")
                    && let Some(s) = t.server.as_mut().filter(|s| s.id == id)
                {
                    s.props.items = items;
                    s.props.loaded = true;
                }
            },
        );
    }

    pub fn props_key(&mut self, key: &KeyEvent) -> bool {
        let Some(server) = self.server.as_ref() else {
            return false;
        };
        if !server.props.searching
            && matches!(key.code, KeyCode::Char(' ' | 'a' | 'd') | KeyCode::Enter)
            && (!server.props.loaded || self.list_busy(&server.id, READ))
        {
            self.notify("Wait for properties to load or save. Press r to retry a failed load.");
            return true;
        }
        let server = self.server.as_mut().unwrap();
        let props = &mut server.props;
        if props.searching {
            match key.code {
                KeyCode::Esc => {
                    props.searching = false;
                    props.search = Input::default();
                    props.selected = 0;
                }
                KeyCode::Enter => props.searching = false,
                KeyCode::Tab | KeyCode::BackTab => return false,
                _ => {
                    props.search.handle(key);
                    props.selected = 0;
                }
            }
            return true;
        }
        let shown = props.shown();
        if ui::mv(&mut props.selected, shown.len(), key) {
            return true;
        }
        let index = shown.get(props.selected).copied();
        match key.code {
            KeyCode::Char('/') => props.searching = true,
            KeyCode::Char('r') => self.props_enter(),
            KeyCode::Char(' ') | KeyCode::Enter => {
                let Some(index) = index else { return true };
                let mut items = props.items.clone();
                let value = ui::text(&items[index], "value");
                if key.code == KeyCode::Char(' ') || matches!(value.as_str(), "true" | "false") {
                    if matches!(value.as_str(), "true" | "false") {
                        items[index]["value"] =
                            json!(if value == "true" { "false" } else { "true" });
                        self.props_save(items);
                        return true;
                    }
                    if key.code == KeyCode::Char(' ') {
                        return true;
                    }
                }
                let name = ui::text(&items[index], "key");
                let options = choices(&name);
                if !options.is_empty() {
                    self.modal = Some(Modal::select(
                        name.clone(),
                        options.iter().map(|o| (*o).to_owned()).collect(),
                        move |t, choice| {
                            items[index]["value"] = json!(options[choice]);
                            t.props_save(items);
                        },
                    ));
                    return true;
                }
                let hint = if integer(&name) {
                    "A whole number. Enter saves, Esc cancels"
                } else {
                    "Enter saves, Esc cancels"
                };
                self.modal = Some(Modal::input(name.clone(), hint, value, move |t, value| {
                    if integer(&name) && value.parse::<i64>().is_err() {
                        return t.fail("Needs a whole number");
                    }
                    items[index]["value"] = json!(value);
                    t.props_save(items);
                }));
            }
            KeyCode::Char('a') => {
                let items = props.items.clone();
                self.modal = Some(Modal::input(
                    "New property",
                    "key=value",
                    "",
                    move |t, entry| {
                        let Some((key, value)) = entry.split_once('=') else {
                            return t.fail("Use key=value");
                        };
                        let mut items = items;
                        items.push(json!({"key": key.trim(), "value": value.trim()}));
                        t.props_save(items);
                    },
                ));
            }
            KeyCode::Char('d') => {
                let Some(index) = index else { return true };
                let name = ui::text(&props.items[index], "key");
                let mut items = props.items.clone();
                self.modal = Some(Modal::confirm(
                    "Remove property",
                    format!("Remove {name} from server.properties?"),
                    move |t| {
                        items.remove(index);
                        t.props_save(items);
                    },
                ));
            }
            _ => return false,
        }
        true
    }

    pub fn props_draw(&mut self, frame: &mut Frame, area: Rect) {
        let Some(server) = self.server.as_ref() else {
            return;
        };
        let props = &server.props;
        let [search, body] =
            Layout::vertical([Constraint::Length(3), Constraint::Fill(1)]).areas(area);
        let line = if props.searching || !props.search.text.is_empty() {
            props.search.line(props.searching)
        } else {
            Line::styled("press / to search", dim())
        };
        frame.render_widget(Paragraph::new(line).block(ui::field("Search")), search);
        if !props.loaded {
            let message = if self.list_busy(&server.id, READ) {
                "Loading or saving…"
            } else {
                "Could not load server.properties. Press r to retry."
            };
            ui::notice(frame, "server.properties", message, body);
            return;
        }
        if props.loaded && props.items.is_empty() {
            ui::notice(
                frame,
                "server.properties",
                "server.properties is empty. Press a to add a property.",
                body,
            );
            return;
        }
        let rows: Vec<Line> = props
            .shown()
            .into_iter()
            .map(|index| {
                let item = &props.items[index];
                let value = ui::text(item, "value");
                let styled = match value.as_str() {
                    "true" => Span::styled("true", Style::new().fg(ui::GOOD)),
                    "false" => Span::styled("false", Style::new().fg(ui::BAD)),
                    _ => Span::styled(value, Style::new().fg(ACCENT)),
                };
                Line::from(vec![
                    Span::raw(format!("{:<36}", ui::text(item, "key"))),
                    styled,
                ])
            })
            .collect();
        list(frame, body, "server.properties", rows, props.selected);
    }
}
