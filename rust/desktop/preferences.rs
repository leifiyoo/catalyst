use std::{sync::Arc, time::Duration};

use catalyst::App as Backend;
use gpui_kit::{
    component::{
        Disableable,
        button::{Button, ButtonCustomVariant, ButtonVariants},
        input::{Input, InputState},
        radio::{Radio, RadioGroup},
        switch::Switch,
    },
    prelude::FluentBuilder,
    *,
};
use serde_json::{Value, json};

use super::{
    design::{
        Metrics, Palette, TypeRole, column, error as failure, faded, row, scroll, typography,
    },
    motion::Transition,
    run,
};

mod about;
mod assistant;
mod ngrok;
mod provider;

use about::About;
pub use assistant::{Assistant, AssistantEvent};
use ngrok::Ngrok;

pub enum PrefEvent {
    Theme(String),
    AlwaysOnTop(bool),
    HideAddresses(bool),
    AskBeforeClose(bool),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Category {
    Application,
    Connectivity,
    Assistant,
    About,
}

impl Category {
    const TABS: [(Self, &'static str, &'static str); 4] = [
        (Self::Application, "application", "Application"),
        (Self::Connectivity, "connectivity", "Connectivity"),
        (Self::Assistant, "assistant", "Assistant"),
        (Self::About, "about", "About"),
    ];
}

pub struct Preferences {
    app: Arc<Backend>,
    owner: WeakEntity<Self>,
    category: Category,
    tab_transition: Transition,
    theme: String,
    top: bool,
    hide_addresses: bool,
    ask: Option<bool>,
    ask_busy: bool,
    ask_error: Option<&'static str>,
    assistant: Option<Entity<Assistant>>,
    ngrok: Entity<Ngrok>,
    about: About,
}

impl EventEmitter<PrefEvent> for Preferences {}

impl Preferences {
    pub fn new(
        app: Arc<Backend>,
        theme: String,
        top: bool,
        hide_addresses: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let ngrok = cx.new(|cx| Ngrok::new(app.clone(), window, cx));
        cx.defer_in(window, |this, window, cx| this.load_shutdown(window, cx));
        cx.spawn_in(window, async |view, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            let _ = view.update_in(cx, |this, window, cx| {
                if !this.about.checked {
                    this.check_release(true, window, cx);
                }
            });
        })
        .detach();
        Self {
            app,
            owner: cx.weak_entity(),
            category: Category::Application,
            tab_transition: Transition::default(),
            theme,
            top,
            hide_addresses,
            ask: None,
            ask_busy: false,
            ask_error: None,
            assistant: None,
            ngrok,
            about: About::default(),
        }
    }

    pub fn connect_assistant(&mut self, assistant: &Entity<Assistant>, cx: &mut Context<Self>) {
        self.assistant = Some(assistant.clone());
        cx.observe(assistant, |_, _, cx| cx.notify()).detach();
        cx.notify();
    }

    pub fn show_assistant_settings(&mut self, cx: &mut Context<Self>) {
        self.select_category(Category::Assistant, cx);
    }

    fn select_category(&mut self, category: Category, cx: &mut Context<Self>) {
        if self.category != category {
            let forward = category as usize > self.category as usize;
            self.tab_transition.to(if forward {
                Metrics::TAB_TRAVEL
            } else {
                -Metrics::TAB_TRAVEL
            });
            self.category = category;
            cx.notify();
        }
    }

