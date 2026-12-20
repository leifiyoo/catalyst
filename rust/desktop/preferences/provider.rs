use gpui_kit::{
    component::{
        Disableable,
        button::Button,
        button::ButtonVariants,
        input::{InputContentType, InputState},
        switch::Switch,
    },
    prelude::FluentBuilder,
    *,
};
use reqwest::Url;
use serde_json::{Value, json};

use super::{
    Assistant, column, failure, group_card, group_title, muted, naked_input, row, run, setting_row,
    settings_separator, text_action,
};
use crate::desktop::design::{Metrics, Palette, TypeRole, capsule, text, typography};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Provider {
    OpenAi,
    OpenRouter,
    Groq,
    Custom,
}

impl Provider {
    const OPTIONS: [Self; 4] = [Self::OpenAi, Self::OpenRouter, Self::Groq, Self::Custom];

    fn details(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            Self::OpenAi => (
                "openai",
                "OpenAI",
                "gpt-4o-mini",
                "https://api.openai.com/v1",
            ),
            Self::OpenRouter => (
                "openrouter",
                "OpenRouter",
                "openai/gpt-4o-mini",
                "https://openrouter.ai/api/v1",
            ),
            Self::Groq => (
                "groq",
                "Groq",
                "llama-3.3-70b-versatile",
                "https://api.groq.com/openai/v1",
            ),
            Self::Custom => (
                "custom",
                "Custom",
                "gpt-4o-mini",
                "http://localhost:1234/v1",
            ),
        }
    }
}

struct Saved {
    enabled: bool,
    provider: Provider,
    model: String,
    base_url: String,
    has_key: bool,
}

impl Saved {
    fn from_value(value: Value) -> Option<Self> {
        Some(Self {
            enabled: value["enabled"].as_bool()?,
            provider: Provider::OPTIONS
                .into_iter()
                .find(|provider| provider.details().0 == text(&value, "provider"))?,
            model: text(&value, "model").into(),
            base_url: text(&value, "baseUrl").into(),
            has_key: value["hasApiKey"].as_bool()?,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Save {
    Toggle,
    Settings,
}

pub(super) struct Setup {
    saved: Option<Saved>,
    draft_provider: Provider,
    pub(super) model: Entity<InputState>,
    pub(super) url: Entity<InputState>,
    pub(super) key: Entity<InputState>,
    pub(super) loading: bool,
    pub(super) load_error: bool,
    saving: Option<Save>,
    pub(super) save_error: Option<&'static str>,
    pub(super) saved_notice: bool,
}

impl Setup {
    pub(super) fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            saved: None,
            draft_provider: Provider::OpenAi,
            model: cx.new(|cx| InputState::new(window, cx)),
            url: cx.new(|cx| InputState::new(window, cx)),
            key: cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder("No key entered")
            }),
            loading: false,
            load_error: false,
            saving: None,
            save_error: None,
            saved_notice: false,
        }
    }

    pub(super) fn ready(&self) -> bool {
        self.saving.is_none()
            && self
                .saved
                .as_ref()
                .is_some_and(|s| s.enabled && (s.has_key || s.provider == Provider::Custom))
    }

    pub(super) fn enabled(&self) -> bool {
        self.saved.as_ref().is_some_and(|s| s.enabled)
    }

    pub(super) fn provider_name(&self) -> &'static str {
        self.saved
            .as_ref()
            .map_or("", |saved| saved.provider.details().1)
    }

    pub(super) fn saving(&self) -> bool {
        self.saving.is_some()
    }

    fn same_endpoint(&self, saved: &Saved, url: &str) -> bool {
        if self.draft_provider != saved.provider {
            return false;
        }
        Url::parse(url.trim()).is_ok_and(|url| {
            url.as_str().trim_end_matches('/') == saved.base_url.trim_end_matches('/')
        })
    }

    fn set_fields(
        &mut self,
        provider: Provider,
        model: impl Into<SharedString>,
        url: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.draft_provider = provider;
        self.model
            .update(cx, |state, cx| state.set_value(model.into(), window, cx));
        self.url
            .update(cx, |state, cx| state.set_value(url.into(), window, cx));
        self.key
            .update(cx, |state, cx| state.set_value("", window, cx));
    }
}

