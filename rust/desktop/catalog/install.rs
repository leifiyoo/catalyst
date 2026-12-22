use crate::desktop::tray::TrayExt;

use std::sync::Arc;

use gpui_kit::{
    component::{
        Disableable, IndexPath, WindowExt,
        button::{Button, ButtonVariants},
        dialog::DialogId,
        searchable_list::{SearchableListItem, SearchableVec},
        select::{Select, SelectEvent, SelectState},
    },
    prelude::FluentBuilder as _,
    *,
};
use serde_json::{Value, json};

use super::{Backend, Catalog, Change, Project, Server, avatar, rows, run, text};
use crate::desktop::design::{
    Metrics, Palette, TypeRole, capsule, column, error, row, scroll, size, soft_capsule, typography,
};

#[derive(Clone)]
struct BuildOption {
    index: usize,
    label: SharedString,
    name: SharedString,
}

impl SearchableListItem for BuildOption {
    type Value = usize;

    fn title(&self) -> SharedString {
        self.label.clone()
    }
    fn value(&self) -> &usize {
        &self.index
    }

    fn matches(&self, query: &str) -> bool {
        let query = query.to_lowercase();
        self.label.to_lowercase().contains(&query) || self.name.to_lowercase().contains(&query)
    }
}

type BuildSelect = Entity<SelectState<SearchableVec<BuildOption>>>;

struct Builds {
    entries: Vec<Value>,
    select: Option<BuildSelect>,
}

struct Installer {
    app: Arc<Backend>,
    catalog: WeakEntity<Catalog>,
    dialog: Option<DialogId>,
    server: Server,
    project: Project,
    builds: Option<Result<Builds, String>>,
    installing: bool,
    failure: Option<String>,
    /// Whether the version picker is open; the recommended build is preselected.
    picking: bool,
}

impl Catalog {
    pub(super) fn open_installer(
        &mut self,
        project: Project,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_change() || self.installed(&project.id) {
            return;
        }
        let Some(server) = self.server.clone() else {
            return;
        };
        let app = self.app.clone();
        let catalog = cx.entity().downgrade();
        let content = cx.new(|cx| {
            let mut view = Installer {
                app,
                catalog,
                dialog: None,
                server,
                project,
                builds: None,
                installing: false,
                failure: None,
                picking: false,
            };
            view.load(window, cx);
            view
        });
        let view = content.clone();
        let dialog = window.open_tray(cx, move |dialog, _, _| {
            let cancel = view.clone();
            dialog
                .width(px(480.))
                .close_button(false)
                .overlay_closable(false)
                .on_cancel(move |_, _, cx| !cancel.read(cx).installing)
                // Enter would close the dialog mid-install and hide a failure.
                .on_ok(|_, _, _| false)
                .child(view.clone())
        });
        content.update(cx, |this, _| this.dialog = Some(dialog));
    }
}

impl Installer {
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.builds = None;
        self.failure = None;
        let args = json!([self.project.id, self.server.loader, self.server.version]);
        run(
            self.app.clone(),
            "listModrinthVersions",
            args,
            window,
            cx,
            |this, result, window, cx| {
                this.builds = Some(match result {
                    Ok(Value::Array(entries)) => Ok(Builds::new(entries, &this.server, window, cx)),
                    Ok(_) => Err("Modrinth returned an invalid builds list.".into()),
                    Err(error) => Err(error),
                });
                cx.notify();
            },
        );
        cx.notify();
    }

    fn install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.installing {
            return;
        }
        let Some(Ok(builds)) = &self.builds else {
            return;
        };
        let Some(version) = builds.selected(cx) else {
            return;
        };
        let Some(id) = version["id"].as_str() else {
            return;
        };
        let project = self.project.clone();
        let payload = json!({
            "projectId": project.id, "projectType": self.server.kind, "loader": self.server.loader,
            "gameVersion": self.server.version, "versionId": id, "title": project.title,
            "slug": project.slug, "iconUrl": project.icon,
        });
        let installer = cx.entity().downgrade();
        self.failure = None;
        self.installing = self
            .catalog
            .update(cx, |catalog, cx| {
                catalog.mutate(
                    Change::Install,
                    project,
                    payload,
                    window,
                    cx,
                    move |result, window, cx| {
                        let _ = installer.update(cx, move |this, cx| {
                            this.installing = false;
                            match result {
                                Ok(()) => this.close(window, cx),
                                Err(error) => this.failure = Some(error),
                            }
                            cx.notify();
                        });
                    },
                )
            })
            .unwrap_or(false);
        if !self.installing {
            self.failure = Some("Installed projects changed. Close this dialog and refresh the list before trying again.".into());
        }
        cx.notify();
    }

    fn close(&self, window: &mut Window, cx: &mut App) {
        if let Some(dialog) = self.dialog {
            window.close_dialog_by_id(dialog, cx);
        }
    }
}

impl Builds {
    fn new(
        entries: Vec<Value>,
        server: &Server,
        window: &mut Window,
        cx: &mut Context<Installer>,
    ) -> Self {
        let recommended = entries
            .iter()
            .position(|v| compatible(v, server) && text(v, "versionType") == "release");
        let default = recommended
            .or_else(|| entries.iter().position(|v| compatible(v, server)))
            .or_else(|| {
                entries
                    .iter()
                    .position(|v| text(v, "versionType") == "release")
            });
        let select = (!entries.is_empty()).then(|| {
            let options = entries
                .iter()
                .enumerate()
                .map(|(index, version)| BuildOption {
                    index,
                    label: build_label(version, Some(index) == recommended).into(),
                    name: text(version, "name").to_owned().into(),
                })
                .collect::<Vec<_>>();
            let select = cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(options),
                    Some(IndexPath::new(default.unwrap_or(0))),
                    window,
                    cx,
                )
                .searchable(true)
            });
            cx.subscribe(
                &select,
                |_, _, _: &SelectEvent<SearchableVec<BuildOption>>, cx| cx.notify(),
            )
            .detach();
            select
        });
        Self { entries, select }
    }

    fn selected(&self, cx: &App) -> Option<&Value> {
        self.select
            .as_ref()?
            .read(cx)
            .selected_value()
            .and_then(|index| self.entries.get(*index))
    }
}

