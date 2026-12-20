mod charts;
mod data;
mod views;

use std::{
    cmp::Reverse,
    sync::Arc,
    time::{Duration, Instant},
};

use catalyst::App as CatalystApp;
use chrono::Utc;
use gpui_kit::component::{
    IndexPath,
    button::ButtonVariants as _,
    input::{InputEvent, InputState},
    select::{SelectEvent, SelectItem, SelectState},
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::{Value, json};

use self::data::{Snapshot, parse_time};
use super::{
    design::{Metrics, Palette, TypeRole, capsule, column, faded, row, scroll, text, typography},
    motion::Transition,
    run,
    segmented::segmented,
};

const INTERVAL: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Pane {
    #[default]
    Overview,
    Players,
    Sessions,
    Events,
    Performance,
}

impl Pane {
    const ALL: [Self; 5] = [
        Self::Overview,
        Self::Players,
        Self::Sessions,
        Self::Events,
        Self::Performance,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Players => "Players",
            Self::Sessions => "Sessions",
            Self::Events => "Events",
            Self::Performance => "Performance",
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum PlayerSort {
    #[default]
    Playtime,
    Recent,
    Joins,
    Name,
}

impl SelectItem for PlayerSort {
    type Value = Self;

    fn title(&self) -> SharedString {
        match self {
            Self::Playtime => "Playtime",
            Self::Recent => "Last Join",
            Self::Joins => "Joins",
            Self::Name => "Name",
        }
        .into()
    }

    fn value(&self) -> &Self::Value {
        self
    }
}

#[derive(Default)]
enum ReadStatus {
    #[default]
    Unchecked,
    Available,
    Missing,
    Failed(String),
}

pub struct Analytics {
    app: Arc<CatalystApp>,
    id: String,
    online: bool,
    enabled: bool,
    supported: bool,
    snapshot: Option<Snapshot>,
    read_status: ReadStatus,
    busy: bool,
    last_request: Option<Instant>,
    wake: Option<Task<()>>,
    pane: Pane,
    pane_motion: Transition,
    memory_motion: Transition,
    tracking: bool,
    memory_mb: bool,
    query: Entity<InputState>,
    sort_control: Entity<SelectState<Vec<PlayerSort>>>,
    sort: PlayerSort,
    online_only: bool,
    filtered: Vec<usize>,
    selected_player: Option<SharedString>,
    distribution_open: [bool; 3],
    pane_scrolls: [ScrollHandle; 5],
    player_scroll: ScrollHandle,
    list_scroll: UniformListScrollHandle,
    _subscriptions: [Subscription; 2],
}

impl Analytics {
    pub fn new(
        app: Arc<CatalystApp>,
        server: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search…"));
        let sort_control = cx.new(|cx| {
            SelectState::new(
                vec![
                    PlayerSort::Playtime,
                    PlayerSort::Recent,
                    PlayerSort::Joins,
                    PlayerSort::Name,
                ],
                Some(IndexPath::default()),
                window,
                cx,
            )
        });
        let subscriptions = [
            cx.subscribe(&query, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.filter_players(cx);
                    cx.notify();
                }
            }),
            cx.subscribe(&sort_control, |this, _, event, cx| {
                if let SelectEvent::Confirm(Some(sort)) = event {
                    this.sort = *sort;
                    this.filter_players(cx);
                    cx.notify();
                }
            }),
        ];
        Self {
            app,
            id: text(server, "id").to_owned(),
            online: text(server, "status").eq_ignore_ascii_case("online"),
            enabled: server["analyticsEnabled"].as_bool() != Some(false),
            supported: supports_analytics(server),
            snapshot: None,
            read_status: ReadStatus::Unchecked,
            busy: false,
            last_request: None,
            wake: None,
            pane: Pane::default(),
            pane_motion: Transition::default(),
            memory_motion: Transition::default(),
            tracking: false,
            memory_mb: false,
            query,
            sort_control,
            sort: PlayerSort::default(),
            online_only: false,
            filtered: Vec::new(),
            selected_player: None,
            distribution_open: [false; 3],
            pane_scrolls: std::array::from_fn(|_| ScrollHandle::new()),
            player_scroll: ScrollHandle::new(),
            list_scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    pub fn set_server(&mut self, server: &Value, cx: &mut Context<Self>) {
        let online = text(server, "status").eq_ignore_ascii_case("online");
        let enabled = server["analyticsEnabled"].as_bool() != Some(false);
        let supported = supports_analytics(server);
        if (online, enabled, supported) == (self.online, self.enabled, self.supported) {
            return;
        }
        if online && enabled && supported && !(self.online && self.enabled && self.supported) {
            self.last_request = None;
        }
        if !(online && enabled && supported) {
            self.wake = None;
        }
        self.online = online;
        self.enabled = enabled;
        self.supported = supported;
        cx.notify();
    }

    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(last) = self.last_request else {
            self.refresh(window, cx);
            return;
        };
        if !(self.online && self.enabled && self.supported) {
            return;
        }
        let remaining = INTERVAL.saturating_sub(last.elapsed());
        if remaining.is_zero() {
            self.refresh(window, cx);
        } else if self.wake.is_none() {
            // Wake the view, not the backend. Only a mounted render starts another read.
            let timer = cx.background_executor().timer(remaining);
            self.wake = Some(cx.spawn(async move |entity, cx| {
                timer.await;
                let _ = entity.update(cx, |this, cx| {
                    this.wake = None;
                    cx.notify();
                });
            }));
        }
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.wake = None;
        self.busy = true;
        self.last_request = Some(Instant::now());
        run(
            self.app.clone(),
            "getAnalyticsData",
            json!([self.id]),
            window,
            cx,
            |this, result, _, cx| {
                this.busy = false;
                this.read_status = match result {
                    Ok(mut response) if response["data"]["overview"].is_object() => {
                        let data = response["data"].take();
                        let last = parse_time(text(&data, "lastUpdated"));
                        if last.is_none()
                            || this
                                .snapshot
                                .as_ref()
                                .is_none_or(|snapshot| snapshot.last_sample != last)
                        {
                            this.snapshot = Some(Snapshot::new(data, last));
                            this.filter_players(cx);
                        }
                        ReadStatus::Available
                    }
                    Ok(_) => {
                        ReadStatus::Failed("The analytics file is missing its overview.".into())
                    }
                    Err(error) if error == "no-data" => ReadStatus::Missing,
                    Err(error) => ReadStatus::Failed(error),
                };
            },
        );
    }

    fn filter_players(&mut self, cx: &App) {
        self.filtered.clear();
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let query = self.query.read(cx).value().trim().to_ascii_lowercase();
        let source = if self.sort == PlayerSort::Recent {
            &snapshot.by_last_join
        } else {
            &snapshot.by_playtime
        };
        self.filtered
            .extend(source.iter().copied().filter(|&index| {
                let player = &snapshot.players[index];
                (!self.online_only || player.online())
                    && (query.is_empty() || player.search_name.contains(&query))
            }));
        match self.sort {
            PlayerSort::Joins => self
                .filtered
                .sort_by_key(|&index| Reverse(snapshot.players[index].data["joinCount"].as_u64())),
            PlayerSort::Name => self.filtered.sort_by(|&a, &b| {
                snapshot.players[a]
                    .search_name
                    .cmp(&snapshot.players[b].search_name)
            }),
            PlayerSort::Recent | PlayerSort::Playtime => {}
        }
    }

    fn current_scroll(&self) -> &ScrollHandle {
        if self.pane == Pane::Players && self.selected_player.is_some() {
            &self.player_scroll
        } else {
            &self.pane_scrolls[self.pane as usize]
        }
    }
}

impl Render for Analytics {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.poll(window, cx);
        let p = Palette::of(cx);
        let last = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.last_sample);
        let live = self.online
            && self.enabled
            && self.supported
            && matches!(self.read_status, ReadStatus::Available)
            && last.is_some_and(|last| {
                Utc::now()
                    .signed_duration_since(last)
                    .num_seconds()
                    .unsigned_abs()
                    < 120
            });
        // A short status pill: live data, or why the numbers below are not current.
        let status = match (&self.snapshot, &self.read_status) {
            (_, _) if live => "Live",
            (None, _) => "No data yet",
            (Some(_), _) if !self.online => "Server offline",
            (Some(_), _) if !self.enabled => "Analytics off",
            (Some(_), _) if !self.supported => "Not supported",
            (Some(_), ReadStatus::Failed(_)) => "Refresh failed",
            (Some(_), _) => "Waiting for data",
        };
        let updated = last.map(|last| {
            let last = last.with_timezone(&chrono::Local);
            if last.date_naive() == chrono::Local::now().date_naive() {
                format!("Updated {}", last.format("%H:%M"))
            } else {
                format!("Updated {}", last.format("%b %e, %H:%M"))
            }
        });
        let headline = row()
            .gap_3()
            .justify_between()
            .flex_shrink_0()
            .child(
                row()
                    .gap_3()
                    .when(self.snapshot.is_some(), |el| {
                        el.child(
                            row()
                                .gap_2()
                                .px_3()
                                .h(px(30.))
                                .rounded_full()
                                .bg(p.panel)
                                .child(div().size(px(7.)).rounded_full().bg(if live {
                                    p.positive
                                } else {
                                    p.tertiary
                                }))
                                .child(typography(TypeRole::Footnote).child(status)),
                        )
                    })
                    .children(updated.map(|updated| {
                        typography(TypeRole::Footnote)
                            .text_color(p.muted)
                            .child(updated)
                    })),
            )
            .child(
                row()
                    .gap_2()
                    .children(self.snapshot.as_ref().map(|_| {
                        capsule("analytics-tracking")
                            .ghost()
                            .aria_expanded(self.tracking)
                            .bg(if self.tracking {
                                p.panel
                            } else {
                                p.background.opacity(0.)
                            })
                            .label("What's tracked")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.tracking = !this.tracking;
                                if this.tracking {
                                    this.current_scroll().set_offset(point(px(0.), px(0.)));
                                }
                                cx.notify();
                            }))
                    }))
                    .child(
                        capsule("analytics-refresh")
                            .ghost()
                            .label("Refresh")
                            .loading(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.refresh(window, cx);
                                cx.notify();
                            })),
                    ),
            );
        let mut page = column()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .gap_3()
            .text_color(p.text)
            .child(headline);
        if let ReadStatus::Failed(message) = &self.read_status {
            page = page.child(
                typography(TypeRole::Subhead)
                    .text_color(p.danger)
                    .child(format!("Couldn't read analytics: {message}")),
            );
        }
        let Some(snapshot) = &self.snapshot else {
            if self.busy {
                return page.child(
                    typography(TypeRole::Subhead)
                        .text_color(p.muted)
                        .child("Loading…"),
                );
            }
            if matches!(self.read_status, ReadStatus::Missing) {
                let (title, detail) = if !self.supported {
                    (
                        "Not supported",
                        "Analytics works with Paper and Purpur servers.",
                    )
                } else if !self.enabled {
                    ("Analytics is off", "Turn it on in the server's settings.")
                } else {
                    ("No data yet", "Start the server to collect activity.")
                };
                return page.child(
                    column()
                        .gap_2()
                        .pt(px(Metrics::PAGE_INSET))
                        .child(typography(TypeRole::Headline).child(title))
                        .child(
                            typography(TypeRole::Subhead)
                                .text_color(p.muted)
                                .child(detail),
                        ),
                );
            }
            return page;
        };
        let target = cx.weak_entity();
        let tabs = segmented(
            "analytics-tabs",
            &Pane::ALL.map(Pane::title),
            self.pane as usize,
            108.,
            move |index, _, cx| {
                let _ = target.update(cx, |this, cx| {
                    let current = this.pane as usize;
                    if index != current {
                        this.pane_motion.to(if index > current {
                            Metrics::TAB_TRAVEL
                        } else {
                            -Metrics::TAB_TRAVEL
                        });
                        this.pane = Pane::ALL[index];
                        if this.pane != Pane::Players {
                            this.selected_player = None;
                        }
                        cx.notify();
                    }
                });
            },
            window,
            cx,
        );
        let pane = self.pane(snapshot, live, window, cx);
        let pane = self.pane_motion.style(pane, window, cx);
        page.child(tabs).child(faded(
            scroll("analytics-content")
                .track_scroll(self.current_scroll())
                .gap(px(Metrics::GRID_GUTTER))
                .pr_2()
                .pt_2()
                .pb(px(Metrics::PAGE_INSET))
                .children(self.tracking.then(|| self.tracking_panel(snapshot, cx)))
                .child(pane),
            cx,
        ))
    }
}

fn supports_analytics(server: &Value) -> bool {
    let framework = text(server, "framework");
    framework.eq_ignore_ascii_case("paper") || framework.eq_ignore_ascii_case("purpur")
}