impl Assistant {
    pub(super) fn load_provider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.setup.loading {
            return;
        }
        self.setup.loading = true;
        self.setup.load_error = false;
        run(
            self.app.clone(),
            "getAiAssistantSettings",
            json!([]),
            window,
            cx,
            |this, result, window, cx| {
                this.setup.loading = false;
                if let Some(saved) = result.ok().and_then(Saved::from_value) {
                    this.setup.set_fields(
                        saved.provider,
                        saved.model.clone(),
                        saved.base_url.clone(),
                        window,
                        cx,
                    );
                    this.setup.saved = Some(saved);
                } else {
                    this.setup.load_error = true;
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    pub(super) fn submit_provider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_provider(Save::Settings, self.setup.enabled(), window, cx);
    }

    fn save_provider(
        &mut self,
        operation: Save,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let setup = &self.setup;
        let Some(saved) = setup.saved.as_ref().filter(|_| setup.saving.is_none()) else {
            return;
        };
        let provider = setup.draft_provider;
        let (model, url, key) = (
            setup.model.read(cx).value(),
            setup.url.read(cx).value(),
            setup.key.read(cx).value(),
        );
        let (model, url, key) = (model.trim(), url.trim(), key.trim());
        let same_endpoint = setup.same_endpoint(saved, url);
        let invalid = if model.is_empty() {
            Some((&setup.model, "Enter a model name."))
        } else if !Url::parse(url).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none()
        }) {
            Some((
                &setup.url,
                "Enter an HTTP or HTTPS base URL without credentials or a fragment.",
            ))
        } else if enabled
            && provider != Provider::Custom
            && key.is_empty()
            && !(saved.has_key && same_endpoint)
        {
            Some((
                &setup.key,
                "Enter an API key for this provider and endpoint.",
            ))
        } else {
            None
        };
        if let Some((input, error)) = invalid {
            input.update(cx, |state, cx| state.focus(window, cx));
            self.setup.save_error = Some(error);
            self.setup.saved_notice = false;
            cx.notify();
            return;
        }
        let mut updates = json!({
            "enabled": enabled, "onboardingCompleted": true,
            "provider": provider.details().0, "model": model, "baseUrl": url,
        });
        if !key.is_empty() || !same_endpoint {
            updates["apiKey"] = json!(key);
        }
        self.write_provider(operation, updates, window, cx);
    }

