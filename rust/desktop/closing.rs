//! What the window shows from "Close Catalyst" until the last world is saved. Backups are
//! cancelled by then, so usually nothing is left and the window is gone after a moment.

use gpui_kit::{
    component::{Icon, Sizable, spinner::Spinner},
    prelude::FluentBuilder,
    *,
};
use serde_json::Value;

use super::{
    Desktop,
    design::{self, Palette, TypeRole, column, row, text, typography},
    motion, service,
};

/// Rows that fit the smallest window next to the heading.
const MAX_ROWS: usize = 5;

impl Desktop {
    pub(super) fn closing_screen(&self, cx: &App) -> Div {
        let p = Palette::of(cx);
        let records = &self.registry.read(cx).records;
        let servers: Vec<&Value> = records
            .iter()
            .filter(|record| {
                self.closing_servers
                    .iter()
                    .any(|id| id == text(record, "id"))
            })
            .collect();
        let more = servers.len().saturating_sub(MAX_ROWS);
        let list = (!servers.is_empty()).then(|| {
            column()
                .w_full()
                .px_4()
                .py(px(6.))
                .rounded(px(18.))
                .bg(p.panel)
                .children(
                    servers
                        .iter()
                        .take(MAX_ROWS)
                        .map(|record| server_row(record, p, cx)),
                )
                .when(more > 0, |list| {
                    list.child(
                        typography(TypeRole::Footnote)
                            .py_2()
                            .text_color(p.muted)
                            .child(format!("and {more} more")),
                    )
                })
        });
        let waiting = servers.iter().any(|record| active(text(record, "status")));
        let note = closing_note(waiting, &service::activity(cx).writes);
        let content = column()
            .w(px(400.))
            .max_w_full()
            .px_4()
            .items_center()
            .gap(px(24.))
            .child(img(super::assets::MARK).size(px(56.)))
            .child(
                column()
                    .items_center()
                    .gap(px(6.))
                    .child(typography(TypeRole::PageTitle).child("Closing Catalyst"))
                    .child(
                        typography(TypeRole::Subhead)
                            .text_color(p.muted)
                            .text_center()
                            .child(note),
                    ),
            )
            .map(|content| match list {
                Some(list) => content.child(list),
                None => content.child(Spinner::new().with_size(px(20.)).color(p.muted)),
            });
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(p.background)
            .flex()
            .items_center()
            .justify_center()
            .child(motion::rise("closing", 0, content))
    }
}

fn server_row(record: &Value, p: Palette, cx: &App) -> Div {
    let saving = active(text(record, "status"));
    row()
        .w_full()
        .h(px(56.))
        .gap_3()
        .child(design::server_icon(record, 32., cx))
        .child(
            typography(TypeRole::RowTitle)
                .flex_1()
                .min_w_0()
                .truncate()
                .child(text(record, "name").to_owned()),
        )
        .child(
            typography(TypeRole::Subhead)
                .flex_shrink_0()
                .text_color(p.muted)
                .child(if saving { "Saving world" } else { "Stopped" }),
        )
        .child(if saving {
            Spinner::new()
                .with_size(px(16.))
                .color(p.muted)
                .into_any_element()
        } else {
            Icon::new(gpui_kit::assets::IconName::Check)
                .size(px(16.))
                .text_color(p.positive)
                .into_any_element()
        })
}

pub(super) fn active(status: &str) -> bool {
    matches!(status, "Online" | "Starting" | "Stopping")
}

fn closing_note(saving: bool, writes: &[&str]) -> &'static str {
    if saving {
        "Saving your worlds. Large ones take a few minutes."
    } else if writes
        .iter()
        .any(|action| matches!(*action, "createServer" | "importServer"))
    {
        "A new server is still being set up."
    } else {
        "Just a moment."
    }
}

#[cfg(test)]
mod tests {
    use super::closing_note;

    #[::core::prelude::v1::test]
    fn the_closing_screen_says_what_it_waits_for() {
        assert!(closing_note(true, &["importServer"]).starts_with("Saving your worlds"));
        assert_eq!(
            closing_note(false, &["sendCommand", "importServer"]),
            "A new server is still being set up."
        );
        assert_eq!(closing_note(false, &["createBackup"]), "Just a moment.");
    }
}
