use crate::{
    app::{Tui, View},
    ui::{self, ACCENT, Input, Modal, WARN, dim},
};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::{Constraint, Layout, Rect},
    prelude::*,
    widgets::Paragraph,
};
use serde_json::{Value, json};

const GREETING: &str = "Hi! Ask me anything about your Minecraft servers, plugins or settings.";

/// The assistant itself only looks at the last few messages.
const SENT_MESSAGES: usize = 15;
const KEPT_MESSAGES: usize = 200;

pub struct Message {
    user: bool,
    /// An error shown in the chat, which the assistant never said.
    failed: bool,
    text: String,
    actions: Vec<Value>,
}

#[derive(Default)]
pub struct Chat {
    pub server: Option<String>,
    messages: Vec<Message>,
    input: Input,
    sending: bool,
    selected: usize,
    enabled: Option<bool>,
    /// Rows scrolled up from the newest message.
    scroll: usize,
}

impl Chat {
    fn push(&mut self, message: Message) {
        self.scroll = 0;
        self.messages.push(message);
        let old = self.messages.len().saturating_sub(KEPT_MESSAGES);
        self.messages.drain(..old);
    }

    pub fn scroll_by(&mut self, up: bool, rows: usize) {
        self.scroll = if up {
            self.scroll.saturating_add(rows)
        } else {
            self.scroll.saturating_sub(rows)
        };
    }
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut rows = Vec::new();
    for paragraph in text.lines() {
        let mut row = String::new();
        for word in paragraph.split_whitespace() {
            let mut word = word.to_owned();
            while ui::width(&word) > width {
                if !row.is_empty() {
                    rows.push(std::mem::take(&mut row));
                }
                let mut used = 0;
                let cut = word
                    .char_indices()
                    .find(|(_, ch)| {
                        used += ui::char_width(*ch);
                        used > width
                    })
                    .map_or(word.len(), |(byte, _)| byte);
                let rest = word.split_off(cut);
                rows.push(std::mem::replace(&mut word, rest));
            }
            if ui::width(&row) + ui::width(&word) + usize::from(!row.is_empty()) > width {
                rows.push(std::mem::take(&mut row));
            }
            if !row.is_empty() {
                row.push(' ');
            }
            row.push_str(&word);
        }
        rows.push(row);
    }
    rows
}

/// What a proposal really does. Its label is written by the model and may leave things out.
fn review(action: &Value, server: &str) -> String {
    let shown = |key: &str| {
        ui::text(action, key)
            .replace("\r\n", "\n")
            .replace('\t', "    ")
            .chars()
            .map(|ch| match ch {
                '\n' => ch,
                ch if ch.is_control() => char::REPLACEMENT_CHARACTER,
                ch => ch,
            })
            .collect::<String>()
    };
    let (change, value) = match action["kind"].as_str() {
        Some("writeServerFile") => {
            let content = ui::text(action, "content");
            (
                format!(
                    "Replace all of {} with these {} lines ({} bytes)",
                    shown("relativePath"),
                    content.lines().count(),
                    content.len()
                ),
                shown("content"),
            )
        }
        Some("setServerProperty") => (
            format!("Set {} in server.properties to", shown("key")),
            shown("value"),
        ),
        Some("sendServerCommand") => ("Send this console command".into(), shown("command")),
        _ => return shown("label"),
    };
    format!("{}\n\n{change} on {server}:\n\n{value}", shown("label"))
}

impl Tui {
    pub fn assistant_enter(&mut self, server: Option<String>) {
        if self.chat.server != server {
            // Proposals act on the server they were made for, not on the one shown now.
            for message in &mut self.chat.messages {
                message.actions.clear();
            }
            self.chat.selected = 0;
            self.chat.server = server;
        }
        self.load("getAiAssistantSettings", json!([]), |t, r| {
            if let Ok(settings) = r {
                t.chat.enabled = settings["enabled"].as_bool();
            }
        });
    }

    fn actions_of_last(&self) -> Vec<Value> {
        self.chat
            .messages
            .iter()
            .rev()
            .find(|m| !m.user)
            .map(|m| m.actions.clone())
            .unwrap_or_default()
    }

