use super::*;

impl Properties {
    pub(super) fn load_players(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let list = &mut self.lists[page.index()];
        if list.busy || list.dirty() {
            return;
        }
        list.busy = true;
        list.attempted = true;
        list.feedback = Feedback::None;
        let generation = self.generation;
        run(
            self.app.clone(),
            page.load(),
            json!([self.id]),
            window,
            cx,
            move |this, result, _, _| {
                if this.generation != generation {
                    return;
                }
                let list = &mut this.lists[page.index()];
                list.busy = false;
                match result.and_then(decode::<Vec<String>>) {
                    Ok(names) => {
                        list.names.clone_from(&names);
                        list.saved = Some(names);
                    }
                    Err(message) => list.feedback = Feedback::fail("load player list", message),
                }
            },
        );
        cx.notify();
    }

    pub(super) fn add_player(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let list = &mut self.lists[page.index()];
        if list.busy || list.saved.is_none() {
            return;
        }
        let value = list.input.read(cx).value();
        let name = value.trim();
        list.entry_error = if name.is_empty() {
            Some("Enter a player name.")
        } else if list
            .names
            .iter()
            .any(|player| player.eq_ignore_ascii_case(name))
        {
            Some("This player is already on the list.")
        } else {
            list.names.push(name.to_owned());
            list.input
                .update(cx, |input, cx| input.set_value("", window, cx));
            list.feedback = Feedback::None;
            None
        };
        cx.notify();
    }

    pub(super) fn save_players(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let list = &mut self.lists[page.index()];
        if list.busy || !list.dirty() {
            return;
        }
        list.busy = true;
        list.writing = true;
        list.feedback = Feedback::None;
        let generation = self.generation;
        // Saving replaces the whole list, so first pick up players who were added or
        // removed in the game since it was loaded.
        run(
            self.app.clone(),
            page.load(),
            json!([self.id]),
            window,
            cx,
            move |this, result, window, cx| {
                if this.generation != generation {
                    return;
                }
                let list = &mut this.lists[page.index()];
                match result.and_then(decode::<Vec<String>>) {
                    Ok(disk) => {
                        let saved = list.saved.as_deref().unwrap_or_default();
                        let names = merge_players(disk, saved, &list.names);
                        this.write_players(page, names, window, cx);
                    }
                    Err(message) => {
                        list.busy = false;
                        list.writing = false;
                        list.feedback = Feedback::fail("save player list", message);
                    }
                }
            },
        );
        cx.notify();
    }

    fn write_players(
        &mut self,
        page: Page,
        submitted: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let generation = self.generation;
        run(
            self.app.clone(),
            page.save(),
            json!([self.id, submitted]),
            window,
            cx,
            move |this, result, window, cx| {
                if this.generation != generation {
                    return;
                }
                let list = &mut this.lists[page.index()];
                list.busy = false;
                list.writing = false;
                match result {
                    Ok(_) => {
                        list.names.clone_from(&submitted);
                        list.saved = Some(submitted);
                        list.feedback = Feedback::Saved(match (page, this.online) {
                            (Page::Whitelist, _) => "Whitelist saved.",
                            (_, true) => "Banlist saved. Restart the server to apply changes.",
                            _ => "Banlist saved.",
                        });
                        if page == Page::Whitelist && this.online {
                            list.busy = true;
                            list.writing = true;
                            run(
                                this.app.clone(),
                                "sendCommand",
                                json!([this.id, "whitelist reload"]),
                                window,
                                cx,
                                move |this, result, _, _| {
                                    if this.generation != generation {
                                        return;
                                    }
                                    let list = &mut this.lists[page.index()];
                                    list.busy = false;
                                    list.writing = false;
                                    list.feedback = match result {
                                        Ok(_) => Feedback::Saved("Whitelist saved and reloaded."),
                                        Err(message) => Feedback::Error(format!(
                                            "Whitelist saved but not reloaded. Restart the server to apply it: {message}"
                                        )),
                                    };
                                },
                            );
                        }
                    }
                    Err(message) => list.feedback = Feedback::fail("save player list", message),
                }
            },
        );
        cx.notify();
    }
}

