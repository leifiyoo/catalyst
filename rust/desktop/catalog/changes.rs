use crate::desktop::tray::TrayExt;

use super::*;

impl Catalog {
    pub(super) fn mutate(
        &mut self,
        change: Change,
        project: Project,
        payload: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
        finish: impl FnOnce(Result<(), String>, &mut Window, &mut Context<Self>) + 'static,
    ) -> bool {
        let must_be_installed = !matches!(change, Change::Install);
        if !self.can_change() || self.installed(&project.id) != must_be_installed {
            return false;
        }
        let Some(server) = &self.server else {
            return false;
        };
        let args = json!([server.id, payload]);
        self.feedback = None;
        self.changing = Some((change, project.id.clone()));
        run(
            self.app.clone(),
            change.action(),
            args,
            window,
            cx,
            move |this, result, window, cx| {
                this.changing = None;
                let result = result.and_then(|data| {
                    if data["success"].as_bool() == Some(true) {
                        Ok(data)
                    } else {
                        Err(data["error"]
                            .as_str()
                            .unwrap_or("Modrinth did not confirm the change.")
                            .to_owned())
                    }
                });
                match result {
                    Ok(mut data) => {
                        let message = match change {
                            Change::Install => format!("Installed {}.", project.title),
                            Change::Update if data["updated"].as_bool() == Some(true) => {
                                format!("Updated {}.", project.title)
                            }
                            Change::Update => format!("{} is up to date.", project.title),
                            Change::Remove => format!("Removed {}.", project.title),
                        };
                        if let Some(entries) = &mut this.installs {
                            if matches!(change, Change::Remove) {
                                entries.retain(|entry| {
                                    text(entry, "projectId") != project.id.as_str()
                                });
                                this.selected_install = None;
                            } else if let Some(entry) =
                                data.get_mut("entry").filter(|entry| entry.is_object())
                            {
                                if let Some(previous) = entries
                                    .iter_mut()
                                    .find(|entry| text(entry, "projectId") == project.id.as_str())
                                {
                                    *previous = entry.take();
                                } else {
                                    entries.insert(0, entry.take());
                                }
                                // Installing keeps the user where they are; only an
                                // update from the installed list re-selects the entry.
                                if !matches!(change, Change::Install) {
                                    this.selected_install = Some(project.id);
                                    this.install_scroll.set_offset(point(px(0.), px(0.)));
                                }
                            }
                        }
                        this.feedback = Some(Ok(message));
                        finish(Ok(()), window, cx);
                        this.refresh_installs(window, cx);
                    }
                    Err(e) => {
                        let message = format!("Could not {} {}: {e}", change.verb(), project.title);
                        if !matches!(change, Change::Install) {
                            this.feedback = Some(Err(message.clone()));
                        }
                        finish(Err(message), window, cx);
                    }
                }
                cx.notify();
            },
        );
        cx.notify();
        true
    }

    pub(super) fn confirm_change(
        &mut self,
        id: &str,
        change: Change,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_change() {
            return;
        }
        let entry = self
            .entries()
            .iter()
            .find(|entry| text(entry, "projectId") == id);
        let (Some(entry), Some(server)) = (entry, &self.server) else {
            return;
        };
        let project = Project::new(entry);
        let (title, description, label, args) = match change {
            Change::Update => (
                "Update Project?",
                format!(
                    "Replace {} with a newer compatible build if one is available?",
                    project.title
                ),
                "Update",
                json!({
                    "projectId": project.id, "projectType": server.kind,
                    "loader": entry["loader"].as_str().unwrap_or(server.loader),
                    "gameVersion": entry["gameVersion"].as_str().unwrap_or(&server.version),
                }),
            ),
            Change::Remove => (
                "Remove Project?",
                format!(
                    "Remove {} and its installed file from this server?",
                    project.title
                ),
                "Remove",
                json!(project.id),
            ),
            Change::Install => return,
        };
        let view = cx.entity().downgrade();
        window.open_tray(cx, move |dialog, _, _| {
            let view = view.clone();
            let (project, args) = (project.clone(), args.clone());
            let confirm = capsule("confirm-modrinth-change").label(label);
            let confirm = if matches!(change, Change::Remove) {
                confirm.danger()
            } else {
                confirm.primary()
            };
            dialog.title(title).child(description.clone()).footer(
                row()
                    .justify_end()
                    .gap_2()
                    .child(
                        capsule("cancel-modrinth-change")
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(confirm.on_click(move |_, window, cx| {
                        let started = view
                            .update(cx, |this, cx| {
                                this.mutate(
                                    change,
                                    project.clone(),
                                    args.clone(),
                                    window,
                                    cx,
                                    |_, _, _| {},
                                )
                            })
                            .unwrap_or(false);
                        if started {
                            window.close_dialog(cx);
                        }
                    })),
            )
        });
    }
}
