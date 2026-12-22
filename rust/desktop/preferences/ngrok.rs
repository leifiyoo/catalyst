mod token;

use std::{sync::Arc, time::Duration};

use catalyst::App as Backend;
use gpui_kit::{
    component::{
        Disableable, WindowExt,
        button::ButtonVariants,
        dialog::DialogId,
        input::{InputContentType, InputEvent, InputState},
        progress::Progress,
    },
    prelude::FluentBuilder,
    *,
};
use serde_json::json;

use super::{
    column, failure, group_card, group_title, muted, naked_input, ok, row, run, setting_row,
    settings_separator, text_action,
};
use crate::desktop::design::{Metrics, Palette, TypeRole, capsule, typography};

const PROGRESS: &str = "ngrokInstallProgress";
const DASHBOARD: &str = "https://dashboard.ngrok.com/get-started/your-authtoken";

#[derive(Clone, Copy, PartialEq, Eq)]
enum TokenAction {
    Save,
    Remove,
}

pub(super) struct Ngrok {
    app: Arc<Backend>,
    started: bool,
    enabled: Option<bool>,
    enabled_busy: bool,
    enabled_error: Option<&'static str>,
    token: Option<Option<String>>,
    token_loading: bool,
    token_error: bool,
    input: Entity<InputState>,
    dialog: Option<(DialogId, TokenAction)>,
    dialog_status: Option<&'static str>,
    dialog_error: Option<&'static str>,
    installing: bool,
    progress: Option<f32>,
    progress_task: Option<Task<()>>,
    installed: bool,
    install_error: bool,
    opening_dashboard: bool,
    link_error: bool,
}

