use gpui_kit::component::{
    Disableable,
    button::{Button, ButtonVariants},
    menu::{DropdownMenu, PopupMenu, PopupMenuItem},
};

use super::*;
use crate::desktop::design::{capsule, column, row, scroll, size, typography};

impl Fleet {
    fn server_row(&self, record: &Value, p: Palette, cx: &Context<Self>) -> Div {
        let id = SharedString::from(text(record, "id").to_owned());
        let name = text(record, "name");
        let framework = text(record, "framework");
        let version = text(record, "version");
        let status = text(record, "status");
        let players = text(record, "players");
        let metadata = match record["ramMB"].as_u64() {
            Some(mb) => format!(
                "{framework} {version} · {} heap",
                size(mb.saturating_mul(1024 * 1024))
            ),
            None => format!("{framework} {version}"),
        };
        let status_color = match status {
            "Online" => p.positive,
            "Starting" | "Stopping" | "Restarting" => p.warning,
            _ => p.muted,
        };
        let open_id = id.clone();
        let start_id = id.clone();
        let view = cx.weak_entity();
        let actions_name = SharedString::from(name.to_owned());
        row()
            .min_h(px(Metrics::ROW_PITCH))
            .gap_2()
            .child(
                Button::new((ElementId::from("fleet-open"), id.clone()))
                    .ghost()
                    .rounded(px(Metrics::FIELD_RADIUS))
                    .h(px(Metrics::ROW_PITCH))
                    .pl_0()
                    .flex_1()
                    .min_w_0()
                    .accessibility_label(format!(
                        "Open {name}, {metadata}, {status}, {players} players"
                    ))
                    .child(
                        row()
                            .w_full()
                            .min_w_0()
                            .gap_3()
                            .child(
                                row()
                                    .size(px(Metrics::ICON_SIZE))
                                    .flex_shrink_0()
                                    .justify_center()
                                    .rounded_full()
                                    .bg(p.inset)
                                    .child(
                                        Icon::empty()
                                            .path("icons/server.svg")
                                            .text_color(p.accent)
                                            .size_5(),
                                    ),
                            )
                            .child(
                                column()
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        typography(TypeRole::RowTitle)
                                            .text_color(p.text)
                                            .truncate()
                                            .child(name.to_owned()),
                                    )
                                    .child(
                                        typography(TypeRole::Subhead)
                                            .text_color(p.muted)
                                            .truncate()
                                            .child(metadata),
                                    ),
                            )
                            .child(
                                column()
                                    .items_end()
                                    .flex_shrink_0()
                                    .child(
                                        row()
                                            .gap_1()
                                            .child(div().size_1p5().rounded_full().bg(status_color))
                                            .child(
                                                typography(TypeRole::RowTitle)
                                                    .text_color(p.text)
                                                    .child(status.to_owned()),
                                            ),
                                    )
                                    .child(
                                        typography(TypeRole::Subhead)
                                            .text_color(p.muted)
                                            .child(format!("{players} players")),
                                    ),
                            ),
                    )
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(FleetEvent::Open(open_id.to_string()))
                    })),
            )
            .child(div().w(px(60.)).flex_shrink_0().flex().justify_end().when(
                matches!(status, "Offline" | "Idle"),
                |controls| {
                    controls.child(
                        TypeRole::Label
                            .style(capsule((ElementId::from("fleet-start"), id.clone())))
                            .ghost()
                            .px_2()
                            .label("Start")
                            .accessibility_label(format!("Start {name}"))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(FleetEvent::Start(start_id.to_string()))
                            })),
                    )
                },
            ))
            .child(
                capsule((ElementId::from("fleet-actions"), id.clone()))
                    .ghost()
                    .w(px(Metrics::CONTROL_HEIGHT))
                    .px_0()
                    .icon(Icon::empty().path("icons/ellipsis.svg"))
                    .accessibility_label(format!("Manage {name}"))
                    .tooltip("Manage Server")
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                        let opening_folder = view
                            .upgrade()
                            .is_some_and(|view| view.read(cx).opening_folder);
                        server_actions(menu, &view, &id, &actions_name, opening_folder)
                    }),
            )
    }

    fn sort_control(&self, p: Palette, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        let current = self.sort;
        capsule("fleet-sort")
            .ghost()
            .label(format!("Sort: {}", current.label()))
            .text_color(p.muted)
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                Sort::ALL.into_iter().fold(menu, |menu, sort| {
                    let view = view.clone();
                    menu.item(
                        PopupMenuItem::new(sort.label())
                            .checked(sort == current)
                            .on_click(move |_, _, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.sort = sort;
                                    this.page = 0;
                                    cx.notify();
                                });
                            }),
                    )
                })
            })
    }
}

