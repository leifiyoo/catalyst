use crate::desktop::tray::TrayExt;

use super::*;

impl Assistant {
    fn open_review(&mut self, index: ActionIndex, window: &mut Window, cx: &mut Context<Self>) {
        if self.review_tray.is_some() || window.has_active_dialog(cx) {
            return;
        }
        let proposal = self.proposal(index);
        if !self.can_review(proposal) {
            return;
        }
        let title = if proposal.undo {
            "Review Undo"
        } else {
            "Review Server Change"
        };
        let target = cx.weak_entity();
        let cancel = target.clone();
        let dialog = window.open_tray(cx, move |dialog, window, cx| {
            let cancel = cancel.clone();
            dialog
                .title(title)
                .width(px(510.))
                .on_ok(|_, _, _| false)
                .on_cancel(move |_, _, cx| {
                    let _ = cancel.update(cx, |this, cx| {
                        this.review = None;
                        this.review_tray = None;
                        cx.notify();
                    });
                    true
                })
                .when_some(target.upgrade(), |dialog, owner| {
                    let assistant = owner.read(cx);
                    let (content, confirm) =
                        if assistant.review == Some(index) || assistant.review_tray.is_none() {
                            let proposal = assistant.proposal(index);
                            let (description, preview, confirm) = proposal.preview();
                            (
                                Self::review_content(
                                    proposal.target(),
                                    description,
                                    preview,
                                    window,
                                    cx,
                                ),
                                Some(if proposal.undo {
                                    "Confirm Undo"
                                } else {
                                    confirm
                                }),
                            )
                        } else {
                            (
                                failure(
                                    "The server page changed. Reopen the request to review it.",
                                    cx,
                                ),
                                None,
                            )
                        };
                    dialog
                        .child(content)
                        .footer(assistant.review_actions(index, &owner, confirm))
                })
        });
        self.review = Some(index);
        self.review_tray = Some(dialog);
        cx.notify();
    }

    fn review_content(
        server: &str,
        description: String,
        preview: &str,
        window: &Window,
        cx: &App,
    ) -> Div {
        let p = Palette::of(cx);
        column()
            .gap(px(Metrics::GRID_GUTTER))
            .child(
                row()
                    .flex_wrap()
                    .justify_between()
                    .gap(px(Metrics::TITLE_GAP))
                    .child(muted("Target Server", cx))
                    .child(typography(TypeRole::RowTitle).child(server.to_owned())),
            )
            .child(typography(TypeRole::Label).child(description))
            .child(
                scroll("proposal-preview")
                    .flex_none()
                    .max_h(window.viewport_size().height * 0.35)
                    .rounded(px(Metrics::FIELD_RADIUS))
                    .bg(p.inset)
                    .p_3()
                    .child(literal_text(
                        "proposal-content",
                        if preview.is_empty() {
                            "(empty)"
                        } else {
                            preview
                        },
                        true,
                    )),
            )
    }

    fn review_actions(
        &self,
        index: ActionIndex,
        owner: &Entity<Self>,
        confirm: Option<&'static str>,
    ) -> Div {
        let cancel = owner.downgrade();
        let approve = owner.downgrade();
        row()
            .justify_end()
            .gap(px(Metrics::GRID_GUTTER))
            .child(
                capsule("cancel-review")
                    .secondary()
                    .label("Cancel")
                    .on_click(move |_, window, cx| {
                        let _ = cancel.update(cx, |this, cx| this.dismiss_review(window, cx));
                    }),
            )
            .when_some(confirm, |body, confirm| {
                body.child(
                    capsule("approve-proposal")
                        .primary()
                        .label(confirm)
                        .disabled(!self.can_review(self.proposal(index)))
                        .on_click(move |_, window, cx| {
                            let _ = approve.update(cx, |this, cx| this.approve(index, window, cx));
                        }),
                )
            })
    }