    fn load_shutdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_shutdown(None, window, cx);
    }

    fn request_shutdown(&mut self, ask: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        if self.ask_busy {
            return;
        }
        self.ask_busy = true;
        self.ask_error = None;
        let (action, args) = if let Some(ask) = ask {
            ("updateAppPreferences", json!([{ "askBeforeClose": ask }]))
        } else {
            ("getAppPreferences", json!([]))
        };
        run(
            self.app.clone(),
            action,
            args,
            window,
            cx,
            move |this, result, _, cx| {
                this.ask_busy = false;
                if let Some(ask) = result
                    .ok()
                    .and_then(|value| value["askBeforeClose"].as_bool())
                {
                    this.ask = Some(ask);
                    cx.emit(PrefEvent::AskBeforeClose(ask));
                } else {
                    this.ask_error = Some(if ask.is_some() {
                        "Couldn’t save the shutdown preference. Try again."
                    } else {
                        "Couldn’t load the shutdown preference. Try again."
                    });
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn application(&self, cx: &Context<Self>) -> Div {
        const MODES: [(&str, &str); 3] =
            [("system", "System"), ("light", "Light"), ("dark", "Dark")];
        column()
            .gap(px(Metrics::PAGE_INSET))
            .child(
                group_card(cx)
                    .child(group_title("Appearance", cx))
                    .child(
                        setting_row("Theme", None, cx).child(
                            RadioGroup::horizontal("theme-mode")
                                .flex_none()
                                .flex_wrap()
                                .selected_index(MODES.iter().position(|(id, _)| *id == self.theme))
                                .children(MODES.map(|(id, label)| Radio::new(id).label(label)))
                                .on_change(cx.listener(|this, index: &usize, _, cx| {
                                    let mode = MODES[*index].0;
                                    if this.theme != mode {
                                        this.theme = mode.into();
                                        cx.emit(PrefEvent::Theme(this.theme.clone()));
                                        cx.notify();
                                    }
                                })),
                        ),
                    )
                    .child(settings_separator(cx))
                    .child(
                        setting_row("Always on top", None, cx).child(
                            Switch::new("always-on-top")
                                .accessibility_label("Always on top")
                                .color(Palette::of(cx).accent)
                                .checked(self.top)
                                .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                    this.top = *checked;
                                    cx.emit(PrefEvent::AlwaysOnTop(*checked));
                                    cx.notify();
                                })),
                        ),
                    ),
            )
            .child(
                group_card(cx).child(group_title("Privacy", cx)).child(
                    setting_row(
                        "Hide addresses",
                        Some("Mask server IPs on screen, for streaming or screen sharing."),
                        cx,
                    )
                    .child(
                        Switch::new("hide-addresses")
                            .accessibility_label("Hide addresses")
                            .color(Palette::of(cx).accent)
                            .checked(self.hide_addresses)
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.hide_addresses = *checked;
                                cx.emit(PrefEvent::HideAddresses(*checked));
                                cx.notify();
                            })),
                    ),
                ),
            )
            .child(
                group_card(cx)
                    .child(group_title("Shutdown", cx))
                    .child(
                        setting_row(
                            "Ask before closing",
                            Some("Closing Catalyst stops running servers and tunnels."),
                            cx,
                        )
                        .child(
                            Switch::new("ask-before-close")
                                .accessibility_label("Ask before closing")
                                .color(Palette::of(cx).accent)
                                .checked(self.ask.unwrap_or(true))
                                .disabled(self.ask_busy || self.ask.is_none())
                                .on_change(cx.listener(|this, checked: &bool, window, cx| {
                                    this.request_shutdown(Some(*checked), window, cx);
                                })),
                        ),
                    )
                    .when(self.ask_busy, |body| {
                        body.child(muted(
                            if self.ask.is_some() {
                                "Saving shutdown preference"
                            } else {
                                "Loading shutdown preference"
                            },
                            cx,
                        ))
                    })
                    .when_some(self.ask_error, |body, message| {
                        body.child(failure(message, cx))
                            .when(self.ask.is_none(), |body| {
                                body.child(text_action("retry-shutdown", "Retry").on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.load_shutdown(window, cx)
                                    }),
                                ))
                            })
                    }),
            )
    }
}

