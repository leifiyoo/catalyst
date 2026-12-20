use super::*;

impl Properties {
    pub(super) fn property_panel(&self, cx: &mut Context<Self>) -> Div {
        let p = Palette::of(cx);
        let dirty = self.properties_dirty(cx);
        let busy = self.loading || self.saving || self.refresh_pending;
        let query = self.search.read(cx).value().trim().to_ascii_lowercase();
        let mut body = column()
            .gap(px(Metrics::GRID_GUTTER))
            .pb(px(Metrics::PAGE_INSET))
            .child(
                row()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .max_w(px(360.))
                            .child(search_input(&self.search, cx).aria_label("Search properties")),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("refresh-properties")
                            .ghost()
                            .rounded_full()
                            .icon(IconName::RefreshCw)
                            .tooltip(if self.load_failed { "Retry" } else { "Reload from disk" })
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, w, cx| this.load_properties(w, cx))),
                    ),
            )
            .children(self.feedback.view(cx))
            .when(dirty, |el| {
                el.child(
                    row()
                        .gap_3()
                        .p(px(12.))
                        .pl(px(18.))
                        .rounded(px(14.))
                        .bg(p.accent.opacity(0.12))
                        .child(
                            typography(TypeRole::Subhead).flex_1().child(
                                if self.conflicts {
                                    "Unsaved changes. The file also changed on disk; saving keeps yours."
                                } else if self.load_failed {
                                    "Reload the file before saving your changes."
                                } else {
                                    "You have unsaved changes."
                                },
                            ),
                        )
                        .child(
                            Button::new("discard-properties")
                                .ghost()
                                .rounded_full()
                                .label("Discard")
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, w, cx| this.discard_properties(w, cx))),
                        )
                        .child(
                            capsule("save-properties")
                                .primary()
                                .label(if self.saving { "Saving…" } else { "Save" })
                                .disabled(busy || self.load_failed)
                                .on_click(cx.listener(|this, _, w, cx| this.save_properties(w, cx))),
                        ),
                )
            })
            .when(self.loading && self.rows.is_none(), |el| {
                el.child(muted("Loading…", cx))
            });
        let Some(rows) = &self.rows else {
            return body;
        };
        if rows.iter().all(|prop| prop.line.comment.is_some()) {
            return body.child(
                column()
                    .items_center()
                    .gap_1()
                    .py(px(48.))
                    .child(typography(TypeRole::Label).child("No properties yet"))
                    .child(muted(
                        "Start the server once to create server.properties.",
                        cx,
                    )),
            );
        }
        let mut visible = false;
        for category in Category::ALL {
            let matching = rows
                .iter()
                .enumerate()
                .filter(|(_, prop)| {
                    prop.line.comment.is_none()
                        && Category::of(&prop.line.key) == category
                        && (query.is_empty()
                            || prop.line.key.to_ascii_lowercase().contains(&query)
                            || humanize(&prop.line.key)
                                .to_ascii_lowercase()
                                .contains(&query)
                            || prop.value(cx).to_ascii_lowercase().contains(&query))
                })
                .map(|(index, _)| index)
                .collect::<Vec<_>>()
                .into_iter()
                .map(|index| self.property_row(index, &rows[index], busy, cx))
                .collect::<Vec<_>>();
            if matching.is_empty() {
                continue;
            }
            visible = true;
            body = body.child(group(category.label(), matching, cx));
        }
        if !visible {
            body = body.child(muted(format!("Nothing matches “{query}”."), cx));
        }
        body
    }

    /// A property as a settings row: a readable name, the raw key as hint, and the
    /// control that fits its value (switch, choice pills or a field).
    fn property_row(
        &self,
        index: usize,
        prop: &Property,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = Palette::of(cx);
        let key = prop.line.key.clone();
        let control = if let Some(input) = &prop.input {
            div()
                .w(px(220.))
                .child(
                    naked_input(input, cx)
                        .aria_label(key.clone())
                        .disabled(busy),
                )
                .into_any_element()
        } else if matches!(prop.line.value.as_str(), "true" | "false") {
            crate::desktop::toggle::Toggle::new(("property-toggle", index))
                .accessibility_label(key.clone())
                .checked(prop.line.value == "true")
                .disabled(busy)
                .on_change(cx.listener(move |this, checked: &bool, _, cx| {
                    this.set_value(index, if *checked { "true" } else { "false" }, cx)
                }))
                .into_any_element()
        } else {
            row()
                .gap(px(2.))
                .p(px(3.))
                .rounded_full()
                .bg(p.background)
                .children(
                    Kind::choices(&key)
                        .iter()
                        .copied()
                        .enumerate()
                        .map(|(i, choice)| {
                            let active = prop.line.value == choice;
                            Button::new(("property-choice", index * 8 + i))
                                .ghost()
                                .rounded_full()
                                .compact()
                                .h(px(28.))
                                .px_3()
                                .bg(if active {
                                    p.control
                                } else {
                                    p.background.opacity(0.)
                                })
                                .child(
                                    typography(TypeRole::Footnote)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if active { p.text } else { p.muted })
                                        .child(capitalize(choice)),
                                )
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_value(index, choice, cx)
                                }))
                        }),
                )
                .into_any_element()
        };
        let edited = prop.edited(cx);
        list_row(
            humanize(&key),
            Some(SharedString::from(if edited {
                format!("{key} · edited")
            } else {
                key
            })),
            control,
            cx,
        )
    }

    pub(super) fn set_value(&mut self, index: usize, value: &str, cx: &mut Context<Self>) {
        if self.loading || self.saving || self.refresh_pending {
            return;
        }
        if let Some(prop) = self.rows.as_mut().and_then(|rows| rows.get_mut(index)) {
            prop.line.value = value.to_owned();
            if !self.load_failed {
                self.feedback = Feedback::None;
            }
            cx.notify();
        }
    }
}

/// "max-players" → "Max players", so rows read like settings instead of file keys.
fn humanize(key: &str) -> String {
    capitalize(&key.replace(['-', '.', '_'], " "))
}

fn capitalize(value: &str) -> String {
    let mut chars = value.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}