fn server_actions(
    mut menu: PopupMenu,
    view: &WeakEntity<Fleet>,
    id: &SharedString,
    name: &SharedString,
    opening_folder: bool,
) -> PopupMenu {
    let folder_view = view.clone();
    let folder_id = id.clone();
    menu = menu.item(
        PopupMenuItem::new(if opening_folder {
            "Opening Folder"
        } else {
            "Open Folder"
        })
        .disabled(opening_folder)
        .on_click(move |_, window, cx| {
            let _ = folder_view.update(cx, |_, cx| {
                let id = folder_id.clone();
                cx.defer_in(window, move |this, window, cx| {
                    this.open_folder(id.as_ref(), window, cx)
                });
            });
        }),
    );
    for (label, delete) in [("Rename…", false), ("Delete…", true)] {
        let view = view.clone();
        let id = id.clone();
        let name = name.clone();
        menu = menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
            let operation = if delete {
                Operation::Delete(id.to_string(), name.to_string())
            } else {
                Operation::Rename(id.to_string(), name.to_string())
            };
            let _ = view.update(cx, |_, cx| {
                cx.defer_in(window, move |this, window, cx| {
                    this.open_editor(operation, window, cx)
                });
            });
        }));
    }
    menu
}

fn skeleton_row(p: Palette) -> Div {
    row()
        .gap_3()
        .h(px(Metrics::ROW_PITCH))
        .child(
            div()
                .size(px(Metrics::ICON_SIZE))
                .rounded_full()
                .bg(p.inset),
        )
        .child(
            column()
                .gap_2()
                .child(div().w_24().h_3().rounded_full().bg(p.inset))
                .child(div().w_16().h_2().rounded_full().bg(p.inset)),
        )
}