impl Render for Installer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let mut body = column().gap(px(Metrics::GRID_GUTTER)).w_full().child(
            row().gap_3().child(avatar(&self.project, 44., cx)).child(
                column()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        typography(TypeRole::Headline)
                            .truncate()
                            .child(self.project.title.clone()),
                    )
                    .child(
                        typography(TypeRole::Footnote)
                            .text_color(p.muted)
                            .child(format!(
                                "For {} {}",
                                self.server.framework, self.server.version,
                            )),
                    ),
            ),
        );
        let mut selection = None;
        match &self.builds {
            None => {
                body = body.child(
                    div()
                        .h(px(64.))
                        .rounded(px(14.))
                        .bg(p.background)
                        .flex()
                        .items_center()
                        .px_4()
                        .child(
                            typography(TypeRole::Subhead)
                                .text_color(p.muted)
                                .child("Finding the right version…"),
                        ),
                )
            }
            Some(Err(message)) => {
                body = body
                    .child(error(format!("Couldn't load versions: {message}"), cx))
                    .child(
                        row().child(
                            soft_capsule("retry-modrinth-builds", cx)
                                .label("Retry")
                                .on_click(cx.listener(|this, _, window, cx| this.load(window, cx))),
                        ),
                    )
            }
            Some(Ok(builds)) => {
                if let (Some(select), Some(version)) = (&builds.select, builds.selected(cx)) {
                    let compatible = compatible(version, &self.server);
                    selection = version["id"].as_str().map(|_| compatible);
                    let channel = match text(version, "versionType") {
                        "release" => ("Stable", p.muted),
                        "beta" => ("Beta", p.warning),
                        "alpha" => ("Alpha", p.warning),
                        _ => ("Build", p.muted),
                    };
                    let picking = self.picking;
                    body = body.child(
                        column()
                            .gap_3()
                            .p(px(14.))
                            .rounded(px(14.))
                            .bg(p.background)
                            .child(
                                row()
                                    .gap_2()
                                    .child(
                                        typography(TypeRole::RowTitle)
                                            .truncate()
                                            .child(text(version, "versionNumber").to_owned()),
                                    )
                                    .child(
                                        typography(TypeRole::Footnote)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .px(px(8.))
                                            .py(px(1.))
                                            .rounded_full()
                                            .bg(channel.1.opacity(0.14))
                                            .text_color(channel.1)
                                            .child(channel.0),
                                    )
                                    .child(div().flex_1())
                                    .children(version["fileSize"].as_u64().map(|bytes| {
                                        typography(TypeRole::Footnote)
                                            .text_color(p.muted)
                                            .child(size(bytes))
                                    }))
                                    .child(
                                        Button::new("modrinth-pick-build")
                                            .ghost()
                                            .rounded_full()
                                            .compact()
                                            .label(if picking { "Done" } else { "Change" })
                                            .disabled(self.installing)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.picking = !this.picking;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .when(picking, |el| {
                                el.child(
                                    Select::new(select)
                                        .id("modrinth-build")
                                        .accessibility_label("Version")
                                        .search_placeholder("Search versions")
                                        .disabled(self.installing),
                                )
                            }),
                    );
                    if !compatible {
                        body = body.child(error(
                            format!(
                                "This version isn't listed for {} {} and may not work.",
                                self.server.loader, self.server.version,
                            ),
                            cx,
                        ));
                    }
                } else {
                    body = body.child(typography(TypeRole::Subhead).text_color(p.muted).child(
                        format!(
                            "No version works with {} {} yet.",
                            self.server.framework, self.server.version
                        ),
                    ));
                }
            }
        }
        let body = body.when_some(self.failure.as_ref(), |el, message| {
            el.child(error(message.clone(), cx))
        });
        column()
            .gap(px(20.))
            .w_full()
            .child(
                scroll("modrinth-install-build-details")
                    .flex_none()
                    .max_h((window.viewport_size().height - px(180.)).max(px(100.)))
                    .child(body),
            )
            .child(
                row()
                    .justify_end()
                    .gap_2()
                    .child(
                        capsule("cancel-modrinth-install")
                            .label("Cancel")
                            .disabled(self.installing)
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                    )
                    .when_some(selection, |el, compatible| {
                        el.child(
                            capsule("install-modrinth-build")
                                .label(if self.installing {
                                    "Installing…"
                                } else if compatible {
                                    "Install"
                                } else {
                                    "Install anyway"
                                })
                                .primary()
                                .loading(self.installing)
                                .disabled(self.installing)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.install(window, cx)),
                                ),
                        )
                    }),
            )
    }
}

fn compatible(version: &Value, server: &Server) -> bool {
    rows(&version["gameVersions"])
        .iter()
        .any(|game| game.as_str() == Some(server.version.as_str()))
        && rows(&version["loaders"])
            .iter()
            .any(|loader| loader.as_str() == Some(server.loader))
}

fn build_label(version: &Value, recommended: bool) -> String {
    let channel = match text(version, "versionType") {
        "release" => "Stable",
        "beta" => "Beta",
        "alpha" => "Alpha",
        _ => "Build",
    };
    if recommended {
        format!(
            "{} · {channel} · Recommended",
            text(version, "versionNumber")
        )
    } else {
        format!("{} · {channel}", text(version, "versionNumber"))
    }
}
