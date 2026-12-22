use super::*;

impl Properties {
    pub(super) fn properties_dirty(&self, cx: &gpui_kit::App) -> bool {
        self.rows
            .as_ref()
            .is_some_and(|rows| rows.iter().any(|prop| prop.edited(cx)))
    }

    pub(super) fn load_properties(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading || self.saving {
            return;
        }
        self.loading = true;
        self.refresh_pending = false;
        let generation = self.generation;
        run(
            self.app.clone(),
            "getServerProperties",
            json!([self.id]),
            window,
            cx,
            move |this, result, window, cx| {
                if this.generation != generation {
                    return;
                }
                this.loading = false;
                match result.and_then(decode::<Vec<Line>>) {
                    Ok(lines) => {
                        if this.load_failed {
                            this.feedback = Feedback::None;
                        }
                        this.load_failed = false;
                        this.adopt(lines, window, cx);
                    }
                    Err(message) => {
                        this.load_failed = true;
                        this.feedback = Feedback::fail("load properties", message);
                    }
                }
            },
        );
        cx.notify();
    }

    /// Shows the file's current lines with the unsaved edits on top. Returns whether an
    /// edited property was also changed on disk since it was last read.
    fn adopt(&mut self, lines: Vec<Line>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // Rebuilding the rows would take the focus out of the field being edited.
        if self
            .rows
            .as_ref()
            .is_some_and(|rows| unchanged(rows, &lines))
        {
            return false;
        }
        let mut occurrences = HashMap::new();
        let drafts: Vec<_> = self
            .rows
            .take()
            .into_iter()
            .flatten()
            .filter_map(|prop| {
                if prop.line.comment.is_some() {
                    return None;
                }
                let occurrence = occurrences.entry(prop.line.key.clone()).or_insert(0);
                *occurrence += 1;
                prop.edited(cx).then(|| {
                    (
                        prop.line.key.clone(),
                        *occurrence,
                        prop.saved.clone(),
                        prop.value(cx).into_owned(),
                    )
                })
            })
            .collect();
        let edited = !drafts.is_empty();
        let (rows, conflicts) = merge(lines, drafts);
        self.conflicts = conflicts || (self.conflicts && edited);
        self.rows = Some(
            rows.into_iter()
                .map(|(line, saved)| Self::property(line, saved, window, cx))
                .collect(),
        );
        conflicts
    }

    pub(super) fn property(
        line: Line,
        saved: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Property {
        let choices = Kind::choices(&line.key);
        let input = (line.comment.is_none()
            && !matches!(line.value.as_str(), "true" | "false")
            && !choices.contains(&line.value.as_str()))
        .then(|| {
            let input = cx.new(|cx| InputState::new(window, cx).default_value(line.value.clone()));
            cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    if !this.load_failed {
                        this.feedback = Feedback::None;
                    }
                    cx.notify();
                }
            })
            .detach();
            input
        });
        Property { line, saved, input }
    }

    pub(super) fn save_properties(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading || self.saving || self.refresh_pending || self.load_failed {
            return;
        }
        let Some(rows) = &self.rows else {
            return;
        };
        for prop in rows {
            let value = prop.value(cx);
            if prop.edited(cx)
                && (value.contains(['\n', '\r'])
                    || (Kind::integer(&prop.line.key) && value.parse::<i64>().is_err()))
            {
                self.feedback = Feedback::Error(format!(
                    "Enter {} for {}.",
                    if Kind::integer(&prop.line.key) {
                        "a whole number"
                    } else {
                        "a single line"
                    },
                    prop.line.key
                ));
                cx.notify();
                return;
            }
        }
        self.saving = true;
        self.feedback = Feedback::None;
        let generation = self.generation;
        // Saving writes the whole file, and the server or another editor may have changed
        // it since it was read. Pick up those changes first; stop if they touch an edit.
        run(
            self.app.clone(),
            "getServerProperties",
            json!([self.id]),
            window,
            cx,
            move |this, result, window, cx| {
                if this.generation != generation {
                    return;
                }
                match result.and_then(decode::<Vec<Line>>) {
                    Ok(lines) => {
                        if this.adopt(lines, window, cx) {
                            this.saving = false;
                        } else {
                            this.write_properties(window, cx);
                        }
                    }
                    Err(message) => {
                        this.saving = false;
                        this.feedback = Feedback::fail("save properties", message);
                    }
                }
            },
        );
        cx.notify();
    }

    fn write_properties(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lines: Vec<_> = self
            .rows
            .iter()
            .flatten()
            .map(|prop| Line {
                key: prop.line.key.clone(),
                value: prop.value(cx).into_owned(),
                comment: prop.line.comment.clone(),
            })
            .collect();
        let generation = self.generation;
        run(
            self.app.clone(),
            "saveServerProperties",
            json!([self.id, lines]),
            window,
            cx,
            move |this, result, _, cx| {
                if this.generation != generation {
                    return;
                }
                this.saving = false;
                match result {
                    Ok(_) => {
                        if let Some(rows) = &mut this.rows {
                            for (row, line) in rows.iter_mut().zip(lines) {
                                if line.comment.is_none() {
                                    row.saved = Some(line.value);
                                }
                            }
                        }
                        this.conflicts = false;
                        this.feedback = Feedback::Saved(if this.online {
                            "Properties saved. Restart the server to apply changes."
                        } else {
                            "Properties saved. Changes apply on the next start."
                        });
                    }
                    Err(message) => this.feedback = Feedback::fail("save properties", message),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    pub(super) fn discard_properties(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rows) = self.rows.take() else {
            return;
        };
        self.rows = Some(
            rows.into_iter()
                .filter_map(|mut row| {
                    if row.line.comment.is_some() {
                        return Some(row);
                    }
                    row.line.value = row.saved.as_ref()?.clone();
                    Some(Self::property(row.line, row.saved, window, cx))
                })
                .collect(),
        );
        self.conflicts = false;
        if !self.load_failed {
            self.feedback = Feedback::None;
        }
        cx.notify();
    }
}