impl Render for Fleet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let registry = self.registry.read(cx);
        let query = self.search.read(cx).value();
        let query_text = query.trim().to_lowercase();
        let valid = |record: &&Value| {
            query_text.is_empty()
                || ["name", "framework", "version", "status"]
                    .iter()
                    .any(|key| text(record, key).to_lowercase().contains(&query_text))
        };
        let mut ordered = Vec::new();
        let matched = match self.sort {
            Sort::Added if query_text.is_empty() => registry.records.len(),
            Sort::Added => registry.records.iter().filter(valid).count(),
            sort => {
                ordered.extend(registry.records.iter().filter(valid));
                let compare_name = |left: &Value, right: &Value| {
                    text(left, "name")
                        .chars()
                        .flat_map(char::to_lowercase)
                        .cmp(text(right, "name").chars().flat_map(char::to_lowercase))
                };
                ordered.sort_by(|left, right| {
                    if sort == Sort::Status {
                        text(left, "status")
                            .cmp(text(right, "status"))
                            .then_with(|| compare_name(left, right))
                    } else {
                        compare_name(left, right)
                    }
                });
                ordered.len()
            }
        };
        let pages = matched.div_ceil(PAGE_SIZE).max(1);
        self.page = self.page.min(pages - 1);
        let mut list = column();
        if let Some(problem) = &registry.error {
            list = list.child(
                column()
                    .items_start()
                    .gap_2()
                    .child(
                        typography(TypeRole::Body)
                            .text_color(p.danger)
                            .child(problem.clone()),
                    )
                    .child(
                        capsule("fleet-retry")
                            .label("Retry")
                            .disabled(registry.pending)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(FleetEvent::Refresh))),
                    ),
            );
        }
        if matched > 0 {
            let start = self.page * PAGE_SIZE;
            let render_row = |record| self.server_row(record, p, cx);
            list = if self.sort == Sort::Added {
                list.children(
                    registry
                        .records
                        .iter()
                        .filter(valid)
                        .skip(start)
                        .take(PAGE_SIZE)
                        .map(render_row),
                )
            } else {
                list.children(
                    ordered
                        .into_iter()
                        .skip(start)
                        .take(PAGE_SIZE)
                        .map(render_row),
                )
            };
        } else if registry.error.is_none() {
            let empty = registry.records.is_empty();
            let mut placeholder = column().items_start().gap_2().pt(px(Metrics::GRID_GUTTER));
            if registry.loading {
                placeholder = placeholder.child(skeleton_row(p));
            }
            placeholder = placeholder.child(typography(TypeRole::Label).text_color(p.text).child(
                if registry.loading {
                    "Loading servers"
                } else if empty {
                    "No servers yet"
                } else {
                    "No matching servers"
                },
            ));
            if !registry.loading {
                placeholder = if empty {
                    placeholder.child(
                        typography(TypeRole::Subhead)
                            .text_color(p.muted)
                            .child("Create one or import a Catalyst ZIP."),
                    )
                } else {
                    placeholder.child(
                        capsule("fleet-clear-search")
                            .label("Clear Search")
                            .on_click(cx.listener(|this, _, w, cx| {
                                this.search.update(cx, |state, cx| state.clean(w, cx));
                            })),
                    )
                };
            }
            list = list.child(placeholder);
        }
        column()
            .size_full()
            .min_h_0()
            .gap(px(Metrics::HEADER_GAP))
            .child(
                row()
                    .gap(px(Metrics::GRID_GUTTER))
                    .justify_between()
                    .flex_wrap()
                    .child(typography(TypeRole::Title).child("Servers"))
                    .child(
                        row()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                capsule("fleet-import")
                                    .label("Import ZIP")
                                    .loading(self.picking_archive)
                                    .on_click(
                                        cx.listener(|this, _, w, cx| this.begin_import(w, cx)),
                                    ),
                            )
                            .child(
                                capsule("fleet-create")
                                    .primary()
                                    .label("Create Server")
                                    .disabled(self.picking_archive)
                                    .on_click(
                                        cx.listener(|this, _, w, cx| this.begin_create(w, cx)),
                                    ),
                            ),
                    ),
            )
            .children(self.feedback.as_ref().map(|problem| {
                typography(TypeRole::Subhead)
                    .text_color(p.danger)
                    .child(problem.clone())
            }))
            .child(
                row()
                    .gap_2()
                    .justify_between()
                    .flex_wrap()
                    .child(
                        search_field(
                            &self.search,
                            "Search Servers by name, software, version or status",
                            p,
                        )
                        .w_full()
                        .max_w(px(330.)),
                    )
                    .child(self.sort_control(p, cx)),
            )
            .child(scroll(("fleet-records", self.page)).child(list))
            .when(pages > 1, |el| {
                el.child(
                    row()
                        .justify_end()
                        .gap_2()
                        .child(
                            capsule("fleet-previous")
                                .ghost()
                                .label("Previous")
                                .disabled(self.page == 0)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.page = this.page.saturating_sub(1);
                                    cx.notify();
                                })),
                        )
                        .child(
                            typography(TypeRole::Subhead)
                                .text_color(p.muted)
                                .child(format!("Page {} of {pages}", self.page + 1)),
                        )
                        .child(
                            capsule("fleet-next")
                                .ghost()
                                .label("Next")
                                .disabled(self.page + 1 == pages)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.page += 1;
                                    cx.notify();
                                })),
                        ),
                )
            })
    }
}
