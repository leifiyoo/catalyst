use gpui_kit::{
    component::{
        Selectable,
        button::{Button, ButtonCustomVariant, ButtonVariants},
    },
    prelude::FluentBuilder,
    *,
};

use super::{
    Desktop, Page, TABS, Tab, dashboard,
    design::{self, Metrics, Palette, TypeRole, column, row, text, typography},
};

impl Render for Desktop {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let content = match self.page {
            Page::Dashboard => dashboard::view(self, w, cx).into_any_element(),
            Page::Servers => self.fleet.clone().into_any_element(),
            Page::Server => self.server_page(w, cx).into_any_element(),
            Page::Analytics => self.analytics_page(cx).into_any_element(),
            Page::Settings => self.preferences.clone().into_any_element(),
        };
        let notice = self.preferences.read(cx).update_notice(cx);
        let stage = self.transition.style(
            column().flex_1().min_h_0().min_w_0().overflow_hidden(),
            w,
            cx,
        );
        let compact = w.viewport_size().width < px(1090.);
        let assistant_on = self.assistant.read(cx).enabled();
        if assistant_on {
            let detail = self.page_detail(cx);
            self.assistant.update(cx, |view, _| view.set_detail(detail));
        }
        column()
            .size_full()
            .overflow_hidden()
            .bg(p.background)
            .text_color(p.text)
            .child(super::smooth::layer(cx.reduce_motion()))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, w, cx| this.go(true, w, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, w, cx| this.go(false, w, cx)),
            )
            .child(self.toolbar(cx))
            .child(
                row()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .items_stretch()
                    .overflow_hidden()
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .px(px(Metrics::PAGE_INSET))
                            .when_some(notice, |ui, n| ui.child(div().py_2().child(n)))
                            .when_some(self.closing_error.clone(), |ui, e| {
                                ui.child(div().py_2().child(design::error(e, cx)))
                            })
                            .child(
                                column()
                                    .flex_1()
                                    .min_h_0()
                                    .w_full()
                                    .max_w(px(Metrics::FRAME))
                                    .mx_auto()
                                    .child(stage.child(content)),
                            ),
                    )
                    .when(self.show_assistant && assistant_on, |ui| {
                        ui.child(
                            column()
                                .w(px(352.))
                                .max_w_full()
                                .h_full()
                                .min_h_0()
                                .when(compact, |ui| {
                                    ui.absolute().right_0().bottom_0().top_0().occlude()
                                })
                                .flex_shrink_0()
                                .border_l_1()
                                .border_color(p.border)
                                .bg(p.tray)
                                .child(self.assistant.clone()),
                        )
                    }),
            )
            .child(self.dock(cx))
            .child(super::smooth::autoscroll::marker(p.tray, p.text))
            .when(self.closing, |tree| {
                tree.child(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .bg(p.background)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            column()
                                .gap(px(Metrics::TITLE_GAP))
                                .child(typography(TypeRole::Title).child("Closing Catalyst"))
                                .child(
                                    typography(TypeRole::Body)
                                        .text_color(p.muted)
                                        .child("Running servers are saving their worlds."),
                                ),
                        ),
                )
            })
    }
}

