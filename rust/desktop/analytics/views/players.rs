use super::*;

impl Analytics {
    pub(super) fn players(&self, snapshot: &Snapshot, live: bool, cx: &mut Context<Self>) -> Div {
        let p = Palette::of(cx);
        if let Some(selected) = &self.selected_player {
            let pane = column().gap_4().child(
                row().child(
                    capsule("analytics-back-to-players")
                        .ghost()
                        .label("Back to Players")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.selected_player = None;
                            this.pane_motion.to(-Metrics::TAB_TRAVEL);
                            cx.notify();
                        })),
                ),
            );
            return match snapshot
                .players
                .iter()
                .find(|player| &player.id == selected)
            {
                Some(player) => pane.child(player_profile(player, live, cx)),
                None => pane.child(muted(
                    "This player no longer appears in the analytics file.",
                    p,
                )),
            };
        }

        let mut list = column()
            .gap_3()
            .child(section("Player Profiles", cx))
            .child(
                row()
                    .items_end()
                    .gap_x_4()
                    .gap_y_2()
                    .flex_wrap()
                    .child(field(
                        "Find a Player",
                        Input::new(&self.query)
                            .small()
                            .cleanable(true)
                            .aria_label("Find a player")
                            .w(px(186.)),
                        cx,
                    ))
                    .child(field(
                        "Sort By",
                        Select::new(&self.sort_control)
                            .small()
                            .accessibility_label("Sort by")
                            .w(px(132.)),
                        cx,
                    ))
                    .child(
                        div().h(px(28.)).flex().items_center().child(
                            Checkbox::new("analytics-online-only")
                                .label(if live {
                                    "Online Only"
                                } else {
                                    "Online in Last Sample"
                                })
                                .checked(self.online_only)
                                .on_change(cx.listener(|this, checked, _, cx| {
                                    this.online_only = *checked;
                                    this.filter_players(cx);
                                    cx.notify();
                                })),
                        ),
                    ),
            );
        let total = snapshot.players.len();
        if total == 0 {
            list = list.child(muted("Player profiles will appear after players join.", p));
        } else if self.filtered.is_empty() {
            let query = self.query.read(cx).value();
            let query = query.trim();
            let description = if query.is_empty() {
                "No players were online in this sample.".to_owned()
            } else {
                format!("No players match “{query}” with these filters.")
            };
            list = list.child(
                row()
                    .gap_3()
                    .flex_wrap()
                    .child(muted(description, p))
                    .child(
                        capsule("analytics-clear-filters")
                            .label("Clear Filters")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.query
                                    .update(cx, |input, cx| input.set_value("", window, cx));
                                this.online_only = false;
                                this.filter_players(cx);
                                cx.notify();
                            })),
                    ),
            );
        } else {
            let entity = cx.weak_entity();
            let visible = self.filtered.len();
            let list_rows = uniform_list("analytics-player-rows", visible, move |range, _, cx| {
                let Some(view) = entity.upgrade() else {
                    return Vec::new();
                };
                let view = view.read(cx);
                let Some(snapshot) = &view.snapshot else {
                    return Vec::new();
                };
                view.filtered[range]
                    .iter()
                    .map(|&index| {
                        let player = &snapshot.players[index];
                        let note = match (live, player.online()) {
                            (true, true) => "Online",
                            (true, false) => "Offline",
                            (false, true) => "Online in last sample",
                            (false, false) => "Offline in last sample",
                        };
                        player_row(
                            player,
                            duration_counter(&player.data, "totalPlayTimeSeconds"),
                            Some(note.into()),
                            &entity,
                            p,
                        )
                    })
                    .collect()
            })
            .track_scroll(&self.list_scroll)
            .h(px(Metrics::ROW_PITCH * visible.min(8) as f32))
            .w_full();
            list = list
                .child(
                    row()
                        .justify_between()
                        .gap_3()
                        .child(muted(format!("{visible} of {total} tracked players"), p))
                        .child(muted("Playtime", p)),
                )
                .child(list_rows);
        }
        column().gap_5().child(list).child(
            row()
                .items_start()
                .flex_wrap()
                .gap_5()
                .child(
                    self.distribution(Distribution::Clients, &snapshot.clients, cx)
                        .flex_1()
                        .min_w(px(220.)),
                )
                .child(
                    self.distribution(Distribution::Versions, &snapshot.versions, cx)
                        .flex_1()
                        .min_w(px(220.)),
                )
                .child(
                    self.distribution(Distribution::Systems, &snapshot.systems, cx)
                        .flex_1()
                        .min_w(px(220.)),
                ),
        )
    }
}

