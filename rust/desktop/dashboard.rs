use gpui_kit::{
    component::button::{Button, ButtonCustomVariant, ButtonVariants},
    prelude::FluentBuilder,
    *,
};
use serde_json::Value;

use super::{
    Desktop, Page,
    design::{self, Palette, TypeRole, capsule, column, row, text, typography},
    motion,
};

/// Home: how many servers run, a summary across them, every server as a card, and the
/// ways to add another.
pub(super) fn view(
    this: &Desktop,
    window: &mut Window,
    cx: &mut Context<Desktop>,
) -> impl IntoElement {
    let p = Palette::of(cx);
    let registry = this.registry.read(cx);
    let count = registry.records.len();
    let loading = registry.loading;
    let error = registry.error.clone();
    let online = registry
        .records
        .iter()
        .filter(|record| text(record, "status") == "Online")
        .count();
    let cards = registry
        .records
        .iter()
        .enumerate()
        .map(|(index, record)| {
            motion::rise(
                SharedString::from(format!("home-card-{}", text(record, "id"))),
                index,
                server_card(record, cx),
            )
        })
        .collect::<Vec<_>>();
    let hero = column()
        .items_center()
        .pt(px(18.))
        .pb(px(28.))
        .gap(px(6.))
        .child(motion::count(online))
        .child(
            typography(TypeRole::Label)
                .text_color(p.muted)
                .child(if online == 1 {
                    "Server online"
                } else {
                    "Servers online"
                }),
        );
    let servers = if !loading && error.is_none() && count == 0 {
        column()
            .items_center()
            .gap(px(14.))
            .py(px(40.))
            .rounded(px(20.))
            .bg(p.panel)
            .child(
                div()
                    .size(px(52.))
                    .rounded(px(16.))
                    .bg(p.control)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        gpui_kit::component::Icon::new(gpui_kit::assets::IconName::Server)
                            .text_color(p.muted)
                            .size(px(22.)),
                    ),
            )
            .child(
                column()
                    .items_center()
                    .gap_1()
                    .child(typography(TypeRole::Label).child("No servers yet"))
                    .child(
                        typography(TypeRole::Subhead)
                            .text_color(p.muted)
                            .child("Create your first server to get started."),
                    ),
            )
            .child(
                capsule("home-create")
                    .primary()
                    .label("Create server")
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.navigate(Page::Servers, w, cx);
                        this.fleet.update(cx, |v, cx| v.begin_create(w, cx));
                    })),
            )
    } else {
        column()
            .gap_3()
            .child(section_title("Servers", p))
            .when(loading && count == 0, |el| {
                el.child(div().h(px(96.)).rounded(px(18.)).bg(p.panel))
            })
            .child(div().grid().grid_cols(2).gap_3().children(cards))
    };
    let summary = (count > 0).then(|| summary(&registry.records, cx));
    let actions = (count > 0).then(|| quick_actions(cx));
    design::faded(
        design::scroll("family-home").child(
            column()
                .w_full()
                .gap(px(28.))
                .pb(px(40.))
                .child(hero)
                .when_some(error, |ui, e| {
                    ui.child(design::error(e, cx)).child(
                        Button::new("home-retry")
                            .ghost()
                            .label("Retry")
                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                    )
                })
                .children(summary)
                .child(servers)
                .children(actions),
        ),
        &design::scroll_handle("home", window, cx),
        cx,
    )
}

/// Three figures across all servers, so the page answers "what's going on" at a glance.
fn summary(records: &[Value], cx: &Context<Desktop>) -> Div {
    let p = Palette::of(cx);
    let online: Vec<&Value> = records
        .iter()
        .filter(|record| text(record, "status") == "Online")
        .collect();
    let players: u64 = online
        .iter()
        .filter_map(|record| {
            text(record, "players")
                .split('/')
                .next()
                .and_then(|count| count.trim().parse::<u64>().ok())
        })
        .sum();
    let memory: u64 = online
        .iter()
        .filter_map(|record| record["ramMB"].as_u64())
        .sum();
    let tile = |label: &'static str, value: String, note: String| {
        column()
            .flex_1()
            .min_w_0()
            .gap(px(4.))
            .p_4()
            .rounded(px(18.))
            .bg(p.panel)
            .child(
                typography(TypeRole::Footnote)
                    .text_color(p.muted)
                    .child(label),
            )
            .child(typography(TypeRole::Headline).child(value))
            .child(
                typography(TypeRole::Footnote)
                    .text_color(p.tertiary)
                    .child(note),
            )
    };
    row()
        .gap_3()
        .child(tile(
            "Players",
            players.to_string(),
            if online.is_empty() {
                "No server running".into()
            } else {
                "Online right now".into()
            },
        ))
        .child(tile(
            "Running",
            format!("{} of {}", online.len(), records.len()),
            "Servers".into(),
        ))
        .child(tile(
            "Memory",
            design::size(memory.saturating_mul(1024 * 1024)),
            "Reserved by running servers".into(),
        ))
}

