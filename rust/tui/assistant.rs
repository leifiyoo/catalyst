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

pub struct Message {
    user: bool,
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
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut rows = Vec::new();
    for paragraph in text.lines() {
        let mut row = String::new();
        for word in paragraph.split_whitespace() {
            let mut word = word.to_owned();
            while word.chars().count() > width {
                if !row.is_empty() {
                    rows.push(std::mem::take(&mut row));
                }
                rows.push(word.chars().take(width).collect());
                word = word.chars().skip(width).collect();
            }
            if row.chars().count() + word.chars().count() + usize::from(!row.is_empty()) > width {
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

impl Tui {
    pub fn assistant_enter(&mut self) {
        self.run("getAiAssistantSettings", json!([]), |t, r| {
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
            KeyCode::Char('a') if ui::ctrl(&key, 'a') => {
                let actions = self.actions_of_last();
                let Some(action) = actions.get(self.chat.selected).cloned() else {
                    return self.fail("No proposed action selected");
                };
                self.modal = Some(Modal::confirm(
                    "Apply change",
                    ui::text(&action, "label"),
                    move |t| {
                        t.run("applyAiAssistantAction", json!([action]), |t, r| match r {
                            Ok(v) => t.chat.messages.push(Message {
                                user: false,
                                text: ui::text(&v, "message"),
                                actions: v["undoAction"]
                                    .as_object()
                                    .map(|_| vec![v["undoAction"].clone()])
                                    .unwrap_or_default(),
                            }),
                            Err(error) => t.fail(error),
                        });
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
                self.chat.messages.push(Message {
                    user: true,
                    text: body,
                    actions: Vec::new(),
                });
                self.chat.selected = 0;
                self.chat.sending = true;
                let mut history = vec![json!({"role": "assistant", "content": GREETING})];
                history.extend(self.chat.messages.iter().map(|m| {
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
                self.run(
                    "sendAiAssistantMessage",
                    json!([{"messages": history, "context": context}]),
                    |t, r| {
                        t.chat.sending = false;
                        match r {
                            Ok(v) => t.chat.messages.push(Message {
                                user: false,
                                text: ui::text(&v, "reply"),
                                actions: v["actions"].as_array().cloned().unwrap_or_default(),
                            }),
                            Err(error) => t.chat.messages.push(Message {
                                user: false,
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
                Constraint::Length(if n > 0 { n + 2 } else { 0 }),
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
        let start = rows.len().saturating_sub(height);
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