impl Ngrok {
    pub(super) fn new(app: Arc<Backend>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("No authtoken entered")
        });
        cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. }
                if this
                    .dialog
                    .is_some_and(|(_, action)| action == TokenAction::Save) =>
            {
                this.submit_token(window, cx)
            }
            InputEvent::Change if this.dialog_error.is_some() => {
                this.dialog_error = None;
                cx.notify();
            }
            _ => {}
        })
        .detach();
        Self {
            app,
            started: false,
            enabled: None,
            enabled_busy: false,
            enabled_error: None,
            token: None,
            token_loading: false,
            token_error: false,
            input,
            dialog: None,
            dialog_status: None,
            dialog_error: None,
            installing: false,
            progress: None,
            progress_task: None,
            installed: false,
            install_error: false,
            opening_dashboard: false,
            link_error: false,
        }
    }

    pub(super) fn ensure_loaded(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.started {
            self.started = true;
            self.request_enabled(None, window, cx);
            self.load_token(window, cx);
            // The answer covers the agent for every server, so no server has to be named.
            run(
                self.app.clone(),
                "getNgrokStatus",
                json!([""]),
                window,
                cx,
                |this, result, _, _| {
                    this.installed |= result.is_ok_and(|status| status["installed"] == true);
                },
            );
        }
    }

    fn request_enabled(
        &mut self,
        enabled: Option<bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.enabled_busy {
            return;
        }
        self.enabled_busy = true;
        self.enabled_error = None;
        let (action, args) = enabled.map_or(("isNgrokEnabled", json!([])), |value| {
            ("setNgrokEnabled", json!([value]))
        });
        run(
            self.app.clone(),
            action,
            args,
            window,
            cx,
            move |this, result, _, cx| {
                this.enabled_busy = false;
                if let Some(value) = result
                    .ok()
                    .and_then(|result| enabled.or_else(|| result.as_bool()))
                {
                    this.enabled = Some(value);
                } else {
                    this.enabled_error = Some(if enabled.is_some() {
                        "Couldn’t save the ngrok preference. Try again."
                    } else {
                        "Couldn’t load the ngrok preference. Try again."
                    });
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn load_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.token_loading = true;
        self.token_error = false;
        run(
            self.app.clone(),
            "getNgrokAuthtokenCensored",
            json!([]),
            window,
            cx,
            |this, result, _, cx| {
                this.token_loading = false;
                match result {
                    Ok(value) if value.is_string() || value.is_null() => {
                        this.token = Some(value.as_str().map(str::to_owned))
                    }
                    _ => this.token_error = true,
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.installing {
            return;
        }
        self.install_error = false;
        self.installing = true;
        self.progress = None;
        let app = self.app.clone();
        let mut revision = app.event_revision(PROGRESS);
        self.progress_task = Some(cx.spawn_in(window, async move |view, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(180))
                    .await;
                if let Some((next_revision, value)) = app.event(PROGRESS, revision) {
                    revision = next_revision;
                    if view
                        .update_in(cx, |this, _, cx| {
                            this.progress = value["percent"]
                                .as_f64()
                                .filter(|percent| (0.0..=100.0).contains(percent))
                                .map(|n| n as f32);
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }));
        run(
            self.app.clone(),
            "installNgrok",
            json!([]),
            window,
            cx,
            |this, result, _, cx| {
                this.installing = false;
                this.progress_task = None;
                this.installed = result.is_ok_and(|value| ok(&value));
                this.install_error = !this.installed;
                cx.notify();
            },
        );
        cx.notify();
    }

    fn open_dashboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.opening_dashboard = true;
        self.link_error = false;
        run(
            self.app.clone(),
            "openExternal",
            json!([DASHBOARD]),
            window,
            cx,
            |this, result, _, cx| {
                this.opening_dashboard = false;
                this.link_error = result.is_err();
                cx.notify();
            },
        );
        cx.notify();
    }
}

impl Render for Ngrok {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let token = self.token.as_ref().and_then(Option::as_deref);
        let credential_hint = if self.token_loading {
            "Loading authtoken status"
        } else if self.token_error {
            "Authtoken status unavailable"
        } else {
            token.unwrap_or("Not configured")
        };
        let token_button = |action| {
            let (id, label) = match action {
                TokenAction::Save if token.is_some() => ("save-token", "Change Authtoken"),
                TokenAction::Save => ("save-token", "Add authtoken"),
                TokenAction::Remove => ("remove-token", "Remove Authtoken"),
            };
            text_action(id, label).disabled(self.installing).on_click(
                cx.listener(move |this, _, window, cx| this.open_token(action, window, cx)),
            )
        };

        column()
            .gap(px(Metrics::PAGE_INSET))
            .child(
                group_card(cx)
                    .child(group_title("ngrok", cx))
                    .child(
                        setting_row(
                            "Public tunnels",
                            Some("Share a public address for a server."),
                            cx,
                        )
                        .child(
                            crate::desktop::toggle::Toggle::new("enable-ngrok")
                                .accessibility_label("Public tunnels")
                                .checked(self.enabled.unwrap_or(false))
                                .disabled(self.enabled_busy || self.enabled.is_none())
                                .on_change(cx.listener(|this, checked: &bool, window, cx| {
                                    this.request_enabled(Some(*checked), window, cx)
                                })),
                        ),
                    )
                    .when(self.enabled_busy, |body| {
                        body.child(muted(
                            if self.enabled.is_some() {
                                "Saving ngrok preference"
                            } else {
                                "Loading ngrok preference"
                            },
                            cx,
                        ))
                    })
                    .when_some(self.enabled_error, |body, message| {
                        body.child(failure(message, cx))
                            .when(self.enabled.is_none(), |body| {
                                body.child(
                                    text_action("retry-ngrok-enabled", "Retry Preference")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.request_enabled(None, window, cx)
                                        })),
                                )
                            })
                    })
                    .child(settings_separator(cx))
                    .child(
                        setting_row("Authtoken", Some(credential_hint), cx).child(
                            row()
                                .gap(px(Metrics::TITLE_GAP))
                                .flex_wrap()
                                .when(
                                    self.token.is_some()
                                        && !self.token_loading
                                        && !self.token_error,
                                    |body| {
                                        body.child(token_button(TokenAction::Save))
                                            .when(token.is_some(), |body| {
                                                body.child(token_button(TokenAction::Remove))
                                            })
                                    },
                                )
                                .when(self.token_error, |body| {
                                    body.child(
                                        text_action("retry-ngrok-token", "Retry Authtoken Status")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.load_token(window, cx)
                                            })),
                                    )
                                }),
                        ),
                    )
                    .when(self.token_error, |body| {
                        body.child(failure(
                            "Couldn’t load the authtoken status. Try again.",
                            cx,
                        ))
                    })
                    .child(settings_separator(cx))
                    .child(
                        setting_row(
                            "ngrok dashboard",
                            Some("Find your account’s authtoken."),
                            cx,
                        )
                        .child(
                            text_action("ngrok-dashboard", "Open dashboard")
                                .disabled(self.opening_dashboard)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_dashboard(window, cx)
                                })),
                        ),
                    )
                    .when(self.link_error, |body| {
                        body.child(failure(
                            "Couldn’t open the ngrok dashboard in your browser.",
                            cx,
                        ))
                    }),
            )
            .child(
                group_card(cx)
                    .child(group_title("Installation", cx))
                    .child(
                        setting_row(
                            "ngrok agent",
                            Some(if self.installed {
                                "Installed"
                            } else {
                                "Required to open a public tunnel."
                            }),
                            cx,
                        )
                        .when(!self.installed, |body| {
                            body.child(
                                capsule("install-ngrok")
                                    .primary()
                                    .label("Install ngrok")
                                    .loading(self.installing)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.install(window, cx)),
                                    ),
                            )
                        }),
                    )
                    .when(self.installing, |body| {
                        body.child(
                            Progress::new("ngrok-progress")
                                .loading(self.progress.is_none())
                                .value(self.progress.unwrap_or_default()),
                        )
                    })
                    .when(self.install_error, |body| {
                        body.child(failure(
                            "Couldn’t install ngrok. Check your connection and try again.",
                            cx,
                        ))
                    }),
            )
    }
}