impl Desktop {
    fn toolbar(&self, cx: &mut Context<Self>) -> Div {
        let p = Palette::of(cx);
        let dashboard = self.page == Page::Dashboard;
        let left = if self.page == Page::Server {
            div().into_any_element()
        } else if dashboard {
            row()
                .gap(px(14.))
                .child(
                    img(super::assets::MARK)
                        .size(px(Metrics::AVATAR_SIZE))
                        .flex_shrink_0(),
                )
                .child(typography(TypeRole::PageTitle).child("Catalyst"))
                .into_any_element()
        } else {
            div().w(px(Metrics::NAV_HEIGHT)).into_any_element()
        };
        row()
            .h(px(if dashboard {
                72.
            } else if self.page == Page::Server {
                20.
            } else {
                60.
            }))
            .pt(px(12.))
            .flex_shrink_0()
            .px(px(Metrics::PAGE_INSET))
            .child(
                row()
                    .w_full()
                    .max_w(px(Metrics::FRAME))
                    .mx_auto()
                    .justify_between()
                    .child(left)
                    .when(self.assistant.read(cx).enabled(), |bar| {
                        bar.child(
                            glyph_button(
                                "open-assistant",
                                "Assistant",
                                if self.show_assistant {
                                    "icons/message-circle-filled.svg"
                                } else {
                                    "icons/message-circle.svg"
                                },
                                if self.show_assistant { p.text } else { p.muted },
                                Metrics::NAV_HEIGHT,
                            )
                            .selected(self.show_assistant)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_assistant = !this.show_assistant;
                                cx.notify();
                            })),
                        )
                    }),
            )
    }

    /// The page switcher: a floating pill with an icon and a label per page, so the
    /// current page reads at a glance instead of relying on icon tint alone.
    fn dock(&self, cx: &Context<Self>) -> Div {
        let p = Palette::of(cx);
        row()
            .justify_center()
            .bg(p.background)
            .pt(px(6.))
            .pb(px(14.))
            .flex_shrink_0()
            .child(
                row()
                    .gap(px(4.))
                    .p(px(4.))
                    .rounded_full()
                    .bg(p.panel)
                    .border_1()
                    .border_color(p.border)
                    .children(
                        [
                            (
                                Page::Dashboard,
                                "nav-dashboard",
                                "Home",
                                "icons/house.svg",
                                "icons/house-filled.svg",
                            ),
                            (
                                Page::Servers,
                                "nav-servers",
                                "Servers",
                                "icons/server.svg",
                                "icons/server-filled.svg",
                            ),
                            (
                                Page::Analytics,
                                "nav-analytics",
                                "Analytics",
                                "icons/chart-no-axes-column.svg",
                                "icons/chart-filled.svg",
                            ),
                            (
                                Page::Settings,
                                "nav-settings",
                                "Settings",
                                "icons/settings.svg",
                                "icons/settings-filled.svg",
                            ),
                        ]
                        .into_iter()
                        .map(|(page, id, label, outline, filled)| {
                            let active = page == self.page
                                || (page == Page::Servers && self.page == Page::Server);
                            let ink = if active { p.text } else { p.muted };
                            // Custom fills so the selected pill keeps its fill on hover and
                            // the others light up a little under the pointer.
                            Button::new(id)
                                .custom(
                                    ButtonCustomVariant::new(cx)
                                        .color(if active {
                                            p.control
                                        } else {
                                            p.panel.opacity(0.)
                                        })
                                        .hover(if active {
                                            p.control
                                        } else {
                                            p.control.opacity(0.55)
                                        })
                                        .active(p.control)
                                        .foreground(ink),
                                )
                                .compact()
                                .h(px(38.))
                                .px(px(16.))
                                .rounded_full()
                                .accessibility_label(label)
                                .aria_selected(active)
                                .child(
                                    row()
                                        .gap(px(8.))
                                        .child(glyph(
                                            if active { filled } else { outline },
                                            ink,
                                            17.,
                                        ))
                                        .child(
                                            typography(TypeRole::Footnote)
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(ink)
                                                .child(label),
                                        ),
                                )
                                .on_click(
                                    cx.listener(move |this, _, w, cx| this.navigate(page, w, cx)),
                                )
                        }),
                    ),
            )
    }

    fn server_page(&self, window: &mut Window, cx: &Context<Self>) -> Div {
        let Some(server) = &self.server else {
            return column().child("Server not found");
        };
        let p = Palette::of(cx);
        let record = server.overview.read(cx).record();
        let pane = match server.tab {
            Tab::Overview => server.overview.clone().into_any_element(),
            Tab::Files => server.files.clone().into_any_element(),
            Tab::Properties => server.properties.clone().into_any_element(),
            Tab::Settings => server.admin.clone().into_any_element(),
            Tab::Content => server.catalog.as_ref().map_or_else(
                || div().into_any_element(),
                |v| v.clone().into_any_element(),
            ),
            Tab::Analytics => server.analytics.as_ref().map_or_else(
                || div().into_any_element(),
                |v| v.clone().into_any_element(),
            ),
        };
        column()
            .size_full()
            .min_w_0()
            .min_h_0()
            .gap(px(Metrics::GRID_GUTTER))
            .child(
                row()
                    .gap(px(6.))
                    .min_w_0()
                    .flex_shrink_0()
                    .child(
                        glyph_button(
                            "back-servers",
                            "Back to servers",
                            "icons/chevron-left.svg",
                            p.text,
                            Metrics::NAV_HEIGHT,
                        )
                        .on_click(
                            cx.listener(|this, _, w, cx| this.navigate(Page::Servers, w, cx)),
                        ),
                    )
                    .child(design::server_icon(record, 44., cx))
                    .child(
                        column()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                row()
                                    .gap_2()
                                    .child(
                                        typography(TypeRole::Headline)
                                            .truncate()
                                            .child(text(record, "name").to_owned()),
                                    )
                                    .child(design::status_pill(text(record, "status"), cx)),
                            )
                            .child(typography(TypeRole::Footnote).text_color(p.muted).child(
                                format!(
                                    "{} {}",
                                    text(record, "framework"),
                                    text(record, "version")
                                ),
                            )),
                    ),
            )
            .child(
                row()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(p.border)
                    .children(TABS.map(|(tab, label)| {
                        let selected = server.tab == tab;
                        Button::new(("server-tab", tab as usize))
                            .ghost()
                            .label(label)
                            .aria_selected(selected)
                            .rounded_none()
                            .flex_1()
                            .h(px(Metrics::NAV_HEIGHT))
                            .text_size(px(15.))
                            .custom(
                                ButtonCustomVariant::new(cx)
                                    .color(p.background.opacity(0.))
                                    .hover(p.background.opacity(0.))
                                    .active(p.background.opacity(0.)),
                            )
                            .text_color(if selected { p.text } else { p.tertiary })
                            .border_b_2()
                            .border_color(if selected {
                                p.text
                            } else {
                                transparent_black()
                            })
                            .on_click(cx.listener(move |this, _, w, cx| this.tab(tab, w, cx)))
                    })),
            )
            .child(
                column()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        self.server_transition
                            .style(column().flex_1().min_h_0().min_w_0(), window, cx)
                            .child(pane),
                    ),
            )
    }

    fn analytics_page(&self, cx: &Context<Self>) -> Div {
        let p = Palette::of(cx);
        let records = &self.registry.read(cx).records;
        let mut pane = column()
            .size_full()
            .min_h_0()
            .gap(px(Metrics::GRID_GUTTER))
            .child(typography(TypeRole::PageTitle).child("Analytics"));
        if records.is_empty() {
            return pane.child(
                typography(TypeRole::Body)
                    .text_color(p.muted)
                    .child("Create a server to see its activity."),
            );
        }
        pane = pane.child(
            row()
                .gap_1()
                .flex_wrap()
                .children(records.iter().map(|record| {
                    let id = text(record, "id").to_owned();
                    let selected = self
                        .standalone
                        .as_ref()
                        .is_some_and(|(current, _)| current == &id);
                    let label = text(record, "name").to_owned();
                    Button::new(SharedString::from(format!("analytics-server-{id}")))
                        .ghost()
                        .selected(selected)
                        .label(label)
                        .rounded_full()
                        .on_click(cx.listener(move |this, _, w, cx| {
                            let record = this
                                .registry
                                .read(cx)
                                .records
                                .iter()
                                .find(|r| text(r, "id") == id)
                                .cloned();
                            if let Some(record) = record {
                                this.select_analytics(record, w, cx);
                            }
                        }))
                })),
        );
        pane.children(
            self.standalone
                .as_ref()
                .map(|(_, view)| column().flex_1().min_h_0().child(view.clone())),
        )
    }
}

fn glyph(path: &'static str, color: Hsla, size: f32) -> Svg {
    svg()
        .path(path)
        .size(px(size))
        .flex_shrink_0()
        .text_color(color)
}

fn glyph_button(
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    color: Hsla,
    width: f32,
) -> Button {
    Button::new(id)
        .ghost()
        .compact()
        .w(px(width))
        .h(px(Metrics::NAV_HEIGHT))
        .rounded_full()
        .child(glyph(icon, color, 24.))
        .accessibility_label(label)
        .tooltip(label)
}
