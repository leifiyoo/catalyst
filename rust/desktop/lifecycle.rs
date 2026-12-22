use super::{design::capsule, tray::TrayExt, *};

impl Desktop {
    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        self.registry
            .update(cx, |view, cx| view.load(&self.service, false, cx));
    }

    pub(super) fn tick(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        let a = service::activity(cx);
        let registry = a.registry;
        let properties = a.properties;
        let status = self.service.event_revision("serverStatus");
        if (registry != self.registry_rev || status != self.status_rev)
            && !self.registry.read(cx).pending
        {
            self.registry_rev = registry;
            self.status_rev = status;
            self.reload(cx);
        }
        if let Some(server) = &self.server {
            if properties != self.properties_rev {
                self.properties_rev = properties;
                server.properties.update(cx, |p, cx| p.refresh(cx));
            }
            if self.page == Page::Server {
                server.overview.update(cx, |v, cx| v.poll(w, cx));
            }
            if server.tab == Tab::Settings {
                server.guards(cx);
            }
        }
        if self.page == Page::Dashboard
            && self
                .last_dashboard_stats
                .is_none_or(|last| last.elapsed() > Duration::from_secs(3))
        {
            self.last_dashboard_stats = Some(Instant::now());
            let ids: Vec<_> = self
                .registry
                .read(cx)
                .records
                .iter()
                .filter(|r| text(r, "status") == "Online")
                .map(|r| text(r, "id").to_owned())
                .collect();
            if ids.is_empty() {
                if !self.dashboard_stats.is_empty() {
                    self.dashboard_stats.clear();
                    cx.notify();
                }
            } else {
                let app = self.service.clone();
                let work = cx.background_spawn(async move {
                    ids.into_iter()
                        .filter_map(|id| {
                            app.call("getServerStats", &json!([id]))
                                .ok()
                                .map(|stats| (id, stats))
                        })
                        .collect()
                });
                self.dashboard_work = Some(cx.spawn(async move |this, cx| {
                    let stats = work.await;
                    let _ = this.update(cx, |this, cx| {
                        this.dashboard_stats = stats;
                        cx.notify();
                    });
                }));
            }
        }
        if self.next_backup <= Instant::now() {
            self.next_backup = Instant::now() + Duration::from_secs(900);
            run(
                self.service.clone(),
                "tickBackups",
                json!([]),
                w,
                cx,
                |_, _, _, _| {},
            );
        }
    }

    pub(super) fn synchronize(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(server) = &self.server {
            let record = self
                .registry
                .read(cx)
                .records
                .iter()
                .find(|r| text(r, "id") == server.id)
                .cloned();
            if let Some(record) = record {
                server
                    .properties
                    .update(cx, |view, cx| view.set_server(&record, cx));
                server
                    .admin
                    .update(cx, |view, cx| view.set_server(&record, cx));
                if let Some(analytics) = &server.analytics {
                    analytics.update(cx, |view, cx| view.set_server(&record, cx));
                }
                server
                    .overview
                    .update(cx, |view, cx| view.set_server(record, cx));
            } else if self.registry.read(cx).error.is_none() {
                self.server = None;
                if self.page == Page::Server {
                    self.set_page(Page::Servers, cx);
                }
            }
        }
        if self.page == Page::Analytics {
            self.ensure_analytics(w, cx);
        }
        cx.notify();
    }
}

impl Desktop {
    pub(super) fn persist(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let current = (self.theme.clone(), self.top, self.hide_addresses);
        if self.persist_in_flight || self.persisted == current {
            return;
        }
        self.persist_in_flight = true;
        run(
            self.service.clone(),
            "saveDesktopPreferences",
            json!([{"theme":current.0,"alwaysOnTop":current.1,"hideAddresses":current.2}]),
            w,
            cx,
            move |this, result, w, cx| {
                this.persist_in_flight = false;
                match result {
                    Ok(_) => {
                        this.persisted = current;
                        this.persist(w, cx);
                    }
                    Err(error) => this.closing_error = Some(error),
                }
            },
        );
    }

    pub(super) fn close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.closing || self.close_prompt {
            return;
        }
        if !self.ask_close {
            self.finish_close(false, w, cx);
            return;
        }
        self.close_prompt = true;
        let app = self.service.clone();
        let work = cx.background_spawn(async move { app.running_count() > 0 });
        cx.spawn_in(w, async move |this, cx| {
            let running = work.await;
            let _ = cx.update(|w, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.close_prompt = false;
                    this.finish_close(running && this.ask_close, w, cx);
                });
            });
        })
        .detach();
    }

    fn finish_close(&mut self, running: bool, w: &mut Window, cx: &mut Context<Self>) {
        let dirty = self.server.as_ref().is_some_and(|server| server.dirty(cx));
        if !(dirty || running) {
            self.shutdown(w, cx);
            return;
        }
        let this = cx.weak_entity();
        self.close_prompt = true;
        let description = match (dirty, running) {
            (true, true) => {
                "Unsaved edits will be discarded. Running servers will save their worlds and stop."
            }
            (true, false) => "Unsaved server edits will be discarded.",
            _ => "Running servers will save their worlds and stop. Public tunnels will close.",
        };
        w.open_tray(cx, move |dialog, _, _| {
            let escape = this.clone();
            let cancel = this.clone();
            let confirm = this.clone();
            dialog
                .title("Close Catalyst?")
                .overlay_closable(false)
                .on_close(move |_, _, cx| {
                    let _ = escape.update(cx, |this, _| this.close_prompt = false);
                })
                .child(description)
                .footer(
                    row()
                        .gap_4()
                        .child(
                            capsule("cancel-shutdown")
                                .secondary()
                                .flex_1()
                                .label("Cancel")
                                .on_click(move |_, w, cx| {
                                    w.close_dialog(cx);
                                    let _ = cancel.update(cx, |this, _| this.close_prompt = false);
                                }),
                        )
                        .child(
                            capsule("confirm-shutdown")
                                .danger()
                                .flex_1()
                                .label("Close Catalyst")
                                .on_click(move |_, w, cx| {
                                    w.close_dialog(cx);
                                    let _ = confirm.update(cx, |this, cx| {
                                        this.close_prompt = false;
                                        this.shutdown(w, cx);
                                    });
                                }),
                        ),
                )
        });
    }

    pub(super) fn shutdown(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.closing = true;
        cx.notify();
        let timer = cx.background_executor().clone();
        let app = self.service.clone();
        cx.spawn_in(w, async move |this, cx| {
            loop {
                let ready = cx
                    .update(|w, cx| {
                        if service::activity(cx).pending != 0 {
                            return false;
                        }
                        let _ = this.update(cx, |_, cx| {
                            run(
                                app.clone(),
                                "shutdown",
                                json!([]),
                                w,
                                cx,
                                |this, result, w, cx| match result {
                                    Ok(_) => w.remove_window(),
                                    Err(error) => {
                                        this.closing = false;
                                        this.closing_error = Some(error);
                                        cx.notify();
                                    }
                                },
                            )
                        });
                        true
                    })
                    .unwrap_or(true);
                if ready {
                    break;
                }
                timer.timer(Duration::from_millis(100)).await;
            }
        })
        .detach();
    }
}