impl Render for Preferences {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.category {
            Category::Application => self.application(cx).into_any_element(),
            Category::Connectivity => self.ngrok.clone().into_any_element(),
            Category::Assistant => self
                .assistant
                .as_ref()
                .map_or_else(
                    || muted("Loading assistant settings", cx),
                    |assistant| assistant.read(cx).provider_form(assistant, cx),
                )
                .into_any_element(),
            Category::About => self.about_page(cx).into_any_element(),
        };
        let p = Palette::of(cx);
        column()
            .size_full()
            .min_h_0()
            .items_center()
            .px(px(Metrics::PAGE_INSET))
            .child(
                row()
                    .flex_none()
                    .h(px(Metrics::NAV_HEIGHT))
                    .justify_center()
                    .child(typography(TypeRole::Headline).child("Settings")),
            )
            .child(
                row()
                    .w_full()
                    .max_w(px(640.))
                    .flex_none()
                    .flex_wrap()
                    .children(Category::TABS.map(|(category, id, label)| {
                        let selected = self.category == category;
                        column()
                            .flex_1()
                            .min_w(px(112.))
                            .child(
                                text_action(id, label)
                                    .w_full()
                                    .rounded_none()
                                    .custom(
                                        ButtonCustomVariant::new(cx)
                                            .color(p.background.opacity(0.))
                                            .hover(p.background.opacity(0.))
                                            .active(p.background.opacity(0.)),
                                    )
                                    .text_color(if selected { p.text } else { p.tertiary })
                                    .aria_selected(selected)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.select_category(category, cx);
                                        if category == Category::Connectivity {
                                            this.ngrok.update(cx, |ngrok, cx| {
                                                ngrok.ensure_loaded(window, cx)
                                            });
                                        }
                                    })),
                            )
                            .child(
                                div()
                                    .h(px(2.3))
                                    .when(selected, |line| line.bg(p.text))
                                    .when(!selected, |line| {
                                        line.border_b_1().border_color(p.border)
                                    }),
                            )
                    })),
            )
            .child(
                faded(
                    scroll("preferences-scroll")
                        .py(px(Metrics::PAGE_INSET))
                        .child(self.tab_transition.style(div().child(body), window, cx)),
                    cx,
                )
                .w_full()
                .max_w(px(640.)),
            )
    }
}

fn ok(value: &Value) -> bool {
    value["success"].as_bool() == Some(true)
}

fn muted(message: impl Into<SharedString>, cx: &App) -> Div {
    typography(TypeRole::Subhead)
        .text_color(Palette::of(cx).muted)
        .child(message.into())
}

fn text_action(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    let label = label.into();
    Button::new(id)
        .ghost()
        .h(px(Metrics::CONTROL_HEIGHT))
        .accessibility_label(label.clone())
        .child(
            typography(TypeRole::RowTitle)
                .min_w_0()
                .text_ellipsis()
                .child(label),
        )
}

/// A filled text field: the surface makes it obvious the value can be edited.
fn naked_input(label: &'static str, input: &Entity<InputState>, cx: &App) -> Input {
    let p = Palette::of(cx);
    TypeRole::RowTitle.style(
        Input::new(input)
            .aria_label(label)
            .h(px(Metrics::CONTROL_HEIGHT))
            .px_3()
            .rounded(px(10.))
            .bg(p.background)
            .border_color(p.border),
    )
}

/// A quiet heading above a group of settings, so groups don't read like another row.
fn group_title(title: &'static str, cx: &App) -> Div {
    typography(TypeRole::Footnote)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(Palette::of(cx).muted)
        .pt(px(14.))
        .pb(px(2.))
        .child(title)
}

/// One settings group on its own panel, like the server settings, so groups read as
/// separate blocks with air between them.
fn group_card(cx: &App) -> Div {
    column()
        .px(px(18.))
        .pb(px(6.))
        .rounded(px(16.))
        .bg(Palette::of(cx).panel)
}

fn settings_separator(cx: &App) -> Div {
    div().w_full().h(px(1.)).bg(Palette::of(cx).border)
}

fn setting_row(title: &'static str, detail: Option<&str>, cx: &App) -> Div {
    row()
        .w_full()
        .gap(px(Metrics::GRID_GUTTER))
        .min_h(px(Metrics::SETTINGS_ROW_PITCH))
        .flex_wrap()
        .justify_between()
        .py_1()
        .child(
            column()
                .min_w_0()
                .flex_1()
                .gap(px(3.))
                .child(typography(TypeRole::Label).child(title))
                .when_some(detail, |label, detail| {
                    label.child(muted(detail.to_owned(), cx))
                }),
        )
}