    pub fn assistant_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.view = if self.chat.server.is_some() && self.server.is_some() {
                    View::Server
                } else {
                    View::Home
                };
            }
            KeyCode::Up | KeyCode::Down => {
                let len = self.actions_of_last().len();
                ui::mv(&mut self.chat.selected, len, &key);
            }
            KeyCode::PageUp | KeyCode::PageDown => {
                self.chat.scroll_by(key.code == KeyCode::PageUp, 10);
            }
            KeyCode::Char('a') if ui::ctrl(&key, 'a') => {
                let actions = self.actions_of_last();
                let Some(action) = actions.get(self.chat.selected).cloned() else {
                    return self.fail("No proposed action selected");
                };
                let id = ui::text(&action, "serverId");
                let server = self
                    .record(&id)
                    .map(|record| ui::text(record, "name"))
                    .unwrap_or(id);
                self.modal = Some(Modal::confirm(
                    "Apply change",
                    review(&action, &server),
                    move |t| {
                        let server = t.chat.server.clone();
                        t.run(
                            "applyAiAssistantAction",
                            json!([action]),
                            move |t, r| match r {
                                Ok(v) => {
                                    let undo =
                                        v["undoAction"].is_object() && t.chat.server == server;
                                    t.chat.selected = 0;
                                    t.chat.push(Message {
                                        user: false,
                                        failed: false,
                                        text: ui::text(&v, "message"),
                                        actions: undo
                                            .then(|| v["undoAction"].clone())
                                            .into_iter()
                                            .collect(),
                                    });
                                }
                                Err(error) => t.fail(error),
                            },
                        );
                    },
                ));
            }
            KeyCode::Enter => {
                if self.chat.sending {
                    return;
                }
                let body = self.chat.input.take().trim().to_owned();
                if body.is_empty() {
                    return;
                }
                self.chat.push(Message {
                    user: true,
                    failed: false,
                    text: body,
                    actions: Vec::new(),
                });
                self.chat.selected = 0;
                self.chat.sending = true;
                let mut history = vec![json!({"role": "assistant", "content": GREETING})];
                let said: Vec<&Message> = self.chat.messages.iter().filter(|m| !m.failed).collect();
                let recent = &said[said.len().saturating_sub(SENT_MESSAGES)..];
                history.extend(recent.iter().map(|m| {
                    json!({"role": if m.user { "user" } else { "assistant" }, "content": m.text})
                }));
                let mut context =
                    json!({"route": "/terminal", "pageTitle": "Terminal", "pageDetail": ""});
                if let Some(id) = &self.chat.server {
                    context["serverId"] = json!(id);
                }
                if let Ok(locale) = std::env::var("LANG") {
                    context["locale"] = json!(
                        locale
                            .split('.')
                            .next()
                            .unwrap_or(&locale)
                            .replace('_', "-")
                    );
                }
                let server = self.chat.server.clone();
                self.run(
                    "sendAiAssistantMessage",
                    json!([{"messages": history, "context": context}]),
                    move |t, r| {
                        t.chat.sending = false;
                        t.chat.selected = 0;
                        match r {
                            Ok(v) => t.chat.push(Message {
                                user: false,
                                failed: false,
                                text: ui::text(&v, "reply"),
                                actions: v["actions"]
                                    .as_array()
                                    .filter(|_| t.chat.server == server)
                                    .cloned()
                                    .unwrap_or_default(),
                            }),
                            Err(error) => t.chat.push(Message {
                                user: false,
                                failed: true,
                                text: format!("⚠ {error}"),
                                actions: Vec::new(),
                            }),
                        }
                    },
                );
            }
            _ => {
                self.chat.input.handle(&key);
            }
        }
    }

    pub fn assistant_draw(&mut self, frame: &mut Frame, area: Rect) {
        let [log, actions_area, input] = {
            let n = self.actions_of_last().len() as u16;
            Layout::vertical([
                Constraint::Fill(1),
                Constraint::Length(if n > 0 { n + 4 } else { 0 }),
                Constraint::Length(3),
            ])
            .areas(area)
        };
        let width = log.width.saturating_sub(4).max(10) as usize;
        let height = log.height.saturating_sub(2) as usize;
        let mut rows: Vec<Line> = Vec::new();
        let mut push = |who: &str, color: Color, text: &str| {
            rows.push(Line::styled(
                who.to_owned(),
                Style::new().fg(color).add_modifier(Modifier::BOLD),
            ));
            for row in wrap(text, width) {
                rows.push(Line::raw(format!(" {row}")));
            }
            rows.push(Line::raw(""));
        };
        push("Catalyst", ACCENT, GREETING);
        if self.chat.enabled == Some(false) {
            push(
                "Note",
                WARN,
                "The assistant is switched off. Turn it on and add an API key in Preferences (Dashboard › p).",
            );
        }
        for message in &self.chat.messages {
            if message.user {
                push("You", ui::GOOD, &message.text);
            } else {
                push("Catalyst", ACCENT, &message.text);
            }
        }
        if self.chat.sending {
            rows.push(Line::styled("Catalyst is thinking…", dim()));
        }
        let bottom = rows.len().saturating_sub(height);
        self.chat.scroll = self.chat.scroll.min(bottom);
        let start = bottom - self.chat.scroll;
        let title = match &self.chat.server {
            Some(id) => format!(
                "Catalyst AI · {}",
                self.record(id)
                    .map(|r| ui::text(r, "name"))
                    .unwrap_or_default()
            ),
            None => "Catalyst AI".into(),
        };
        frame.render_widget(
            Paragraph::new(rows[start..].to_vec()).block(ui::block(title)),
            log,
        );
        let actions = self.actions_of_last();
        if !actions.is_empty() {
            let items = actions
                .iter()
                .enumerate()
                .map(|(i, a)| {
                    let style = if i == self.chat.selected {
                        Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)
                    } else {
                        Style::new()
                    };
                    Line::styled(
                        format!(
                            "{} {}",
                            if i == self.chat.selected { "▸" } else { " " },
                            ui::text(a, "label")
                        ),
                        style,
                    )
                })
                .collect::<Vec<_>>();
            frame.render_widget(
                Paragraph::new(items)
                    .block(ui::block("Proposed changes (↑↓ select, Ctrl-A apply)")),
                actions_area,
            );
        }
        let mut line = vec![Span::styled("› ", Style::new().fg(ACCENT))];
        line.extend(self.chat.input.line(true).spans);
        frame.render_widget(
            Paragraph::new(Line::from(line)).block(ui::field("Message")),
            input,
        );
    }
}