    fn proposal_row(&self, index: ActionIndex, proposal: &Proposal, cx: &Context<Self>) -> Div {
        let label = text(&proposal.data, "label");
        let body = column()
            .min_h(px(Metrics::ROW_PITCH))
            .justify_center()
            .gap_1()
            .child(typography(TypeRole::RowTitle).child(if label.is_empty() {
                if proposal.undo {
                    "Proposed Undo"
                } else {
                    "Proposed Server Change"
                }
                .into()
            } else {
                label.to_owned()
            }));
        match proposal.state {
            ActionState::Applying => body.child(muted("Applying approved change", cx)),
            ActionState::Applied => body.child(muted(
                if proposal.undo {
                    "Change undone."
                } else {
                    "Change applied."
                },
                cx,
            )),
            ActionState::Failed => body.child(failure(
                proposal.problem.clone().unwrap_or_else(|| {
                    "Couldn’t confirm the change. Check the target server before trying again."
                        .into()
                }),
                cx,
            )),
            ActionState::Rejected => body.child(muted("Rejected. No change was made.", cx)),
            ActionState::Proposed => body
                .when(self.server.as_deref() != Some(proposal.target()), |body| {
                    body.child(muted(
                        format!("Open server {} to review this change.", proposal.target()),
                        cx,
                    ))
                })
                .child(
                    row()
                        .flex_wrap()
                        .gap(px(Metrics::TITLE_GAP))
                        .child(
                            text_action(
                                "review-proposal",
                                if proposal.undo {
                                    "Review Undo"
                                } else {
                                    "Review Change"
                                },
                            )
                            .disabled(!self.can_review(proposal))
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.open_review(index, window, cx);
                                },
                            )),
                        )
                        .child(
                            text_action("reject-proposal", "Reject").on_click(cx.listener(
                                move |this, _, window, cx| {
                                    let proposal = &mut this.messages[index.0].proposals[index.1];
                                    if proposal.state == ActionState::Proposed {
                                        proposal.state = ActionState::Rejected;
                                        if this.review == Some(index) {
                                            this.dismiss_review(window, cx);
                                        }
                                        cx.notify();
                                    }
                                },
                            )),
                        ),
                ),
        }
    }

    fn message_row(&self, i: usize, message: &Message, cx: &Context<Self>) -> impl IntoElement {
        column()
            .id(("assistant-message", i))
            .gap(px(Metrics::TITLE_GAP))
            .min_w_0()
            .child(
                typography(TypeRole::Label)
                    .text_color(Palette::of(cx).muted)
                    .child(if message.user { "You" } else { "Assistant" }),
            )
            .child(if message.user {
                literal_text("user-message", &message.body, false)
            } else {
                // Model output must not launch links or fetch embedded resources.
                TextView::markdown("assistant-reply", message.body.clone())
                    .selectable(true)
                    .link(|_, _| None)
                    .image_source(|_| ImageSource::Custom(Arc::new(|_, _| None)))
            })
            .children(message.proposals.iter().enumerate().map(|(j, proposal)| {
                div()
                    .id(("proposal", j))
                    .child(self.proposal_row((i, j), proposal, cx))
            }))
    }
}

