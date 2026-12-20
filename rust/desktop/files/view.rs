mod editor;

use gpui_kit::{
    component::{
        Disableable, Icon, IconName, Sizable, WindowExt,
        button::{Button, ButtonCustomVariant, ButtonVariants},
        input::Editor,
        menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
    },
    prelude::FluentBuilder as _,
    *,
};

use super::{
    EDIT_LIMIT, Entry, Files, OpenFile, Sort,
    dialogs::{Intent, Mutation},
    parent,
};
use crate::desktop::{
    admin::search_input,
    design::{Metrics, Palette, TypeRole, capsule, column, error, row, scroll, size, typography},
};

/// Height of one file row; denser than settings rows so more of a folder fits.
const ROW: f32 = 48.;

impl Render for Files {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.load_root || self.close_dialog.is_some() {
            cx.defer_in(window, |this, window, cx| {
                if let Some(id) = this.close_dialog.take() {
                    window.close_dialog_by_id(id, cx);
                }
                if std::mem::take(&mut this.load_root) {
                    this.clear_search(window, cx);
                    this.list(String::new(), window, cx);
                }
            });
        }
        let wide = window.viewport_size().width >= px(1120.);
        let compact = wide || window.viewport_size().width < px(900.);
        let explorer = self.render_explorer(wide, compact, cx);
        let editor = self.render_editor(wide, cx);
        let panels = if wide {
            row()
                .items_stretch()
                .gap(px(Metrics::PAGE_INSET))
                .flex_1()
                .min_h_0()
                .child(explorer.w(px(376.)).flex_shrink_0())
                .child(editor.flex_1().min_w_0())
        } else {
            column()
                .gap(px(Metrics::PAGE_INSET))
                .child(explorer)
                .child(editor)
        };
        column()
            .size_full()
            .min_h_0()
            .gap(px(Metrics::GRID_GUTTER))
            .child(if wide {
                panels.into_any_element()
            } else {
                scroll("files-scroll").child(panels).into_any_element()
            })
    }
}

