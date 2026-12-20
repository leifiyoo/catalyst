use super::{project::compact, *};

const SEARCH_HEIGHT: f32 = 44.;

impl Catalog {
    pub(super) fn browse_view(&self, cx: &Context<Self>) -> Div {
        let p = Palette::of(cx);
        // One compact toolbar: search submits on Enter, filters sit beside it.
        let controls = row()
            .gap_2()
            .child(
                div().min_w_0().flex_1().child(
                    TypeRole::RowTitle
                        .style(Input::new(&self.query))
                        .aria_label("Search projects")
                        .cleanable(true)
                        .prefix(Icon::new(IconName::Search).text_color(p.muted))
                        .h(px(SEARCH_HEIGHT))
                        .rounded_full()
                        .bg(p.inset)
                        .border_color(p.inset)
                        .disabled(self.searching),
                ),
            )
            .child(
                div().w(px(150.)).child(
                    Select::new(&self.sort)
                        .accessibility_label("Sort by")
                        .disabled(self.searching),
                ),
            )
            .child(
                div().w(px(190.)).child(
                    Select::new(&self.filter)
                        .accessibility_label("Compatibility")
                        .disabled(self.searching),
                ),
            );
        let mut body =
            column()
                .gap(px(Metrics::GRID_GUTTER))
                .child(controls)
                .when(self.searching, |el| {
                    el.child(
                        typography(TypeRole::Subhead)
                            .text_color(p.muted)
                            .child("Searching…"),
                    )
                });
        if let Some((request, message)) = &self.search_error {
            let request = request.clone();
            body = body.child(
                column()
                    .gap_2()
                    .child(error(format!("Could not search Modrinth: {message}"), cx))
                    .child(
                        row().child(
                            Button::new("retry-modrinth-search")
                                .label("Retry")
                                .ghost()
                                .small()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.search(request.clone(), window, cx)
                                })),
                        ),
                    ),
            );
        }
        let Some((request, data)) = &self.search else {
            return body;
        };
        let hits = rows(&data["hits"]);
        if hits.is_empty() {
            let prompt = if request.query.is_empty() {
                "No projects match these filters.".to_owned()
            } else {
                format!("No matches for “{}”.", request.query)
            };
            return body.child(
                column()
                    .gap_2()
                    .child(typography(TypeRole::Label).child("No results"))
                    .child(
                        typography(TypeRole::Subhead)
                            .text_color(p.muted)
                            .child(prompt),
                    )
                    .when(!request.query.is_empty(), |el| {
                        el.child(
                            row().child(
                                Button::new("clear-modrinth-search")
                                    .label("Clear search")
                                    .small()
                                    .disabled(self.searching)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.query.update(cx, |input, cx| {
                                            input.set_value("", window, cx)
                                        });
                                        this.submit_search(window, cx);
                                    })),
                            ),
                        )
                    }),
            );
        }
        if self.search_error.is_some() {
            body = body.child(
                typography(TypeRole::Subhead)
                    .text_color(p.muted)
                    .child("Showing previous results."),
            );
        }
        if !hits.is_empty() {
            body = body.child(column().gap_1().children(hits.iter().enumerate().map(
                |(index, hit)| {
                    let project = Project::new(hit);
                    let downloads = hit["downloads"].as_u64().unwrap_or_default();
                    let caption = if project.description.is_empty() {
                        format!("{} downloads", compact(downloads))
                    } else {
                        project.description.clone()
                    };
                    let action = self.project_action(&project, false, cx);
                    self.project_row(index, &project, caption, action, cx)
                },
            )));
        }
        let total = data["totalHits"].as_u64().unwrap_or_default();
        let pages = total.div_ceil(PAGE_SIZE);
        let previous = Search {
            page: request.page.saturating_sub(1),
            ..request.clone()
        };
        let next = Search {
            page: request.page + 1,
            ..request.clone()
        };
        body.child(
            row()
                .justify_between()
                .gap_2()
                .flex_wrap()
                .child(
                    typography(TypeRole::Subhead)
                        .text_color(p.muted)
                        .child(format!(
                            "Page {} of {} · {total} results",
                            request.page + 1,
                            pages.max(1),
                        )),
                )
                .when(pages > 1, |el| {
                    el.child(
                        row()
                            .gap_2()
                            .child(
                                Button::new("previous-modrinth-page")
                                    .label("Previous")
                                    .small()
                                    .disabled(self.searching || request.page == 0)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.search(previous.clone(), window, cx)
                                    })),
                            )
                            .child(
                                Button::new("next-modrinth-page")
                                    .label("Next")
                                    .small()
                                    .disabled(self.searching || request.page + 1 >= pages)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.search(next.clone(), window, cx)
                                    })),
                            ),
                    )
                }),
        )
    }
}
