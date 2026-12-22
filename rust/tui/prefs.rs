use crate::{
    app::{Tui, View},
    ui::{self, ACCENT, GOOD, Modal, dim, list},
};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::{Constraint, Layout, Rect},
    prelude::*,
    widgets::Paragraph,
};
use serde_json::{Value, json};

#[derive(Default)]
pub struct Prefs {
    selected: usize,
    /// Unknown until loaded, so that a toggle never flips a guess.
    ngrok_enabled: Option<bool>,
    token: Option<String>,
    ai: Value,
}

#[derive(Clone, Copy)]
enum Row {
    NgrokEnabled,
    NgrokToken,
    NgrokRemove,
    AiEnabled,
    AiProvider,
    AiModel,
    AiBase,
    AiKey,
    Java,
    Updates,
}

const ROWS: [Row; 10] = [
    Row::NgrokEnabled,
    Row::NgrokToken,
    Row::NgrokRemove,
    Row::AiEnabled,
    Row::AiProvider,
    Row::AiModel,
    Row::AiBase,
    Row::AiKey,
    Row::Java,
    Row::Updates,
];

const PROVIDERS: [(&str, &str); 4] = [
    ("openai", "OpenAI"),
    ("openrouter", "OpenRouter"),
    ("groq", "Groq"),
    ("custom", "Custom OpenAI-compatible"),
];

impl Tui {
    pub fn prefs_enter(&mut self) {
        self.load("isNgrokEnabled", json!([]), |t, r| match r {
            Ok(v) => t.prefs.ngrok_enabled = Some(v.as_bool() == Some(true)),
            Err(error) => t.fail(error),
        });
        self.load("getNgrokAuthtokenCensored", json!([]), |t, r| {
            t.prefs.token = r.ok().and_then(|v| v.as_str().map(str::to_owned));
        });
        self.load("getAiAssistantSettings", json!([]), |t, r| match r {
            Ok(v) => t.prefs.ai = v,
            Err(error) => t.fail(error),
        });
    }

    fn ai_update(&mut self, patch: Value) {
        self.run(
            "updateAiAssistantSettings",
            json!([patch]),
            |t, r| match r {
                Ok(v) => {
                    // An answer that is still on its way was read before this change.
                    t.forget_load("getAiAssistantSettings");
                    t.prefs.ai = v;
                    t.notify("Saved");
                }
                Err(error) => t.fail(error),
            },
        );
    }

    pub fn prefs_key(&mut self, key: KeyEvent) {
        if ui::mv(&mut self.prefs.selected, ROWS.len(), &key) {
            return;
        }
        match key.code {
            KeyCode::Esc => {
                self.view = View::Home;
                return;
            }
            KeyCode::Enter | KeyCode::Char(' ') => {}
            _ => return,
        }
        let ai = self.prefs.ai.clone();
        let row = ROWS[self.prefs.selected];
        let loaded = match row {
            Row::NgrokEnabled => self.prefs.ngrok_enabled.is_some(),
            Row::AiEnabled | Row::AiProvider | Row::AiModel | Row::AiBase | Row::AiKey => {
                ai.is_object()
            }
            _ => true,
        };
        if !loaded {
            return self.notify("Still loading. Try again in a moment.");
        }
        match row {
            Row::NgrokEnabled => {
                let enabled = self.prefs.ngrok_enabled.take() != Some(true);
                self.run("setNgrokEnabled", json!([enabled]), |t, r| {
                    if let Err(error) = r {
                        t.fail(error);
                    }
                    t.prefs_enter();
                });
            }
            Row::NgrokToken => {
                self.modal = Some(Modal::secret(
                    "ngrok authtoken",
                    "From dashboard.ngrok.com/get-started/your-authtoken",
                    |t, token| {
                        if token.is_empty() {
                            return;
                        }
                        t.notify("Checking…");
                        t.run("configureNgrokAuthtoken", json!([token]), |t, r| {
                            t.report(r, "Token saved");
                            t.prefs_enter();
                        });
                    },
                ));
            }
            Row::NgrokRemove => {
                self.modal = Some(Modal::confirm(
                    "Remove token",
                    "Remove the saved ngrok authtoken?",
                    |t| {
                        t.run("removeNgrokAuthtoken", json!([]), |t, r| {
                            t.report(r, "Token removed");
                            t.prefs_enter();
                        });
                    },
                ));
            }
            Row::AiEnabled => {
                let on = ai["enabled"].as_bool() == Some(true);
                self.ai_update(json!({"enabled": !on, "onboardingCompleted": true}));
            }
            Row::AiProvider => {
                self.modal = Some(Modal::select(
                    "Provider",
                    PROVIDERS
                        .iter()
                        .map(|(_, label)| (*label).to_owned())
                        .collect(),
                    |t, index| t.ai_update(json!({"provider": PROVIDERS[index].0})),
                ));
            }
            Row::AiModel => {
                self.modal = Some(Modal::input(
                    "Model",
                    "Empty restores the default",
                    ui::text(&ai, "model"),
                    |t, model| {
                        t.ai_update(json!({"model": model}));
                    },
                ));
            }
            Row::AiBase => {
                self.modal = Some(Modal::input(
                    "Base URL",
                    "Empty restores the default",
                    ui::text(&ai, "baseUrl"),
                    |t, base| {
                        t.ai_update(json!({"baseUrl": base}));
                    },
                ));
            }
            Row::AiKey => {
                self.modal = Some(Modal::secret(
                    "API key",
                    "Stored in the Catalyst data folder. Empty removes it.",
                    |t, key| {
                        t.ai_update(json!({"apiKey": key}));
                    },
                ));
            }
            Row::Java => {
                self.run("discoverJava", json!([]), |t, r| {
                    let body = match r {
                        Ok(Value::Array(found)) if !found.is_empty() => found
                            .iter()
                            .map(|j| format!("Java {}  {}", j["version"], ui::text(j, "path")))
                            .collect::<Vec<_>>()
                            .join("\n"),
                        Ok(_) => "No Java found. Catalyst downloads the right version when a server is created or started.".into(),
                        Err(error) => error,
                    };
                    t.show(Modal::text("Java installations", body));
                });
            }
            Row::Updates => {
                self.notify("Checking…");
                self.run("checkForUpdates", json!([]), |t, r| match r {
                    Ok(v) => {
                        let body = if v["updateAvailable"].as_bool() == Some(true) {
                            format!(
                                "Version {} is available (you have {}).\n\n{}\n\n{}",
                                ui::text(&v, "latestVersion"),
                                ui::text(&v, "currentVersion"),
                                ui::text(&v, "releaseUrl"),
                                ui::text(&v, "releaseNotes")
                            )
                        } else {
                            format!("Catalyst {} is up to date.", ui::text(&v, "currentVersion"))
                        };
                        t.show(Modal::text("Updates", body));
                    }
                    Err(error) => t.fail(error),
                });
            }
        }
    }

