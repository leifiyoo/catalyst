use super::*;

impl Admin {
    pub(in super::super) fn settings_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        if !self.settings.memory_limit.requested {
            self.check_memory(window, cx);
        }
        if !self.settings.disk.requested && !self.mutating() {
            self.refresh_disk(window, cx);
        }
        let s = &self.settings;
        let busy = self.mutating();
        let locked = s.saving || busy;
        let path = text(&self.server, "serverPath").to_owned();
        let created = text(&self.server, "createdAt");
        let disk = &s.disk;
        let limit = &s.memory_limit;
        let hint = |value: String| Some(SharedString::from(value));

        let has_icon = self.server["iconPath"]
            .as_str()
            .is_some_and(|path| !path.is_empty());
        let general = group(
            "General",
            vec![
                list_row(
                    "Icon",
                    hint("Also shown in Minecraft's server list".into()),
                    row()
                        .gap_2()
                        .child(crate::desktop::design::server_icon(&self.server, 36., cx))
                        .when(has_icon, |el| {
                            el.child(
                                soft_capsule("clear-icon", cx)
                                    .label("Remove")
                                    .disabled(locked || s.choosing_icon)
                                    .on_click(cx.listener(|this, _, w, cx| this.clear_icon(w, cx))),
                            )
                        })
                        .child(
                            soft_capsule("choose-icon", cx)
                                .label(if s.choosing_icon {
                                    "Choosing…"
                                } else {
                                    "Change"
                                })
                                .disabled(locked || s.choosing_icon)
                                .on_click(cx.listener(|this, _, w, cx| this.choose_icon(w, cx))),
                        ),
                    cx,
                ),
                list_row(
                    "Name",
                    None,
                    div().w(px(280.)).child(
                        naked_input(&s.name, cx)
                            .aria_label("Server name")
                            .disabled(locked),
                    ),
                    cx,
                ),
                list_row(
                    "Memory",
                    match (limit.loading, limit.value) {
                        (true, _) => hint("Checking system memory…".into()),
                        (_, Some(max)) => hint(format!("MB · up to {max}")),
                        _ => hint("MB".into()),
                    },
                    div().w(px(140.)).child(
                        naked_input(&s.memory, cx)
                            .aria_label("Allocated memory in MB")
                            .disabled(locked),
                    ),
                    cx,
                ),
                list_row(
                    "Java",
                    hint("Leave empty to pick one automatically".into()),
                    row()
                        .gap_2()
                        .child(
                            div().w(px(220.)).child(
                                naked_input(&s.java, cx)
                                    .aria_label("Java executable, blank picks one automatically")
                                    .disabled(locked || s.choosing_java),
                            ),
                        )
                        .child(
                            soft_capsule("choose-java", cx)
                                .label(if s.choosing_java {
                                    "Choosing…"
                                } else {
                                    "Browse"
                                })
                                .disabled(locked || s.choosing_java)
                                .on_click(cx.listener(|this, _, w, cx| this.choose_java(w, cx))),
                        ),
                    cx,
                ),
            ]
            .into_iter()
            .chain(
                (matches!(text(&self.server, "framework"), "Paper" | "Purpur")
                    || s.baseline.analytics)
                    .then(|| {
                        list_row(
                            "Analytics",
                            hint("Players, TPS and activity over time".into()),
                            crate::desktop::toggle::Toggle::new("enable-analytics")
                                .accessibility_label("Collect analytics")
                                .checked(s.analytics)
                                .disabled(locked)
                                .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                    this.settings.analytics = *checked;
                                    this.settings.config_feedback = Feedback::None;
                                    cx.notify();
                                })),
                            cx,
                        )
                    }),
            )
            .collect(),
            cx,
        );
        let dirty = s.dirty(cx);
        let save = row()
            .justify_end()
            .gap_3()
            .children(s.config_feedback.view(cx))
            .children(limit.feedback.view(cx))
            .when(matches!(limit.feedback, Feedback::Error(_)), |el| {
                el.child(
                    Button::new("retry-memory")
                        .ghost()
                        .rounded_full()
                        .label("Retry")
                        .on_click(cx.listener(|this, _, w, cx| this.check_memory(w, cx))),
                )
            })
            .child(
                capsule("save-server-settings")
                    .primary()
                    .label(if s.saving {
                        "Saving…"
                    } else {
                        "Save changes"
                    })
                    .disabled(locked || s.choosing_java || !dirty)
                    .on_click(cx.listener(|this, _, w, cx| this.save_config(w, cx))),
            );

        let mut info = vec![list_row(
            "Software",
            None,
            muted(
                format!(
                    "{} {}",
                    text(&self.server, "framework"),
                    text(&self.server, "version")
                ),
                cx,
            ),
            cx,
        )];
        if !created.is_empty() {
            info.push(list_row(
                "Created",
                None,
                muted(timestamp(created, "%b %e, %Y"), cx),
                cx,
            ));
        }
        info.push(list_row(
            "Disk usage",
            None,
            muted(
                if disk.loading {
                    "Calculating…".into()
                } else {
                    disk.value.map_or_else(|| "Unavailable".into(), size)
                },
                cx,
            ),
            cx,
        ));
        info.push(list_row(
            "Server folder",
            (!path.is_empty()).then(|| SharedString::from(path.clone())),
            row()
                .gap_2()
                .child(
                    soft_capsule("open-server-folder", cx)
                        .label("Open")
                        .disabled(s.opening_folder)
                        .on_click(cx.listener(|this, _, w, cx| this.open_folder(w, cx))),
                )
                .child(
                    soft_capsule("export-server", cx)
                        .label(match s.file_operation {
                            Some(FileOperation::ChooseExport) => "Choosing…",
                            Some(FileOperation::Export) => "Exporting…",
                            _ => "Export ZIP",
                        })
                        .disabled(
                            !self.stopped()
                                || busy
                                || s.file_operation()
                                || self.files_mutating
                                || self.backups.working(),
                        )
                        .tooltip(if !self.stopped() {
                            "Stop the server before exporting."
                        } else if self.files_mutating || self.backups.working() {
                            "Wait for the current operation to finish."
                        } else {
                            "Export as ZIP"
                        })
                        .on_click(cx.listener(|this, _, w, cx| this.choose_export(w, cx))),
                ),
            cx,
        ));
        let details = group("Server", info, cx);

        let guard = self.can_change_files().err();
        let danger = group(
            "Danger zone",
            vec![list_row(
                "Delete server",
                hint(
                    guard
                        .filter(|_| !s.deleting())
                        .map(|reason| reason.to_string())
                        .unwrap_or_else(|| "Removes its files, logs and backups for good.".into()),
                ),
                danger_capsule("review-delete-server", cx)
                    .label(if s.deleting() {
                        "Deleting…"
                    } else {
                        "Delete server"
                    })
                    .disabled(guard.is_some())
                    .on_click(cx.listener(|this, _, w, cx| this.confirm_delete_server(w, cx))),
                cx,
            )],
            cx,
        );
        column()
            .gap(px(28.))
            .pb(px(Metrics::PAGE_INSET * 2.))
            .child(column().gap_3().child(general).child(save))
            .child(
                column()
                    .gap_2()
                    .child(details)
                    .children(disk.feedback.view(cx))
                    .children(s.detail_feedback.view(cx))
                    .children(s.exported_path.as_ref().map(|path| muted(path.clone(), cx))),
            )
            .child(
                column()
                    .gap_2()
                    .child(danger)
                    .children(s.delete_feedback.view(cx)),
            )
    }
}