impl Render for Assistant {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prompts = if self.server.is_some() {
            [
                "What is this page?",
                "Why did this server crash?",
                "Make it possible for more players to join.",
            ]
        } else if self.route == "/settings" {
            [
                "What does this setting do?",
                "How should I configure public tunnels?",
                "Is the AI assistant enabled?",
            ]
        } else {
            [
                "What is this page?",
                "What should I do next?",
                "How can I improve my server?",
            ]
        };
        let p = Palette::of(cx);
        let ready = self.setup.ready();
        let disabled = !self.can_interact();
        let empty = self.input.read(cx).text().chars().all(char::is_whitespace);
        let status = if self.setup.loading {
            "Loading assistant settings"
        } else if self.setup.load_error {
            "Assistant settings unavailable"
        } else if self.setup.saving() {
            "Saving assistant settings"
        } else if ready {
            self.setup.provider_name()
        } else if self.setup.enabled() {
            "Connect an API key to use the assistant."
        } else {
            "The assistant is off."
        };
        column()
            .id("assistant-panel")
            .track_focus(&self.focus)
            .size_full()
            .min_w_0()
            .min_h_0()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    if this.review_tray.is_some() {
                        this.dismiss_review(window, cx);
                    } else {
                        this.close(window, cx);
                    }
                    cx.stop_propagation();
                }
            }))
            .child(
                column()
                    .flex_none()
                    .px(px(Metrics::PAGE_INSET))
                    .pt(px(Metrics::GRID_GUTTER))
                    .child(
                        row()
                            .justify_between()
                            .gap(px(Metrics::TITLE_GAP))
                            .child(typography(TypeRole::PageTitle).child("Assistant"))
                            .child(
                                Button::new("close-assistant")
                                    .ghost()
                                    .icon(IconName::Close)
                                    .accessibility_label("Close Assistant")
                                    .tooltip("Close Assistant")
                                    .size(px(Metrics::NAV_HEIGHT))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close(window, cx)
                                    })),
                            ),
                    )
                    .when(!self.title.is_empty(), |body| {
                        body.child(muted(format!("Context: {}", self.title), cx))
                    })
                    .child(muted(status, cx)),
            )
            .child(
                scroll("assistant-conversation")
                    .track_scroll(&self.conversation)
                    .p(px(Metrics::PAGE_INSET))
                    .gap(px(Metrics::PAGE_INSET))
                    .when(self.setup.load_error, |body| {
                        body.child(self.provider_error(&cx.entity(), cx))
                    })
                    .when(ready, |body| {
                        body.child(
                            column()
                                .items_start()
                                .child(typography(TypeRole::Label).child("Try Asking"))
                                .children(prompts.into_iter().enumerate().map(|(i, prompt)| {
                                    text_action(("suggested-prompt", i), prompt)
                                        .max_w_full()
                                        .tooltip(prompt)
                                        .disabled(disabled)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.send(prompt, window, cx)
                                        }))
                                })),
                        )
                    })
                    .children(self.messages.iter().enumerate().map(|(i, message)| {
                        self.message_row(i, message, cx)
                    }))
                    .when(self.sending, |body| body.child(muted("Waiting for the assistant", cx))),
            )
            .when(
                !self.setup.loading && !self.setup.load_error && !self.setup.saving() && !ready,
                |body| {
                    body.child(
                        div()
                            .flex_none()
                            .p(px(Metrics::PAGE_INSET))
                            .child(
                                capsule("open-assistant-settings")
                                    .primary()
                                    .w_full()
                                    .label("Open Assistant Settings")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.dismiss_review(window, cx);
                                        cx.emit(AssistantEvent::Settings);
                                    })),
                            ),
                    )
                },
            )
            .when(ready, |body| {
                body.child(
                    column()
                        .flex_none()
                        .px(px(Metrics::PAGE_INSET))
                        .pb(px(Metrics::GRID_GUTTER))
                        .gap(px(Metrics::TITLE_GAP))
                        .when(self.send_error, |body| {
                            body.child(failure(
                                "The assistant couldn’t respond. Check your connection and provider settings, then try again.",
                                cx,
                            ))
                        })
                        .child(typography(TypeRole::Label).child("Message"))
                        .child(
                            TypeRole::Body.style(
                                Textarea::new(&self.input)
                                    .aria_label("Message")
                                    .bg(p.inset)
                                    .rounded(px(Metrics::FIELD_RADIUS))
                                    .border_color(p.border.opacity(0.))
                                    .disabled(disabled),
                            ),
                        )
                        .child(
                            row()
                                .justify_between()
                                .gap(px(Metrics::TITLE_GAP))
                                .child(muted("Shift + Enter for a new line", cx))
                                .child(
                                    capsule("send-assistant-message")
                                        .primary()
                                        .label("Send")
                                        .loading(self.sending)
                                        .disabled(!self.sending && (disabled || empty))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.send_input(window, cx)
                                        })),
                                ),
                        ),
                )
            })
    }
}

pub(super) fn literal_text(id: impl Into<ElementId>, content: &str, code: bool) -> TextView {
    let mut html = String::new();
    if code {
        html.push_str("<pre><code>");
    } else {
        html.push_str("<p>");
    }
    for ch in content.chars() {
        match ch {
            '<' => html.push_str("&lt;"),
            '>' => html.push_str("&gt;"),
            '&' => html.push_str("&amp;"),
            '\n' if !code => html.push_str("<br>"),
            _ => html.push(ch),
        }
    }
    if code {
        html.push_str("</code></pre>");
    } else {
        html.push_str("</p>");
    }
    TextView::html(id, html).selectable(true)
}
