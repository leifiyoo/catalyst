mod players;
use players::player_row;

use gpui_kit::component::{
    Sizable as _,
    avatar::Avatar,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    input::Input,
    select::Select,
    tab::{Tab, TabBar},
};
use gpui_kit::*;
use serde_json::Value;

use super::{
    Analytics, Pane,
    charts::{self, TrendKind},
    data::{
        PLAYER_EVENTS, Player, SERVER_EVENTS, Series, Snapshot, TRACKING_FIELDS, count, decimal,
        duration_counter, memory_percent, memory_summary, normalize_brand, parse_time, timestamp,
    },
};
use crate::desktop::design::{
    Metrics, Palette, TypeRole, capsule, column, field, row, section, text, typography,
};

impl Analytics {
    pub(super) fn pane(
        &self,
        snapshot: &Snapshot,
        live: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        match self.pane {
            Pane::Overview => self.overview(snapshot, live, cx),
            Pane::Players => self.players(snapshot, live, cx),
            Pane::Sessions => self.sessions(snapshot, cx),
            Pane::Events => event_panel(
                "Lifetime Server Events",
                &snapshot.overview,
                &SERVER_EVENTS,
                cx,
            ),
            Pane::Performance => self.performance(snapshot, window, cx),
        }
    }

    fn overview(&self, snapshot: &Snapshot, live: bool, cx: &mut Context<Self>) -> Div {
        let overview = &snapshot.overview;
        let p = Palette::of(cx);
        let entity = cx.weak_entity();
        let activity = section("Most active", cx);
        let activity = if snapshot.by_playtime.is_empty() {
            card(p)
                .child(activity)
                .child(muted("Nobody has played yet.", p))
        } else {
            card(p)
                .child(activity)
                .children(snapshot.by_playtime.iter().take(10).map(|&index| {
                    let player = &snapshot.players[index];
                    let version = text(&player.data, "clientVersion").trim();
                    let note = match (version.is_empty(), live && player.online()) {
                        (true, false) => None,
                        (true, true) => Some("Online".into()),
                        (false, true) => Some(format!("{version} · Online")),
                        (false, false) => Some(version.to_owned()),
                    };
                    player_row(
                        player,
                        duration_counter(&player.data, "totalPlayTimeSeconds"),
                        note,
                        &entity,
                        p,
                    )
                }))
        };
        let online = count(overview, "currentOnline");
        let peak = overview["peakOnline"]
            .as_u64()
            .map(|peak| format!("{peak} peak online"));
        column()
            .gap(px(Metrics::PAGE_INSET))
            .child(
                card(p)
                    .gap_3()
                    .child(
                        row()
                            .gap_3()
                            .flex_wrap()
                            .justify_between()
                            .items_end()
                            .child(
                                column()
                                    .gap_1()
                                    .child(muted(
                                        if live {
                                            "Players online"
                                        } else {
                                            "Players, last sample"
                                        },
                                        p,
                                    ))
                                    .child(typography(TypeRole::PageTitle).child(online)),
                            )
                            .children(peak.map(|peak| muted(peak, p))),
                    )
                    .child(charts::trend(
                        TrendKind::Players,
                        &snapshot.player_history,
                        None,
                        cx,
                    )),
            )
            .child(metric_band(
                [
                    tick_rate(overview).history(&snapshot.tps),
                    tick_time(overview).history(&snapshot.mspt),
                    ram(overview).history(&snapshot.memory_percent),
                ],
                cx,
            ))
            .child(metric_band(
                [
                    Metric::new("Players", count(overview, "uniquePlayers")).note(format!(
                        "{} new · {} returning",
                        count(overview, "newPlayers"),
                        count(overview, "returningPlayers")
                    )),
                    Metric::new(
                        "Avg. playtime",
                        duration_counter(overview, "averagePlayTimeSeconds"),
                    ),
                    Metric::new("Joins", count(overview, "totalJoins")),
                    Metric::new("Uptime", snapshot.uptime(live)),
                ],
                cx,
            ))
            .child(
                row()
                    .items_start()
                    .flex_wrap()
                    .gap_5()
                    .child(activity.flex_1().min_w(px(245.)))
                    .child(
                        self.distribution(Distribution::Clients, &snapshot.clients, cx)
                            .flex_1()
                            .min_w(px(245.)),
                    ),
            )
    }