/// The two ways to add a server, kept on the home page so they're one click away.
fn quick_actions(cx: &Context<Desktop>) -> Div {
    let p = Palette::of(cx);
    let action = |id: &'static str, title: &'static str, detail: &'static str| {
        Button::new(id)
            .custom(
                ButtonCustomVariant::new(cx)
                    .color(p.panel)
                    .hover(p.hover)
                    .active(p.selected)
                    .foreground(p.text),
            )
            .flex_1()
            .h_auto()
            .p_4()
            .rounded(px(18.))
            .child(
                column()
                    .w_full()
                    .items_start()
                    .gap(px(2.))
                    .child(typography(TypeRole::RowTitle).child(title))
                    .child(
                        typography(TypeRole::Footnote)
                            .text_color(p.muted)
                            .child(detail),
                    ),
            )
    };
    column()
        .gap_3()
        .child(section_title("Add a server", p))
        .child(
            row()
                .gap_3()
                .child(
                    action("home-new", "New server", "Paper, Fabric, Vanilla and more").on_click(
                        cx.listener(|this, _, w, cx| {
                            this.navigate(Page::Servers, w, cx);
                            this.fleet.update(cx, |v, cx| v.begin_create(w, cx));
                        }),
                    ),
                )
                .child(
                    action("home-import", "Import server", "From a Catalyst ZIP export").on_click(
                        cx.listener(|this, _, w, cx| {
                            this.navigate(Page::Servers, w, cx);
                            this.fleet.update(cx, |v, cx| v.begin_import(w, cx));
                        }),
                    ),
                ),
        )
}

fn section_title(title: &'static str, p: Palette) -> Div {
    typography(TypeRole::Footnote)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.muted)
        .child(title)
}

/// One server as a card: the whole card opens it, the corner button starts or stops it.
fn server_card(record: &Value, cx: &Context<Desktop>) -> Div {
    let p = Palette::of(cx);
    let id = text(record, "id").to_owned();
    let name = text(record, "name").to_owned();
    let status = text(record, "status");
    let online = status == "Online";
    let idle = matches!(status, "Offline" | "Idle");
    let caption = format!("{} {}", text(record, "framework"), text(record, "version"));
    let players = online.then(|| text(record, "players").replace(' ', ""));
    let process = id.clone();
    let open = id.clone();
    div()
        .child(
            Button::new(SharedString::from(format!("home-server-{id}")))
                .custom(
                    ButtonCustomVariant::new(cx)
                        .color(p.panel)
                        .hover(p.control)
                        .active(p.secondary)
                        .foreground(p.text),
                )
                .rounded(px(18.))
                .w_full()
                .h_auto()
                .p_4()
                .accessibility_label(format!("Open {name}"))
                .on_click(cx.listener(move |this, _, w, cx| this.open_server(&open, false, w, cx)))
                .child(
                    column()
                        .w_full()
                        .gap_4()
                        .child(
                            row()
                                .w_full()
                                .gap_3()
                                .child(design::server_icon(record, 40., cx))
                                .child(
                                    column()
                                        .flex_1()
                                        .min_w_0()
                                        .items_start()
                                        .gap(px(2.))
                                        .child(
                                            typography(TypeRole::RowTitle).truncate().child(name),
                                        )
                                        .child(
                                            typography(TypeRole::Footnote)
                                                .text_color(p.muted)
                                                .truncate()
                                                .child(caption),
                                        ),
                                ),
                        )
                        .child(
                            row()
                                .w_full()
                                .justify_between()
                                .child(design::status(status, cx))
                                .children(players.map(|players| {
                                    typography(TypeRole::Footnote)
                                        .text_color(p.muted)
                                        .child(format!("{players} players"))
                                })),
                        ),
                ),
        )
        .relative()
        .child(
            div()
                .absolute()
                .top(px(16.))
                .right(px(16.))
                .when(idle, |ui| {
                    ui.child(
                        Button::new(SharedString::from(format!("start-{process}")))
                            .primary()
                            .rounded_full()
                            .h(px(30.))
                            .px_3()
                            .label("Start")
                            .on_click(cx.listener({
                                let process = process.clone();
                                move |this, _, w, cx| this.open_server(&process, true, w, cx)
                            })),
                    )
                })
                .when(online, |ui| {
                    ui.child(
                        Button::new(SharedString::from(format!("stop-{process}")))
                            .custom(
                                ButtonCustomVariant::new(cx)
                                    .color(p.control)
                                    .hover(p.danger.opacity(0.2))
                                    .active(p.danger.opacity(0.3))
                                    .foreground(p.text),
                            )
                            .rounded_full()
                            .h(px(30.))
                            .px_3()
                            .label("Stop")
                            .on_click(cx.listener(move |this, _, w, cx| {
                                super::run(
                                    this.service.clone(),
                                    "stopServer",
                                    serde_json::json!([process]),
                                    w,
                                    cx,
                                    |this, result, _, _| {
                                        if let Err(error) = result {
                                            this.closing_error = Some(error);
                                        }
                                    },
                                );
                            })),
                    )
                }),
        )
}
