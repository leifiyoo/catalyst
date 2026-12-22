use super::{design::capsule, tray::TrayExt, *};

impl Desktop {
    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        self.registry
            .update(cx, |view, cx| view.load(&self.service, false, cx));
    }

    pub(super) fn tick(&mut self, w: &mut Window, cx: &mut Context<Self>) {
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
        if self.closing {
            // The closing screen lists what is still being saved.
            cx.notify();
            return;
        }
        self.hold_session(w, cx);
        if window::session_ending() {
            if self.dirty(cx) {
                self.close(w, cx);
            } else {
                self.shutdown(w, cx);
                return;
            }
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
        // Due backups are looked for every minute, because intervals can be as short as 6 minutes.
        if self.next_backup.is_some_and(|next| next <= Instant::now()) {
            self.next_backup = None;
            run(
                self.service.clone(),
                "tickBackups",
                json!([]),
                w,
                cx,
                |this, _, _, _| {
                    this.next_backup = Some(Instant::now() + Duration::from_secs(60));
                },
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
            } else if self.registry.read(cx).error.is_none() && !server.dirty(cx) {
                // Unsaved edits stay on screen, so their text can still be copied.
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
        // A prompt that is no longer on screen must not keep the window from closing.
        if self.closing || self.close_check || (self.close_prompt && w.has_active_dialog(cx)) {
            return;
        }
        self.close_check = true;
        let app = self.service.clone();
        let work =
            cx.background_spawn(async move { (app.running_count() > 0, app.lost_on_quit()) });
        cx.spawn_in(w, async move |this, cx| {
            let (running, lost) = work.await;
            let _ = cx.update(|w, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.close_check = false;
                    this.finish_close(running && this.ask_close, lost, w, cx);
                });
            });
        })
        .detach();
    }

    fn finish_close(
        &mut self,
        running: bool,
        lost: Option<&str>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(description) = close_warning(self.dirty(cx), running, lost) else {
            self.shutdown(w, cx);
            return;
        };
        let this = cx.weak_entity();
        self.close_prompt = true;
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
                .child(description.clone())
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

    fn dirty(&self, cx: &App) -> bool {
        self.server.as_ref().is_some_and(|server| server.dirty(cx))
    }

    /// Asks Windows to hold a sign-out or shutdown while it would lose something.
    fn hold_session(&mut self, w: &Window, cx: &App) {
        let records = &self.registry.read(cx).records;
        let reason = if records.iter().any(|record| active(text(record, "status"))) {
            Some("Catalyst is saving your Minecraft worlds.")
        } else if self.closing || !service::activity(cx).writes.is_empty() {
            Some("Catalyst is finishing a server operation.")
        } else if self.dirty(cx) {
            Some("Catalyst has unsaved server edits.")
        } else {
            None
        };
        if self.session_hold != reason {
            self.session_hold = reason;
            window::hold_session(w, reason);
        }
    }

    /// What the closing screen is waiting for.
    pub(super) fn closing_status(&self, cx: &App) -> String {
        let saving: Vec<_> = self
            .registry
            .read(cx)
            .records
            .iter()
            .filter(|record| active(text(record, "status")))
            .map(|record| text(record, "name"))
            .collect();
        closing_status(&saving, &service::activity(cx).writes)
    }

    pub(super) fn shutdown(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.hold_session(w, cx);
        // Dialogs sit above the closing screen, where they could still start new work.
        w.close_all_dialogs(cx);
        w.blur(cx);
        cx.notify();
        let timer = cx.background_executor().clone();
        let app = self.service.clone();
        // Servers stop right away: a long import or export must not delay saving worlds.
        let stopped = cx.background_spawn(async move { app.shutdown() });
        cx.spawn_in(w, async move |_, cx| {
            stopped.await;
            // Leaving now would cut off a file, import or backup that is still being written.
            while cx
                .update(|w, cx| {
                    let busy = !service::activity(cx).writes.is_empty();
                    if !busy {
                        w.remove_window();
                    }
                    busy
                })
                .unwrap_or(false)
            {
                timer.timer(Duration::from_millis(100)).await;
            }
        })
        .detach();
    }
}

/// What closing costs right now, or nothing if it can go ahead without asking.
fn close_warning(dirty: bool, running: bool, lost: Option<&str>) -> Option<String> {
    let mut parts = Vec::new();
    if dirty {
        parts.push("Unsaved server edits will be discarded.".to_owned());
    }
    if let Some(lost) = lost {
        parts.push(format!("The running {lost} will be cancelled."));
    }
    if running {
        parts.push("Running servers will save their worlds and stop.".to_owned());
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

fn active(status: &str) -> bool {
    matches!(status, "Online" | "Starting" | "Stopping")
}

fn closing_status(saving: &[&str], writes: &[&str]) -> String {
    let doing = |names: &[&str]| writes.iter().any(|action| names.contains(action));
    let backup = doing(&["createBackup", "restoreBackup", "tickBackups"]);
    if !saving.is_empty() {
        let mut names = saving[..saving.len().min(3)].join(", ");
        if saving.len() > 3 {
            names += &format!(" and {} more", saving.len() - 3);
        }
        let backup = if backup {
            " A backup has to finish too."
        } else {
            ""
        };
        return format!("Running servers are saving their worlds. Waiting for {names}.{backup}");
    }
    if backup {
        "Waiting for a backup or restore to finish."
    } else if doing(&["createServer", "importServer", "exportServer"]) {
        "Waiting for a server's files to be written."
    } else {
        "Finishing up."
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::{close_warning, closing_status};

    #[::core::prelude::v1::test]
    fn closing_warns_about_everything_that_is_lost() {
        assert_eq!(close_warning(false, false, None), None);
        assert_eq!(
            close_warning(true, true, Some("backup")).as_deref(),
            Some(
                "Unsaved server edits will be discarded. The running backup will be cancelled. Running servers will save their worlds and stop."
            )
        );
    }

    #[::core::prelude::v1::test]
    fn the_closing_screen_names_what_it_waits_for() {
        assert_eq!(
            closing_status(&["A", "B", "C", "D"], &["createBackup"]),
            "Running servers are saving their worlds. Waiting for A, B, C and 1 more. A backup has to finish too."
        );
        assert_eq!(
            closing_status(&[], &["sendCommand", "tickBackups"]),
            "Waiting for a backup or restore to finish."
        );
        assert_eq!(
            closing_status(&[], &["importServer"]),
            "Waiting for a server's files to be written."
        );
        assert_eq!(closing_status(&[], &[]), "Finishing up.");
    }
}