impl Files {
    fn render_explorer(&self, wide: bool, compact: bool, cx: &mut Context<Self>) -> Div {
        let p = Palette::of(cx);
        let busy = self.listing || self.load_root;
        let ready = self.browse_ready();
        let up = Button::new("files-up")
            .ghost()
            .rounded_full()
            .size(px(32.))
            .icon(IconName::ChevronLeft)
            .accessibility_label("Up one folder")
            .tooltip("Up one folder")
            .disabled(!ready || self.dir.is_empty())
            .on_click(cx.listener(|this, _, window, cx| {
                if this.browse_ready() && !this.dir.is_empty() {
                    this.list(parent(&this.dir).to_owned(), window, cx);
                }
            }));
        let refresh = Button::new("files-refresh")
            .ghost()
            .rounded_full()
            .size(px(26.))
            .icon(
                Icon::new(IconName::RefreshCw)
                    .size_3p5()
                    .text_color(p.tertiary),
            )
            .accessibility_label("Refresh")
            .tooltip(if self.list_error.is_some() {
                "Retry"
            } else {
                "Refresh"
            })
            .disabled(!ready)
            .on_click(cx.listener(|this, _, window, cx| {
                if this.browse_ready() {
                    let path = this.list_error.as_ref().map_or(&this.dir, |(path, _)| path);
                    this.list(path.clone(), window, cx);
                }
            }));
        // The path reads like an address bar: every folder on the way is a step back.
        // Every step has the same size, so the bar doesn't jump while browsing.
        let crumb = |id: ElementId, label: SharedString, current: bool| {
            Button::new(id)
                .custom(
                    ButtonCustomVariant::new(cx)
                        .color(p.panel.opacity(0.))
                        .hover(p.hover)
                        .active(p.selected)
                        .foreground(if current { p.text } else { p.muted }),
                )
                .compact()
                .h(px(30.))
                .px_2()
                .rounded(px(8.))
                .disabled(!ready || current)
                .child(
                    typography(TypeRole::Subhead)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if current { p.text } else { p.muted })
                        .truncate()
                        .child(label),
                )
        };
        let mut breadcrumbs = row().gap(px(2.)).min_w_0().overflow_hidden().child(
            Button::new("files-root")
                .custom(
                    ButtonCustomVariant::new(cx)
                        .color(p.panel.opacity(0.))
                        .hover(p.hover)
                        .active(p.selected)
                        .foreground(p.muted),
                )
                .size(px(30.))
                .rounded(px(8.))
                .icon(IconName::Folder)
                .accessibility_label("Server folder")
                .tooltip("Server folder")
                .disabled(!ready || self.dir.is_empty())
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.browse_ready() {
                        this.list(String::new(), window, cx);
                    }
                })),
        );
        let mut end = 0;
        for (index, segment) in self.dir.split('/').filter(|s| !s.is_empty()).enumerate() {
            end += segment.len();
            let current = end == self.dir.len();
            let path = self.dir[..end].to_owned();
            breadcrumbs = breadcrumbs
                .child(
                    Icon::new(IconName::ChevronRight)
                        .text_color(p.tertiary)
                        .size_3(),
                )
                .child(
                    crumb(
                        ElementId::from(("files-crumb", index)),
                        segment.to_owned().into(),
                        current,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.browse_ready() {
                            this.list(path.clone(), window, cx);
                        }
                    })),
                );
            end += 1;
        }
        let mut header = row().gap_2().h(px(34.)).flex_shrink_0().child(
            div()
                .flex_1()
                .min_w_0()
                .child(row().child(self.sort_button(Sort::Name, "Name", cx))),
        );
        if compact {
            header = header
                .child(self.sort_button(Sort::Size, "Size", cx))
                .child(self.sort_button(Sort::Modified, "Modified", cx))
                .child(refresh);
        } else {
            header = header
                .child(
                    div()
                        .w(px(65.))
                        .child(self.sort_button(Sort::Size, "Size", cx)),
                )
                .child(
                    div()
                        .w(px(122.))
                        .child(self.sort_button(Sort::Modified, "Modified", cx)),
                )
                .child(row().w(px(32.)).justify_center().child(refresh));
        }
        let search = search_input(&self.search, cx)
            .aria_label("Search this folder")
            .h(px(32.));
        let table = column().min_h_0().flex_1().child(header);
        let table = if self.visible.is_empty() {
            let message = if busy || self.list_error.is_some() {
                None
            } else if !self.query.is_empty() {
                Some(format!(
                    "No items match “{}”.",
                    self.search.read(cx).value().trim()
                ))
            } else if self.dir.is_empty() {
                Some("No files yet. Start the server once to create them.".into())
            } else {
                Some("This folder is empty.".into())
            };
            table.children(message.map(|message| {
                typography(TypeRole::Subhead)
                    .py_4()
                    .text_color(p.muted)
                    .child(message)
            }))
        } else {
            let view = cx.weak_entity();
            let height = self.visible.len().min(8) as f32 * ROW;
            let list = uniform_list("files-list", self.visible.len(), move |range, _, cx| {
                let Some(view) = view.upgrade() else {
                    return Vec::new();
                };
                let this = view.read(cx);
                let p = Palette::of(cx);
                range
                    .filter_map(|index| this.visible.get(index))
                    .map(|&index| {
                        this.entry_row(&this.entries[index], compact, view.downgrade(), p, cx)
                    })
                    .collect()
            })
            .track_scroll(&self.scroll)
            .w_full()
            .min_h_0();
            table.child(if wide {
                list.flex_1()
            } else {
                list.h(px(height)).flex_shrink_0()
            })
        };
        column()
            .gap(px(Metrics::TITLE_GAP))
            .min_w_0()
            .min_h_0()
            .child(
                row()
                    .gap_2()
                    .h(px(44.))
                    .pl_1()
                    .pr_2()
                    .rounded(px(Metrics::FIELD_RADIUS))
                    .bg(p.panel)
                    .child(up)
                    .child(breadcrumbs.flex_1())
                    .child(div().w(px(if compact { 150. } else { 200. })).child(search)),
            )
            .when(busy, |el| {
                el.child(
                    typography(TypeRole::Subhead)
                        .text_color(p.muted)
                        .child("Loading…"),
                )
            })
            .children(
                self.list_error
                    .as_ref()
                    .map(|(_, message)| error(message.clone(), cx)),
            )
            .child(table)
    }

    fn sort_button(&self, sort: Sort, label: &'static str, cx: &Context<Self>) -> Button {
        let active = self.sort == sort;
        let caption = if active {
            SharedString::from(format!(
                "{label} {}",
                if self.descending { "↓" } else { "↑" }
            ))
        } else {
            label.into()
        };
        Button::new(("files-sort", sort as usize))
            .small()
            .compact()
            .ghost()
            .label(caption)
            .accessibility_label(if active {
                format!(
                    "Sort by {label}, {}",
                    if self.descending {
                        "descending"
                    } else {
                        "ascending"
                    }
                )
            } else {
                format!("Sort by {label}")
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.sort == sort {
                    this.descending = !this.descending;
                } else {
                    this.sort = sort;
                    this.descending = false;
                }
                this.sort_entries(true);
                cx.notify();
            }))
    }

    fn entry_row(
        &self,
        entry: &Entry,
        compact: bool,
        view: WeakEntity<Self>,
        p: Palette,
        cx: &App,
    ) -> AnyElement {
        let ready = self.browse_ready();
        let selected = self.editor.as_ref().is_some_and(|editor| {
            parent(&editor.path) == self.dir
                && editor.path.rsplit('/').next() == Some(entry.name.as_ref())
        });
        let name = entry.name.clone();
        let directory = entry.is_directory;
        let bytes = entry.size;
        let open = view.clone();
        let name_click = name.clone();
        let mut line = row()
            .id((ElementId::from("file-entry"), name.clone()))
            .w_full()
            .h(px(ROW))
            .gap_2()
            .px_1()
            .rounded(px(10.))
            .hover(|el| el.bg(p.hover))
            .when(selected, |el| el.bg(p.selected))
            .child(
                Button::new("open-file")
                    // The row paints hover and selection, so the button stays clear.
                    .custom(
                        ButtonCustomVariant::new(cx)
                            .color(p.panel.opacity(0.))
                            .hover(p.panel.opacity(0.))
                            .active(p.panel.opacity(0.))
                            .foreground(p.text),
                    )
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px_0()
                    .disabled(!ready)
                    .tooltip(name.clone())
                    .accessibility_label(name.clone())
                    .child(
                        row()
                            .w_full()
                            .min_w_0()
                            .gap(px(Metrics::TITLE_GAP))
                            .child(
                                row()
                                    .size(px(32.))
                                    .rounded(px(8.))
                                    .bg(if directory {
                                        p.accent.opacity(0.14)
                                    } else {
                                        p.panel
                                    })
                                    .justify_center()
                                    .flex_shrink_0()
                                    .child(
                                        Icon::new(if directory {
                                            IconName::Folder
                                        } else {
                                            IconName::File
                                        })
                                        .size_4()
                                        .text_color(if directory { p.accent } else { p.muted }),
                                    ),
                            )
                            .child(
                                column()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        typography(TypeRole::RowTitle)
                                            .truncate()
                                            .child(name.clone()),
                                    )
                                    .when(compact, |el| {
                                        el.child(
                                            typography(TypeRole::Footnote)
                                                .truncate()
                                                .text_color(p.muted)
                                                .child(format!(
                                                    "{} · {}",
                                                    entry_size(entry),
                                                    modified(entry)
                                                )),
                                        )
                                    }),
                            ),
                    )
                    .on_click(move |_, window, cx| {
                        let _ = open.update(cx, |this, cx| {
                            this.open(&name_click, directory, bytes, window, cx)
                        });
                    }),
            );
        if !compact {
            line = line
                .child(
                    typography(TypeRole::Subhead)
                        .w(px(65.))
                        .flex_shrink_0()
                        .truncate()
                        .text_color(p.muted)
                        .child(entry_size(entry)),
                )
                .child(
                    typography(TypeRole::Subhead)
                        .w(px(122.))
                        .flex_shrink_0()
                        .truncate()
                        .text_color(p.muted)
                        .child(modified(entry)),
                );
        }
        let actions = Button::new("file-actions")
            .ghost()
            .rounded_full()
            .size(px(32.))
            .icon(IconName::Ellipsis)
            .accessibility_label(format!("Actions for {name}"))
            .tooltip("More")
            .disabled(!ready)
            .flex_shrink_0();
        if ready {
            let dropdown_view = view.clone();
            let dropdown_name = name.clone();
            line.child(
                actions.dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                    file_menu(menu, &dropdown_view, &dropdown_name, directory, bytes)
                }),
            )
            .context_menu(move |menu, _, _| file_menu(menu, &view, &name, directory, bytes))
            .into_any_element()
        } else {
            line.child(actions).into_any_element()
        }
    }
}

