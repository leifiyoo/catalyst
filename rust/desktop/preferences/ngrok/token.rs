use crate::desktop::tray::TrayExt;

use super::*;

impl Ngrok {
    pub(super) fn open_token(
        &mut self,
        action: TokenAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog.is_some() || self.installing {
            return;
        }
        let target = cx.weak_entity();
        let dialog = window.open_tray(cx, move |dialog, _, cx| {
            let cancel = target.clone();
            dialog
                .title(if action == TokenAction::Save {
                    "ngrok Authtoken"
                } else {
                    "Remove Authtoken"
                })
                .overlay_closable(false)
                .on_ok(|_, _, _| false)
                .on_cancel(move |_, window, cx| {
                    cancel
                        .update(cx, |this, cx| {
                            if this.dialog_status.is_some() {
                                return false;
                            }
                            this.clear_token_dialog(window, cx);
                            true
                        })
                        .unwrap_or(true)
                })
                .when_some(target.upgrade(), |dialog, owner| {
                    dialog.child(owner.read(cx).token_dialog(action, &owner, cx))
                })
        });
        self.dialog = Some((dialog, action));
        cx.notify();
        if action == TokenAction::Save {
            cx.on_next_frame(window, |this, window, cx| {
                if this
                    .dialog
                    .is_some_and(|(_, action)| action == TokenAction::Save)
                {
                    this.input.update(cx, |state, cx| state.focus(window, cx));
                }
            });
        }
    }

    pub(super) fn token_dialog(&self, action: TokenAction, owner: &Entity<Self>, cx: &App) -> Div {
        let save = action == TokenAction::Save;
        let busy = self.dialog_status.is_some();
        let cancel = owner.downgrade();
        let confirm = owner.downgrade();
        column()
            .gap(px(Metrics::GRID_GUTTER))
            .child(
                typography(TypeRole::Body)
                    .text_color(Palette::of(cx).muted)
                    .child(if save {
                        "Catalyst checks the authtoken format locally. ngrok checks your account when you start sharing."
                    } else {
                        "You’ll need another authtoken before starting new public tunnels."
                    }),
            )
            .when(save, |body| {
                body.child(
                    column()
                        .child(typography(TypeRole::Label).child("New Authtoken"))
                        .child(
                            naked_input("New Authtoken", &self.input, cx)
                                .content_type(InputContentType::NewPassword)
                                .disabled(busy),
                        ),
                )
            })
            .when_some(self.dialog_error, |body, error| {
                body.child(failure(error, cx))
            })
            .when_some(self.dialog_status, |body, status| {
                body.child(muted(status, cx))
            })
            .child(
                row()
                    .justify_end()
                    .gap(px(Metrics::GRID_GUTTER))
                    .child(
                        capsule("cancel-token")
                            .secondary()
                            .label("Cancel")
                            .disabled(busy)
                            .on_click(move |_, window, cx| {
                                let _ = cancel.update(cx, |this, cx| this.close_token(window, cx));
                            }),
                    )
                    .child(
                        capsule("confirm-token")
                            .label(if save {
                                "Save Authtoken"
                            } else {
                                "Remove Authtoken"
                            })
                            .when(save, ButtonVariants::primary)
                            .when(!save, ButtonVariants::danger)
                            .loading(busy)
                            .on_click(move |_, window, cx| {
                                let _ =
                                    confirm.update(cx, |this, cx| this.submit_token(window, cx));
                            }),
                    ),
            )
    }

    pub(super) fn clear_token_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dialog = None;
        self.dialog_error = None;
        self.input
            .update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();
    }

    pub(super) fn close_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((id, _)) = self.dialog.filter(|_| self.dialog_status.is_none()) {
            self.clear_token_dialog(window, cx);
            window.close_dialog_by_id(id, cx);
        }
    }

    pub(super) fn submit_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, action)) = self.dialog.filter(|_| self.dialog_status.is_none()) else {
            return;
        };
        self.dialog_error = None;
        if action == TokenAction::Remove {
            self.dialog_status = Some("Removing authtoken");
            run(
                self.app.clone(),
                "removeNgrokAuthtoken",
                json!([]),
                window,
                cx,
                |this, result, window, cx| {
                    this.dialog_status = None;
                    if result.is_ok_and(|value| ok(&value)) {
                        this.token = Some(None);
                        this.close_token(window, cx);
                    } else {
                        this.dialog_error = Some("Couldn’t remove the authtoken. Try again.");
                    }
                    cx.notify();
                },
            );
        } else {
            let key = self.input.read(cx).value();
            let key = key.trim();
            if key.is_empty() {
                self.dialog_error = Some("Enter your ngrok authtoken.");
                self.input.update(cx, |state, cx| state.focus(window, cx));
                cx.notify();
                return;
            }
            let args = json!([key]);
            self.dialog_status = Some("Checking authtoken format");
            run(
                self.app.clone(),
                "validateNgrokAuthtoken",
                args.clone(),
                window,
                cx,
                move |this, result, window, cx| {
                    if result.is_ok_and(|value| value["valid"].as_bool() == Some(true)) {
                        this.save_token(args, window, cx);
                    } else {
                        this.dialog_status = None;
                        this.dialog_error = Some(
                            "The local format check failed. Copy the authtoken from your ngrok dashboard and try again.",
                        );
                        cx.notify();
                    }
                },
            );
        }
        cx.notify();
    }

    pub(super) fn save_token(
        &mut self,
        args: serde_json::Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dialog_status = Some("Saving authtoken");
        run(
            self.app.clone(),
            "configureNgrokAuthtoken",
            args,
            window,
            cx,
            |this, result, window, cx| {
                this.dialog_status = None;
                if result.is_ok_and(|value| ok(&value)) {
                    this.close_token(window, cx);
                    this.load_token(window, cx);
                } else {
                    this.dialog_error = Some(
                        "Couldn’t save the authtoken. Check the ngrok installation and try again.",
                    );
                }
                cx.notify();
            },
        );
        cx.notify();
    }
}