    fn sessions(&self, snapshot: &Snapshot, cx: &mut Context<Self>) -> Div {
        let overview = &snapshot.overview;
        let p = Palette::of(cx);
        let entity = cx.weak_entity();
        let mut joins = snapshot
            .by_last_join
            .iter()
            .map(|&index| &snapshot.players[index])
            .map_while(|player| Some((player, player.last_join?)))
            .take(15)
            .peekable();
        let recent = column().gap_2().child(section("Recent Joins", cx));
        let recent =
            if joins.peek().is_none() {
                recent.child(muted("No player joins recorded yet.", p))
            } else {
                recent.children(joins.map(|(player, last)| {
                    player_row(player, timestamp(Some(last)), None, &entity, p)
                }))
            };
        column()
            .gap(px(Metrics::PAGE_INSET))
            .child(charts::hourly(snapshot.hourly.as_ref(), cx))
            .child(metric_band(
                [
                    Metric::new("Joins", count(overview, "totalJoins")),
                    Metric::new("New Players", count(overview, "newPlayers")),
                    Metric::new("Returning Players", count(overview, "returningPlayers")),
                    Metric::new(
                        "Avg. playtime",
                        duration_counter(overview, "averagePlayTimeSeconds"),
                    ),
                ],
                cx,
            ))
            .child(recent)
    }

    fn performance(&self, snapshot: &Snapshot, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let overview = &snapshot.overview;
        let memory_tabs = TabBar::new("analytics-memory-unit")
            .underline()
            .small()
            .selected_index(usize::from(self.memory_mb))
            .child(Tab::new().label("Percent"))
            .child(Tab::new().label("Megabytes"))
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                let memory_mb = *index == 1;
                if this.memory_mb != memory_mb {
                    this.memory_mb = memory_mb;
                    this.memory_motion.to(0.);
                    cx.notify();
                }
            }));
        let memory = if self.memory_mb {
            charts::trend(
                TrendKind::MemoryMb,
                &snapshot.memory,
                Some(&snapshot.memory_limit),
                cx,
            )
        } else {
            charts::trend(TrendKind::MemoryPercent, &snapshot.memory_percent, None, cx)
        };
        column()
            .gap(px(Metrics::PAGE_INSET))
            .child(metric_band(
                [tick_rate(overview), tick_time(overview), ram(overview)],
                cx,
            ))
            .child(
                row()
                    .items_start()
                    .flex_wrap()
                    .gap_4()
                    .child(
                        charts::trend(TrendKind::TickRate, &snapshot.tps, None, cx)
                            .flex_1()
                            .min_w(px(310.)),
                    )
                    .child(
                        charts::trend(TrendKind::TickTime, &snapshot.mspt, None, cx)
                            .flex_1()
                            .min_w(px(310.)),
                    ),
            )
            .child(
                column()
                    .gap_3()
                    .child(
                        row()
                            .gap_3()
                            .flex_wrap()
                            .child(section("Memory Units", cx))
                            .child(memory_tabs),
                    )
                    .child(self.memory_motion.style(memory, window, cx)),
            )
    }

    pub(super) fn tracking_panel(&self, snapshot: &Snapshot, cx: &mut Context<Self>) -> Div {
        let p = Palette::of(cx);
        let panel = card(p).child(section("What is tracked", cx));
        if !snapshot.tracking.is_object() {
            return panel.child(muted("Not reported by this server yet.", p));
        }
        panel
            .child(muted("Change this in CatalystAnalytics/config.yml.", p))
            .child(column().children(TRACKING_FIELDS.map(|(key, label)| {
                let state = match snapshot.tracking[key].as_bool() {
                    Some(true) => "On",
                    Some(false) => "Off",
                    None => "—",
                };
                fact(label, state, p)
            })))
    }

    fn distribution(
        &self,
        group: Distribution,
        values: &[(String, u64)],
        cx: &mut Context<Self>,
    ) -> Div {
        let p = Palette::of(cx);
        let mut block = card(p).child(section(group.title(), cx));
        if values.is_empty() {
            return block.child(muted("No data recorded yet.", p));
        }
        let total: f64 = values.iter().map(|(_, count)| *count as f64).sum();
        let expanded = self.distribution_open[group as usize];
        let limit = if expanded { values.len() } else { 6 };
        block = block.children(values.iter().take(limit).map(|(name, count)| {
            let ratio = if total > 0. {
                *count as f64 / total
            } else {
                0.
            };
            column()
                .min_h(px(Metrics::ROW_PITCH))
                .justify_center()
                .gap_2()
                .child(
                    row()
                        .gap_2()
                        .justify_between()
                        .flex_wrap()
                        .child(typography(TypeRole::RowTitle).min_w_0().child(name.clone()))
                        .child(muted(format!("{count} · {:.0}%", ratio * 100.), p)),
                )
                .child(
                    div()
                        .h(px(4.))
                        .rounded_sm()
                        .bg(p.background)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .rounded_full()
                                .w(relative(ratio as f32))
                                .bg(p.accent),
                        ),
                )
        }));
        if values.len() > 6 {
            let label = if expanded {
                "Show less".into()
            } else {
                format!("Show {} more", values.len() - 6)
            };
            block = block.child(
                row().child(
                    capsule(group.title())
                        .ghost()
                        .aria_expanded(expanded)
                        .label(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.distribution_open[group as usize] =
                                !this.distribution_open[group as usize];
                            cx.notify();
                        })),
                ),
            );
        }
        block
    }
}