    pub fn prefs_draw(&mut self, frame: &mut Frame, area: Rect) {
        let [main, about] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(5)]).areas(area);
        let ai = &self.prefs.ai;
        let flag = |on: Option<bool>| {
            let (text, color) = match on {
                Some(true) => ("on", GOOD),
                Some(false) => ("off", ui::MUTED),
                None => ("…", ui::MUTED),
            };
            Span::styled(text, Style::new().fg(color))
        };
        let provider = PROVIDERS
            .iter()
            .find(|(id, _)| *id == ui::text(ai, "provider"))
            .map_or(String::new(), |(_, label)| (*label).to_owned());
        let rows: Vec<Line> = ROWS
            .iter()
            .map(|row| {
                let (label, value): (&str, Span) = match row {
                    Row::NgrokEnabled => {
                        ("Share servers via ngrok", flag(self.prefs.ngrok_enabled))
                    }
                    Row::NgrokToken => (
                        "ngrok authtoken",
                        Span::raw(self.prefs.token.clone().unwrap_or_else(|| "not set".into())),
                    ),
                    Row::NgrokRemove => ("Remove ngrok token", Span::styled("", dim())),
                    Row::AiEnabled => (
                        "AI assistant",
                        flag(
                            ai.is_object()
                                .then(|| ai["enabled"].as_bool() == Some(true)),
                        ),
                    ),
                    Row::AiProvider => ("  Provider", Span::raw(provider.clone())),
                    Row::AiModel => ("  Model", Span::raw(ui::text(ai, "model"))),
                    Row::AiBase => ("  Base URL", Span::raw(ui::text(ai, "baseUrl"))),
                    Row::AiKey => (
                        "  API key",
                        Span::raw(
                            ai["censoredApiKey"]
                                .as_str()
                                .unwrap_or("not set")
                                .to_owned(),
                        ),
                    ),
                    Row::Java => ("Java installations", Span::styled("show", dim())),
                    Row::Updates => ("Check for updates", Span::styled("run", dim())),
                };
                Line::from(vec![
                    Span::styled(format!("{label:<26}"), dim()),
                    value.patch_style(Style::new().fg(ACCENT)),
                ])
            })
            .collect();
        list(frame, main, "Preferences", rows, self.prefs.selected);
        frame.render_widget(
            Paragraph::new(vec![
                ui::kv("Version", env!("CARGO_PKG_VERSION")),
                ui::kv("Data folder", self.app.root().display().to_string()),
            ])
            .block(ui::block("About")),
            about,
        );
    }
}
