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

/// Home: how many servers run, then every server as a card, then what happened lately.
pub(super) fn view(
    this: &Desktop,
    _window: &mut Window,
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
        .take(8)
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
            .child(
                row()
                    .justify_between()
                    .child(section_title("Servers", p))
                    .when(count > 0, |el| {
                        el.child(
                            Button::new("all-servers")
                                .ghost()
                                .rounded_full()
                                .label(if count > 8 { "View all" } else { "Manage" })
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.navigate(Page::Servers, w, cx)
                                })),
                        )
                    }),
            )
            .when(loading && count == 0, |el| {
                el.child(div().h(px(96.)).rounded(px(18.)).bg(p.panel))
            })
            .child(div().grid().grid_cols(2).gap_3().children(cards))
    };
    let activity = (!this.activity.is_empty()).then(|| {
        column()
            .gap_3()
            .child(section_title("Recent activity", p))
            .child(
                column()
                    .rounded(px(18.))
                    .bg(p.panel)
                    .px_4()
                    .py_2()
                    .children(this.activity.iter().rev().take(6).enumerate().map(
                        |(index, message)| {
                            row()
                                .gap_3()
                                .min_h(px(40.))
                                .when(index > 0, |el| el.border_t_1().border_color(p.border))
                                .child(div().size(px(6.)).rounded_full().bg(p.tertiary))
                                .child(
                                    typography(TypeRole::Subhead)
                                        .truncate()
                                        .child(message.clone()),
                                )
                        },
                    )),
            )
    });
    design::faded(
        design::scroll("family-home").child(
            column()
                .w_full()
                .max_w(px(760.))
                .mx_auto()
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
                .child(servers)
                .children(activity),
        ),
        cx,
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
                                .child(
                                    div()
                                        .size(px(40.))
                                        .flex_shrink_0()
                                        .rounded(px(12.))
                                        .bg(if online { p.accent } else { p.control })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            gpui_kit::component::Icon::new(
                                                gpui_kit::assets::IconName::Server,
                                            )
                                            .text_color(if online { p.on_accent } else { p.muted }),
                                        ),
                                )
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
