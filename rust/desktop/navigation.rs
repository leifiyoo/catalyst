use super::{tray::TrayExt, *};

impl Desktop {
    pub(super) fn set_page(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.page != page {
            let from = page_index(self.page);
            let to = page_index(page);
            let distance = if page == Page::Server || self.page == Page::Server {
                110.
            } else {
                design::Metrics::TAB_TRAVEL
            };
            self.transition.to(if page == Page::Server || to > from {
                distance
            } else {
                -distance
            });
        }
        self.page = page;
        // An old error must not follow the user around the app.
        self.closing_error = None;
        let (route, title, id) = match page {
            Page::Dashboard => ("/".into(), "Dashboard", None),
            Page::Servers => ("/servers".into(), "Servers", None),
            Page::Settings => ("/settings".into(), "Settings", None),
            Page::Analytics => (
                "/analytics".into(),
                "Analytics",
                self.standalone.as_ref().map(|(id, _)| id.as_str()),
            ),
            Page::Server => match &self.server {
                Some(server) => (
                    format!("/servers/{}", server.id),
                    TABS.iter()
                        .find(|(t, _)| *t == server.tab)
                        .map_or("Overview", |(_, label)| *label),
                    Some(server.id.as_str()),
                ),
                None => ("/servers".into(), "Servers", None),
            },
        };
        self.history.visit(history::Place {
            page,
            server: id.filter(|_| page == Page::Server).map(str::to_owned),
            tab: self
                .server
                .as_ref()
                .map_or(Tab::Overview, |server| server.tab),
        });
        self.assistant
            .update(cx, |view, cx| view.set_context(&route, title, id, cx));
        cx.notify();
    }

    /// The mouse's back and forward buttons. Back first closes an open plugin page,
    /// then walks the page history.
    pub(super) fn go(&mut self, back: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        if back
            && self.page == Page::Server
            && let Some(server) = &self.server
            && server.tab == Tab::Content
            && let Some(catalog) = &server.catalog
            && catalog.update(cx, |catalog, cx| catalog.close_detail(cx))
        {
            return;
        }
        let records = &self.registry.read(cx).records;
        self.history.skip(back, |place| {
            place
                .server
                .as_ref()
                .is_none_or(|id| records.iter().any(|record| text(record, "id") == id))
        });
        let Some(place) = self.history.peek(back).cloned() else {
            return;
        };
        if let Some(id) = place.server.clone() {
            self.open_server_to(&id, false, Some((back, place)), false, w, cx);
        } else {
            self.history.step(back);
            self.history.replaying = true;
            self.navigate(place.page, w, cx);
            self.history.replaying = false;
        }
    }

    pub(super) fn navigate(&mut self, page: Page, w: &mut Window, cx: &mut Context<Self>) {
        if self.closing || self.page == page {
            return;
        }
        if page == Page::Analytics {
            self.ensure_analytics(w, cx);
        }
        self.set_page(page, cx);
    }

    pub(super) fn open_server(
        &mut self,
        id: &str,
        start: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_server_to(id, start, None, false, w, cx);
    }

    fn open_server_to(
        &mut self,
        id: &str,
        start: bool,
        replay: Option<(bool, history::Place)>,
        discard: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.closing
            || replay
                .as_ref()
                .is_some_and(|(back, place)| self.history.peek(*back) != Some(place))
        {
            return;
        }
        if self
            .server
            .as_ref()
            .is_some_and(|s| s.id != id && s.mutating(cx))
        {
            self.closing_error = Some("Wait for the current server operation to finish.".into());
            cx.notify();
            return;
        }
        if !discard
            && let Some(server) = &self.server
            && server.id != id
            && server.dirty(cx)
        {
            let original = server.id.clone();
            let id = id.to_owned();
            let this = cx.weak_entity();
            confirm(
                w,
                cx,
                "Discard unsaved server changes?",
                "Save your edits before switching servers.",
                "Discard changes",
                move |w, cx| {
                    let _ = this.update(cx, |this, cx| {
                        if this
                            .server
                            .as_ref()
                            .is_some_and(|server| server.id == original)
                        {
                            this.open_server_to(&id, start, replay.clone(), true, w, cx);
                        }
                    });
                },
            );
            return;
        }
        if self.server.as_ref().is_none_or(|s| s.id != id) {
            let Some(record) = self
                .registry
                .read(cx)
                .records
                .iter()
                .find(|r| text(r, "id") == id)
                .cloned()
            else {
                return;
            };
            self.server_transition = Default::default();
            self.server = Some(Server::new(&self.service, &record, w, cx));
        } else if replay.is_none()
            && self.page != Page::Server
            && let Some(server) = &mut self.server
            && !server.admin.read(cx).mutating()
        {
            // Coming back to a server always starts on its overview.
            server.tab = Tab::Overview;
        }
        if let Some((back, place)) = replay {
            if !self.select_tab(place.tab, w, cx) {
                return;
            }
            self.history.step(back);
        }
        self.set_page(Page::Server, cx);
        if start && let Some(server) = &self.server {
            server.overview.update(cx, |view, cx| view.start(w, cx));
        }
    }