impl Properties {
    pub(super) fn player_panel(&self, page: Page, cx: &mut Context<Self>) -> Div {
        let p = Palette::of(cx);
        let list = &self.lists[page.index()];
        let failed = list.saved.is_none() && list.attempted && !list.busy;
        let mut body = column()
            .gap(px(Metrics::GRID_GUTTER))
            .pb(px(Metrics::PAGE_INSET));
        // Adding is the main job, so the field and button lead the page.
        body = body.child(
            row()
                .gap_2()
                .child(
                    div().flex_1().max_w(px(360.)).child(
                        naked_input(&list.input, cx)
                            .aria_label("Player name")
                            .cleanable(true)
                            .disabled(list.busy || list.saved.is_none()),
                    ),
                )
                .child(
                    capsule("add-player")
                        .primary()
                        .label("Add")
                        .disabled(list.busy || list.saved.is_none())
                        .on_click(cx.listener(move |this, _, w, cx| this.add_player(page, w, cx))),
                )
                .child(div().flex_1())
                .child(
                    Button::new("refresh-players")
                        .ghost()
                        .rounded_full()
                        .icon(IconName::RefreshCw)
                        .tooltip(if failed { "Retry" } else { "Reload from disk" })
                        .disabled(list.dirty() || list.busy)
                        .on_click(
                            cx.listener(move |this, _, w, cx| this.load_players(page, w, cx)),
                        ),
                ),
        );
        if let Some(message) = list.entry_error {
            body = body.child(error(message, cx));
        }
        body = body.children(list.feedback.view(cx));
        if list.dirty() {
            body = body.child(
                row()
                    .gap_3()
                    .p(px(12.))
                    .pl(px(18.))
                    .rounded(px(14.))
                    .bg(p.accent.opacity(0.12))
                    .child(
                        typography(TypeRole::Subhead)
                            .flex_1()
                            .child("You have unsaved changes."),
                    )
                    .child(
                        Button::new("discard-players")
                            .ghost()
                            .rounded_full()
                            .label("Discard")
                            .disabled(list.busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let list = &mut this.lists[page.index()];
                                if let Some(saved) = &list.saved {
                                    list.names.clone_from(saved);
                                }
                                list.feedback = Feedback::None;
                                cx.notify();
                            })),
                    )
                    .child(
                        capsule("save-players")
                            .primary()
                            .label(if list.busy { "Saving…" } else { "Save" })
                            .disabled(list.busy)
                            .on_click(
                                cx.listener(move |this, _, w, cx| this.save_players(page, w, cx)),
                            ),
                    ),
            );
        }
        if list.saved.is_none() {
            return body.when(list.busy, |el| el.child(muted("Loading…", cx)));
        }
        if list.names.is_empty() {
            return body.child(
                column()
                    .items_center()
                    .gap_1()
                    .py(px(48.))
                    .child(typography(TypeRole::Label).child(page.empty()))
                    .child(muted(
                        if page == Page::Whitelist {
                            "Only listed players can join while the whitelist is on."
                        } else {
                            "Banned players can't join the server."
                        },
                        cx,
                    )),
            );
        }
        let rows = list
            .names
            .iter()
            .enumerate()
            .map(|(index, name)| {
                row()
                    .gap_3()
                    .min_h(px(56.))
                    .px(px(14.))
                    .child(crate::desktop::design::player_head(name, 32.))
                    .child(
                        typography(TypeRole::RowTitle)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(name.clone()),
                    )
                    .child(
                        Button::new(("remove-player", index))
                            .ghost()
                            .rounded_full()
                            .icon(IconName::Close)
                            .tooltip("Remove")
                            .disabled(list.busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let list = &mut this.lists[page.index()];
                                if !list.busy && index < list.names.len() {
                                    list.names.remove(index);
                                    list.feedback = Feedback::None;
                                    cx.notify();
                                }
                            })),
                    )
                    .into_any_element()
            })
            .collect();
        body.child(group(format!("{} players", list.names.len()), rows, cx))
    }
}