#[derive(Clone, Copy)]
enum Distribution {
    Clients,
    Versions,
    Systems,
}

impl Distribution {
    fn title(self) -> &'static str {
        match self {
            Self::Clients => "Clients",
            Self::Versions => "Versions",
            Self::Systems => "Systems",
        }
    }
}

struct Metric<'a> {
    title: &'static str,
    value: String,
    note: String,
    history: Option<&'a Series>,
}

impl<'a> Metric<'a> {
    fn new(title: &'static str, value: String) -> Self {
        Self {
            title,
            value,
            note: String::new(),
            history: None,
        }
    }

    fn note(mut self, note: impl Into<String>) -> Self {
        self.note = note.into();
        self
    }

    fn history(mut self, history: &'a Series) -> Self {
        self.history = Some(history);
        self
    }
}

fn tick_rate<'a>(value: &Value) -> Metric<'a> {
    Metric::new("TPS", decimal(value, "currentTps", "")).note("Best at 20")
}

fn tick_time<'a>(value: &Value) -> Metric<'a> {
    Metric::new("Tick time", decimal(value, "currentMspt", "ms")).note("Keep under 50 ms")
}

fn ram<'a>(value: &Value) -> Metric<'a> {
    Metric::new("Memory", memory_percent(value)).note(memory_summary(value))
}

fn metric_band<const N: usize>(metrics: [Metric<'_>; N], cx: &App) -> Div {
    let p = Palette::of(cx);
    row()
        .items_stretch()
        .gap_3()
        .flex_wrap()
        .children(metrics.map(|metric| {
            column()
                .min_w(px(150.))
                .flex_1()
                .gap_1()
                .p(px(16.))
                .rounded(px(16.))
                .bg(p.panel)
                .child(muted(metric.title, p))
                .child(typography(TypeRole::Stat).child(metric.value))
                .children((!metric.note.is_empty()).then(|| muted(metric.note, p)))
                .children(
                    metric
                        .history
                        .filter(|samples| samples.len() >= 2)
                        .map(|samples| charts::sparkline(samples, p.muted)),
                )
        }))
}

fn event_panel(title: &'static str, values: &Value, fields: &[(&str, &str); 6], cx: &App) -> Div {
    let p = Palette::of(cx);
    card(p)
        .child(section(title, cx))
        .child(column().children(fields.map(|(label, key)| fact(label, count(values, key), p))))
}

fn fact(label: impl Into<SharedString>, value: impl Into<SharedString>, p: Palette) -> Div {
    row()
        .justify_between()
        .gap_3()
        .flex_wrap()
        .min_h(px(Metrics::SETTINGS_ROW_PITCH))
        .child(
            typography(TypeRole::RowTitle)
                .text_color(p.muted)
                .child(label.into()),
        )
        .child(typography(TypeRole::RowTitle).min_w_0().child(value.into()))
}

/// The surface every analytics block sits on, so sections read as separate cards.
pub(super) fn card(p: Palette) -> Div {
    column().gap_2().p(px(18.)).rounded(px(16.)).bg(p.panel)
}

fn muted(label: impl Into<SharedString>, p: Palette) -> Div {
    typography(TypeRole::Subhead)
        .text_color(p.muted)
        .child(label.into())
}
