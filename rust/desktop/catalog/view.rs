use super::*;

impl Catalog {
    pub(super) fn installs_status(&self, cx: &Context<Self>) -> Div {
        let p = Palette::of(cx);
        column()
            .gap_2()
            .when(self.checking_installs, |el| {
                el.child(
                    typography(TypeRole::Subhead)
                        .text_color(p.muted)
                        .child("Loading…"),
                )
            })
            .when_some(self.installed_error.as_ref(), |el, message| {
                el.child(error(
                    format!("Couldn't load installed content: {message}"),
                    cx,
                ))
                .child(
                    Button::new("retry-modrinth-installed")
                        .label("Retry")
                        .ghost()
                        .small()
                        .on_click(
                            cx.listener(|this, _, window, cx| this.refresh_installs(window, cx)),
                        ),
                )
            })
    }

    pub(super) fn feedback(&self, cx: &Context<Self>) -> Option<Div> {
        let p = Palette::of(cx);
        self.feedback.as_ref().map(|message| match message {
            Ok(message) => typography(TypeRole::Subhead)
                .text_color(p.positive)
                .child(message.clone()),
            Err(message) => error(message.clone(), cx),
        })
    }

    pub(super) fn project_action(
        &self,
        project: &Project,
        detail: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = Palette::of(cx);
        if let Some((change, _)) = self.changing.as_ref().filter(|(_, id)| id == &project.id) {
            return typography(TypeRole::Footnote)
                .text_color(p.muted)
                .child(change.busy())
                .into_any_element();
        }
        if self.installed(&project.id) {
            return TypeRole::Footnote
                .style(row())
                .font_weight(FontWeight::SEMIBOLD)
                .gap(px(5.))
                .h(px(30.))
                .px_3()
                .rounded_full()
                .bg(p.positive.opacity(0.14))
                .text_color(p.positive)
                .child(Icon::new(IconName::Check).size(px(14.)))
                .child("Installed")
                .into_any_element();
        }
        let project = project.clone();
        let id = (ElementId::from("modrinth-install"), project.id.clone());
        let button = if detail {
            capsule(id).primary().px(px(28.))
        } else {
            soft_capsule(id, cx).h(px(32.))
        };
        button
            .label("Install")
            .accessibility_label(format!("Install {}", project.title))
            .disabled(!self.can_change())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_installer(project.clone(), window, cx)
            }))
            .into_any_element()
    }

    /// One project as a hoverable row: clicking anywhere opens its details, the
    /// trailing slot holds the action.
    pub(super) fn project_row(
        &self,
        index: usize,
        project: &Project,
        caption: String,
        trailing: AnyElement,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = Palette::of(cx);
        let open = project.clone();
        // One line per row: descriptions may contain line breaks.
        let caption = caption.split_whitespace().collect::<Vec<_>>().join(" ");
        motion::rise(
            (ElementId::from("project-row"), project.id.clone()),
            index,
            div()
                .relative()
                .child(
                    div()
                        .id((ElementId::from("project-open"), project.id.clone()))
                        .flex()
                        .items_center()
                        .gap_3()
                        .p(px(10.))
                        .pr(px(130.))
                        .rounded(px(14.))
                        .cursor_pointer()
                        .hover(|el| el.bg(p.panel))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.show_project(open.clone(), window, cx)
                        }))
                        .child(avatar(project, Metrics::ICON_SIZE, cx))
                        .child(
                            column()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.))
                                .child(
                                    typography(TypeRole::RowTitle)
                                        .truncate()
                                        .child(project.title.clone()),
                                )
                                .when(!caption.is_empty(), |el| {
                                    el.child(
                                        typography(TypeRole::Footnote)
                                            .text_color(p.muted)
                                            .truncate()
                                            .child(caption),
                                    )
                                }),
                        ),
                )
                .child(
                    row()
                        .absolute()
                        .right(px(10.))
                        .top_0()
                        .bottom_0()
                        .child(trailing),
                ),
        )
    }
}

impl Render for Catalog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let root = column().size_full().min_h_0().gap(px(Metrics::GRID_GUTTER));
        if self.server.is_none() {
            return root.child(
                typography(TypeRole::Body)
                    .text_color(p.muted)
                    .child("Content is available for Paper, Purpur, Fabric and Forge."),
            );
        }
        if let Some(project) = &self.active {
            return root
                .child(
                    row().child(
                        Button::new("modrinth-back")
                            .icon(IconName::ChevronLeft)
                            .label(if self.show_installed {
                                "Installed"
                            } else {
                                "Explore"
                            })
                            .ghost()
                            .rounded_full()
                            .ml(px(-10.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active = None;
                                cx.notify();
                            })),
                    ),
                )
                .children(self.feedback(cx))
                .when(
                    self.checking_installs || self.installed_error.is_some(),
                    |el| el.child(self.installs_status(cx)),
                )
                .child(faded(
                    scroll((ElementId::from("modrinth-project"), project.id.clone()))
                        .track_scroll(&self.detail_scroll)
                        .child(self.details_view(project, cx).pb(px(Metrics::PAGE_INSET))),
                    cx,
                ));
        }
        let target = cx.weak_entity();
        let root = root
            .child(segmented(
                "content-pages",
                &["Explore", "Installed"],
                usize::from(self.show_installed),
                120.,
                move |index, _, cx| {
                    let _ = target.update(cx, |this, cx| {
                        this.show_installed = index == 1;
                        cx.notify();
                    });
                },
                window,
                cx,
            ))
            .children(self.feedback(cx))
            .when(
                self.checking_installs || self.installed_error.is_some(),
                |el| el.child(self.installs_status(cx)),
            );
        if self.show_installed {
            root.child(faded(
                scroll("modrinth-installed")
                    .track_scroll(&self.install_scroll)
                    .child(self.installed_view(cx)),
                cx,
            ))
        } else {
            root.child(faded(
                scroll("modrinth-browse")
                    .track_scroll(&self.browse_scroll)
                    .child(self.browse_view(cx)),
                cx,
            ))
        }
    }
}