    pub(super) fn tab(&mut self, tab: Tab, w: &mut Window, cx: &mut Context<Self>) {
        if self.select_tab(tab, w, cx) {
            self.set_page(Page::Server, cx);
        }
    }

    fn select_tab(&mut self, tab: Tab, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(server) = &mut self.server else {
            return false;
        };
        if server.tab == tab {
            return true;
        }
        if server.admin.read(cx).mutating() && tab != Tab::Settings {
            return false;
        }
        self.server_transition
            .to(if (tab as usize) > (server.tab as usize) {
                design::Metrics::TAB_TRAVEL
            } else {
                -design::Metrics::TAB_TRAVEL
            });
        server.tab = tab;
        let record = server.overview.read(cx).record().clone();
        match tab {
            Tab::Content if server.catalog.is_none() => {
                server.catalog =
                    Some(cx.new(|cx| Catalog::new(self.service.clone(), &record, w, cx)))
            }
            Tab::Analytics if server.analytics.is_none() => {
                server.analytics =
                    Some(cx.new(|cx| Analytics::new(self.service.clone(), &record, w, cx)))
            }
            Tab::Settings => server.guards(cx),
            _ => {}
        }
        true
    }

    pub(super) fn ensure_analytics(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let records = &self.registry.read(cx).records;
        let record = self
            .standalone
            .as_ref()
            .and_then(|(id, _)| records.iter().find(|r| text(r, "id") == id))
            .or_else(|| records.iter().find(|r| text(r, "status") == "Online"))
            .or_else(|| records.first())
            .cloned();
        if let Some(record) = record {
            self.select_analytics(record, w, cx);
        } else {
            self.standalone = None;
        }
    }

    pub(super) fn select_analytics(
        &mut self,
        record: Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = text(&record, "id");
        if let Some((existing, view)) = &self.standalone
            && existing == id
        {
            view.update(cx, |view, cx| view.set_server(&record, cx));
            return;
        }
        self.standalone = Some((
            id.into(),
            cx.new(|cx| Analytics::new(self.service.clone(), &record, w, cx)),
        ));
        if self.page == Page::Analytics {
            self.set_page(Page::Analytics, cx);
        }
    }
}

fn page_index(page: Page) -> i8 {
    match page {
        Page::Dashboard => 0,
        Page::Servers | Page::Server => 1,
        Page::Analytics => 2,
        Page::Settings => 3,
    }
}

pub(super) fn confirm(
    w: &mut Window,
    cx: &mut App,
    title: &'static str,
    description: &'static str,
    label: &'static str,
    action: impl Fn(&mut Window, &mut App) + 'static,
) {
    let action = std::rc::Rc::new(action);
    w.open_tray(cx, move |dialog, _, _| {
        let action = action.clone();
        dialog.title(title).child(
            column().gap_4().child(description).child(
                row()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel-confirm")
                            .ghost()
                            .label("Cancel")
                            .on_click(|_, w, cx| w.close_dialog(cx)),
                    )
                    .child(
                        Button::new("confirm-action")
                            .danger()
                            .label(label)
                            .on_click(move |_, w, cx| {
                                w.close_dialog(cx);
                                action(w, cx);
                            }),
                    ),
            ),
        )
    });
}