pub(super) fn avatar(player: &Player, size: Pixels) -> Avatar {
    let name = &player.name;
    let avatar = Avatar::new().name(name.clone()).with_size(size);
    if name.len() <= 16
        && !name.is_empty()
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    {
        avatar.src(format!("https://minotar.net/helm/{name}/32"))
    } else {
        avatar
    }
}

pub(super) fn player_row(
    player: &Player,
    detail: String,
    note: Option<String>,
    entity: &WeakEntity<Analytics>,
    p: Palette,
) -> Div {
    let id = player.id.clone();
    let entity = entity.clone();
    let accessible_detail = match note.as_ref() {
        Some(note) => format!("Open {} profile. {note}. {detail}.", player.name),
        None => format!("Open {} profile. {detail}.", player.name),
    };
    div().w_full().h(px(Metrics::ROW_PITCH)).child(
        Button::new(id.clone())
            .ghost()
            .w_full()
            .h_full()
            .justify_start()
            .compact()
            .accessibility_label(accessible_detail)
            .child(
                row()
                    .w_full()
                    .min_w_0()
                    .gap_3()
                    .child(avatar(player, px(Metrics::ICON_SIZE)))
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(
                                typography(TypeRole::RowTitle)
                                    .text_color(p.text)
                                    .truncate()
                                    .child(player.name.clone()),
                            )
                            .children(note.map(|note| muted(note, p).truncate())),
                    )
                    .child(
                        typography(TypeRole::RowTitle)
                            .text_color(p.text)
                            .flex_shrink_0()
                            .child(detail),
                    ),
            )
            .on_click(move |_, _, cx| {
                let _ = entity.update(cx, |this, cx| {
                    this.selected_player = Some(id.clone());
                    this.pane = Pane::Players;
                    this.pane_motion.to(Metrics::TAB_TRAVEL);
                    this.player_scroll.set_offset(point(px(0.), px(0.)));
                    cx.notify();
                });
            }),
    )
}

pub(super) fn player_profile(player: &Player, live: bool, cx: &App) -> Div {
    let p = Palette::of(cx);
    let data = &player.data;
    let status = match (live, player.online()) {
        (true, true) => "Online",
        (true, false) => "Offline",
        (false, true) => "Online in last sample",
        (false, false) => "Offline in last sample",
    };
    let facts = column()
        .child(fact(
            "First Joined",
            timestamp(parse_time(text(data, "firstJoin"))),
            p,
        ))
        .child(fact("Last Joined", timestamp(player.last_join), p))
        .children(
            [
                ("Client Brand", normalize_brand(text(data, "clientBrand"))),
                ("Minecraft Version", text(data, "clientVersion").trim()),
                ("Operating System", text(data, "os").trim()),
            ]
            .into_iter()
            .filter(|(_, value)| !value.is_empty())
            .map(|(label, value)| fact(label, value.to_owned(), p)),
        );
    column()
        .gap_4()
        .child(
            row().gap_3().child(avatar(player, px(56.))).child(
                column()
                    .gap_1()
                    .child(typography(TypeRole::PageTitle).child(player.name.clone()))
                    .child(muted(status, p)),
            ),
        )
        .child(metric_band(
            [
                Metric::new("Playtime", duration_counter(data, "totalPlayTimeSeconds")),
                Metric::new("Joins", count(data, "joinCount")),
            ],
            cx,
        ))
        .child(
            column()
                .gap_2()
                .child(section("Session Details", cx))
                .child(facts),
        )
        .child(event_panel("Player Events", data, &PLAYER_EVENTS, cx))
}
