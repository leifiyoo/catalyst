use super::*;

impl Admin {
    pub(in super::super) fn backups_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        if !self.backups.list_requested || self.backups.list_stale {
            self.refresh_backup_history(window, cx);
        }
        let b = &self.backups;
        let schedule_busy = b.saving || self.mutating();
        let schedule_dirty = b.dirty(cx);
        let p = Palette::of(cx);
        let mut schedule_rows = vec![list_row(
            "Automatic backups",
            Some(SharedString::from(if b.last_automatic.is_empty() {
                "Back up the server on a schedule".to_owned()
            } else {
                format!("Last run {}", timestamp(&b.last_automatic, "%b %e, %H:%M"))
            })),
            crate::desktop::toggle::Toggle::new("automatic-backups")
                .accessibility_label("Automatic backups")
                .checked(b.enabled)
                .disabled(schedule_busy)
                .on_change(cx.listener(|this, checked: &bool, _, cx| {
                    this.backups.enabled = *checked;
                    this.backups.schedule_feedback = Feedback::None;
                    cx.notify();
                })),
            cx,
        )];
        if b.enabled {
            schedule_rows.push(list_row(
                "Every",
                Some("Hours, from 1 to 168".into()),
                div().w(px(110.)).child(
                    naked_input(&b.hours, cx)
                        .aria_label("Backup interval in hours")
                        .disabled(schedule_busy),
                ),
                cx,
            ));
        }
        let schedule = column()
            .gap_3()
            .child(group("Schedule", schedule_rows, cx))
            .when(schedule_dirty || b.saving, |el| {
                el.child(
                    row().justify_end().child(
                        capsule("save-backup-schedule")
                            .primary()
                            .label(if b.saving {
                                "Saving…"
                            } else {
                                "Save schedule"
                            })
                            .disabled(schedule_busy || !schedule_dirty)
                            .on_click(cx.listener(|this, _, w, cx| this.save_schedule(w, cx))),
                    ),
                )
            })
            .children(b.schedule_feedback.view(cx));
        let archiving = b
            .progress
            .as_ref()
            .filter(|progress| text(progress, "stage") == "archiving");
        let working = b.working();
        let total: u64 = b.history.iter().map(|backup| backup.size).sum();
        let manual = row()
            .gap_4()
            .p(px(18.))
            .rounded(px(16.))
            .bg(p.panel)
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(typography(TypeRole::Headline).child(match b.history.len() {
                        0 => "No backups yet".to_owned(),
                        1 => "1 backup".to_owned(),
                        n => format!("{n} backups"),
                    }))
                    .child(muted(
                        if b.history.is_empty() {
                            "Snapshots of the whole server folder.".to_owned()
                        } else {
                            format!("{} in total", size(total))
                        },
                        cx,
                    )),
            )
            .child(
                capsule("new-backup")
                    .primary()
                    .label("Back up now")
                    .disabled(working || self.settings.deleting())
                    .on_click(cx.listener(|this, _, w, cx| this.new_backup_dialog(w, cx))),
            );
        let progress = working.then(|| {
            let label = match (
                b.operation,
                b.progress.as_ref().map(|progress| text(progress, "stage")),
            ) {
                (_, Some("archiving")) => archiving
                    .and_then(|data| {
                        data["processedFiles"]
                            .as_u64()
                            .zip(data["totalFiles"].as_u64())
                    })
                    .filter(|(_, total)| *total > 0)
                    .map_or_else(
                        || "Archiving files".into(),
                        |(done, total)| format!("Archiving {done} of {total} files"),
                    ),
                (_, Some("calculating")) => "Calculating size".into(),
                (_, Some("complete")) => "Finishing".into(),
                (Some(Operation::Restore), _) => "Restoring".into(),
                (Some(Operation::Delete), _) => "Deleting".into(),
                _ => "Preparing".into(),
            };
            let percent = archiving.and_then(|data| data["percent"].as_f64());
            column()
                .gap_2()
                .p(px(18.))
                .rounded(px(16.))
                .bg(p.panel)
                .child(
                    row()
                        .gap_3()
                        .justify_between()
                        .child(typography(TypeRole::RowTitle).child(label))
                        .child(
                            row()
                                .gap_3()
                                .children(percent.map(|value| muted(format!("{value:.0}%"), cx)))
                                .when(
                                    b.progress.is_some() || b.cancelling || b.cancel_pending,
                                    |el| {
                                        el.child(
                                            Button::new("cancel-backup")
                                                .ghost()
                                                .rounded_full()
                                                .label(if b.cancelling || b.cancel_pending {
                                                    "Cancelling…"
                                                } else {
                                                    "Cancel"
                                                })
                                                .disabled(b.cancelling || b.cancel_pending)
                                                .on_click(cx.listener(|this, _, w, cx| {
                                                    this.cancel_backup(w, cx)
                                                })),
                                        )
                                    },
                                ),
                        ),
                )
                .child(
                    Progress::new("backup-progress")
                        .loading(percent.is_none())
                        .value(percent.unwrap_or_default() as f32),
                )
        });
        let restore_block = self.restore_block();
        let rows = b
            .history
            .iter()
            .enumerate()
            .map(|(index, backup)| {
                let name = if backup.name.is_empty() {
                    &backup.filename
                } else {
                    &backup.name
                };
                let hint = format!(
                    "{} · {} · {}",
                    timestamp(&backup.created_at, "%b %e, %H:%M"),
                    size(backup.size),
                    match backup.kind {
                        Kind::Manual => "Manual",
                        Kind::Auto => "Automatic",
                    },
                );
                let restore = (backup.filename.clone(), name.clone());
                let delete = restore.clone();
                list_row(
                    name.clone(),
                    Some(hint.into()),
                    row()
                        .gap_2()
                        .child(
                            soft_capsule(("restore-backup", index), cx)
                                .label("Restore")
                                .disabled(
                                    working || self.settings.deleting() || restore_block.is_some(),
                                )
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.confirm_backup(
                                        Operation::Restore,
                                        restore.0.clone(),
                                        restore.1.clone(),
                                        w,
                                        cx,
                                    )
                                })),
                        )
                        .child(
                            Button::new(("delete-backup", index))
                                .ghost()
                                .rounded_full()
                                .icon(IconName::Delete)
                                .tooltip("Delete backup")
                                .disabled(working || self.settings.deleting())
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.confirm_backup(
                                        Operation::Delete,
                                        delete.0.clone(),
                                        delete.1.clone(),
                                        w,
                                        cx,
                                    )
                                })),
                        ),
                    cx,
                )
            })
            .collect::<Vec<_>>();
        let show_history = !rows.is_empty()
            || !matches!(b.list_feedback, Feedback::None)
            || (restore_block.is_some() && !b.history.is_empty() && !working);
        let history = column()
            .gap_2()
            .children(b.list_feedback.view(cx))
            .children(
                restore_block
                    .filter(|_| !b.history.is_empty() && !working)
                    .map(|message| muted(message, cx)),
            )
            .when(!rows.is_empty(), |el| el.child(group("History", rows, cx)));
        column()
            .gap(px(28.))
            .pb(px(Metrics::PAGE_INSET * 2.))
            .child(
                column()
                    .gap_3()
                    .child(manual)
                    .children(progress)
                    .children(b.operation_feedback.view(cx))
                    .children(b.status_feedback.view(cx)),
            )
            .when(show_history, |el| el.child(history))
            .child(schedule)
    }
}