fn file_menu(
    mut menu: PopupMenu,
    view: &WeakEntity<Files>,
    name: &SharedString,
    directory: bool,
    bytes: u64,
) -> PopupMenu {
    let open = view.clone();
    let open_name = name.clone();
    menu = menu.item(PopupMenuItem::new("Open").on_click(move |_, window, cx| {
        let name = open_name.clone();
        let _ = open.update(cx, |_, cx| {
            cx.defer_in(window, move |this, window, cx| {
                this.open(&name, directory, bytes, window, cx);
            })
        });
    }));
    for kind in Mutation::ALL {
        let name = name.clone();
        let view = view.clone();
        menu = menu.item(
            PopupMenuItem::new(kind.label()).on_click(move |_, window, cx| {
                let name = name.clone();
                let _ = view.update(cx, |_, cx| {
                    cx.defer_in(window, move |this, window, cx| {
                        if this.browse_ready() {
                            this.open_dialog(
                                Intent::Mutate {
                                    kind,
                                    name,
                                    folder: directory,
                                },
                                window,
                                cx,
                            );
                        }
                    })
                });
            }),
        );
    }
    menu
}

fn entry_size(entry: &Entry) -> String {
    if entry.is_directory {
        "Folder".into()
    } else {
        size(entry.size)
    }
}

fn modified(entry: &Entry) -> String {
    entry
        .modified_at
        .get(..16)
        .unwrap_or(&entry.modified_at)
        .replace('T', " ")
}
