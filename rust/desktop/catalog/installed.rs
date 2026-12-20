use super::*;

impl Catalog {
    /// Only what was downloaded through Catalyst, each with update and remove beside it.
    pub(super) fn installed_view(&self, cx: &Context<Self>) -> Div {
        let p = Palette::of(cx);
        let entries = self.entries();
        let body = column().gap_1();
        if self.installs.is_some()
            && entries.is_empty()
            && !self.checking_installs
            && self.installed_error.is_none()
        {
            return body.child(
                column()
                    .items_center()
                    .gap_2()
                    .py(px(48.))
                    .child(typography(TypeRole::Label).child("Nothing installed yet"))
                    .child(
                        typography(TypeRole::Subhead)
                            .text_color(p.muted)
                            .child("Plugins and mods you install show up here."),
                    )
                    .child(
                        div().pt_2().child(
                            soft_capsule("explore-from-empty", cx)
                                .label("Explore")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_installed = false;
                                    cx.notify();
                                })),
                        ),
                    ),
            );
        }
        let selected = self
            .selected_install
            .as_deref()
            .and_then(|id| entries.iter().position(|v| text(v, "projectId") == id));
        let ordered = selected
            .into_iter()
            .chain((0..entries.len()).filter(|index| Some(*index) != selected));
        body.children(ordered.enumerate().map(|(position, index)| {
            let entry = &entries[index];
            let project = Project::new(entry);
            let file = text(entry, "fileName").to_owned();
            let actions = if let Some((change, _)) =
                self.changing.as_ref().filter(|(_, id)| id == &project.id)
            {
                typography(TypeRole::Footnote)
                    .text_color(p.muted)
                    .child(change.busy())
                    .into_any_element()
            } else {
                let update = project.id.clone();
                let remove = project.id.clone();
                row()
                    .gap_1()
                    .child(
                        Button::new((ElementId::from("update-installed-project"), update.clone()))
                            .ghost()
                            .rounded_full()
                            .icon(IconName::RefreshCw)
                            .tooltip("Check for update")
                            .accessibility_label(format!("Update {}", project.title))
                            .disabled(!self.can_change())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.confirm_change(&update, Change::Update, window, cx)
                            })),
                    )
                    .child(
                        Button::new((ElementId::from("remove-installed-project"), remove.clone()))
                            .ghost()
                            .rounded_full()
                            .icon(IconName::Delete)
                            .tooltip("Remove")
                            .accessibility_label(format!("Remove {}", project.title))
                            .disabled(!self.can_change())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.confirm_change(&remove, Change::Remove, window, cx)
                            })),
                    )
                    .into_any_element()
            };
            self.project_row(position, &project, file, actions, cx)
        }))
    }
}