    fn write_provider(
        &mut self,
        operation: Save,
        update: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.setup.saving.is_some() {
            return;
        }
        self.setup.saving = Some(operation);
        self.setup.save_error = None;
        self.setup.saved_notice = false;
        run(
            self.app.clone(),
            "updateAiAssistantSettings",
            json!([update]),
            window,
            cx,
            move |this, result, window, cx| {
                this.setup.saving = None;
                if let Some(saved) = result.ok().and_then(Saved::from_value) {
                    if operation != Save::Toggle {
                        this.setup.set_fields(
                            saved.provider,
                            saved.model.clone(),
                            saved.base_url.clone(),
                            window,
                            cx,
                        );
                    }
                    this.setup.saved = Some(saved);
                    this.setup.saved_notice = operation == Save::Settings;
                } else {
                    this.setup.save_error =
                        Some("Couldn’t save assistant settings. Check the settings and try again.");
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    pub(super) fn provider_form(&self, owner: &Entity<Self>, cx: &App) -> Div {
        let setup = &self.setup;
        if setup.load_error {
            return self.provider_error(owner, cx);
        }
        let Some(saved) = setup.saved.as_ref().filter(|_| !setup.loading) else {
            return muted("Loading…", cx);
        };
        let p = Palette::of(cx);
        let busy = setup.saving();
        let toggle = owner.downgrade();
        let save = owner.downgrade();
        column()
            .gap(px(Metrics::PAGE_INSET))
            .child(
                group_card(cx).child(
                    setting_row(
                        "Assistant",
                        Some("Chat about your servers and let it propose changes you approve."),
                        cx,
                    )
                    .child(
                        Switch::new("assistant-enabled")
                            .accessibility_label("Enable assistant")
                            .color(p.accent)
                            .checked(saved.enabled)
                            .disabled(busy)
                            .on_change(move |enabled, window, cx| {
                                let _ = toggle.update(cx, |this, cx| {
                                    this.write_provider(
                                        Save::Toggle,
                                        json!({"enabled": enabled, "onboardingCompleted": true}),
                                        window,
                                        cx,
                                    );
                                });
                            }),
                    ),
                ),
            )
            .child(
                group_card(cx)
                    .child(group_title("Connection", cx))
                    .child(setting_row("Provider", None, cx).child(self.provider_choice(owner, cx)))
                    .child(settings_separator(cx))
                    .child(self.connection_fields(saved, cx)),
            )
            .when_some(setup.save_error, |body, error| {
                body.child(failure(error, cx))
            })
            .child(
                row()
                    .justify_between()
                    .gap_3()
                    .child(
                        muted(
                            if setup.saved_notice {
                                "Saved."
                            } else {
                                "Chats go to the provider you pick. The key stays on this device."
                            },
                            cx,
                        )
                        .flex_1(),
                    )
                    .child(
                        capsule("save-ai-settings")
                            .primary()
                            .label("Save")
                            .loading(setup.saving == Some(Save::Settings))
                            .disabled(busy && setup.saving != Some(Save::Settings))
                            .on_click(move |_, window, cx| {
                                let _ =
                                    save.update(cx, |this, cx| this.submit_provider(window, cx));
                            }),
                    ),
            )
    }

    /// Providers as a row of pills, so the choice reads at a glance and never wraps.
    fn provider_choice(&self, owner: &Entity<Self>, cx: &App) -> Div {
        let p = Palette::of(cx);
        let busy = self.setup.saving();
        row()
            .gap(px(2.))
            .p(px(3.))
            .rounded_full()
            .bg(p.background)
            .children(Provider::OPTIONS.map(|provider| {
                let (id, label, ..) = provider.details();
                let active = self.setup.draft_provider == provider;
                let choose = owner.downgrade();
                Button::new(id)
                    .ghost()
                    .rounded_full()
                    .compact()
                    .h(px(28.))
                    .px_3()
                    .bg(if active {
                        p.control
                    } else {
                        p.background.opacity(0.)
                    })
                    .disabled(busy)
                    .child(
                        typography(TypeRole::Footnote)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if active { p.text } else { p.muted })
                            .child(label),
                    )
                    .on_click(move |_, window, cx| {
                        let _ = choose.update(cx, |this, cx| {
                            if this.setup.draft_provider != provider {
                                let (_, _, model, url) = provider.details();
                                this.setup.set_fields(provider, model, url, window, cx);
                                this.setup.save_error = None;
                                this.setup.saved_notice = false;
                                cx.notify();
                            }
                        });
                    })
            }))
    }

    fn connection_fields(&self, saved: &Saved, cx: &App) -> Div {
        let setup = &self.setup;
        let busy = setup.saving();
        let url = setup.url.read(cx).value();
        let key_hint = if saved.has_key && setup.same_endpoint(saved, &url) {
            "Saved. Leave empty to keep it."
        } else if setup.draft_provider == Provider::Custom {
            "Optional for your endpoint"
        } else {
            "From your provider's dashboard"
        };
        let field = |input| div().w(px(300.)).child(input);
        column()
            .child(
                setting_row("Model", None, cx)
                    .child(field(naked_input("Model", &setup.model, cx).disabled(busy))),
            )
            .child(settings_separator(cx))
            .child(
                setting_row(
                    "Base URL",
                    (setup.draft_provider == Provider::Custom)
                        .then_some("OpenAI-compatible endpoint"),
                    cx,
                )
                .child(field(
                    naked_input("Base URL", &setup.url, cx)
                        .content_type(InputContentType::Url)
                        .disabled(busy),
                )),
            )
            .child(settings_separator(cx))
            .child(
                setting_row("API key", Some(key_hint), cx).child(field(
                    naked_input("API key", &setup.key, cx)
                        .content_type(InputContentType::NewPassword)
                        .disabled(busy),
                )),
            )
    }

    pub(super) fn provider_error(&self, owner: &Entity<Self>, cx: &App) -> Div {
        let target = owner.downgrade();
        column()
            .gap_2()
            .child(failure("Couldn’t load assistant settings.", cx))
            .child(text_action("retry-assistant-provider", "Retry").on_click(
                move |_, window, cx| {
                    let _ = target.update(cx, |this, cx| this.load_provider(window, cx));
                },
            ))
    }
}
