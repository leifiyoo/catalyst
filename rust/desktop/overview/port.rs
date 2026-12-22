//! When a server can't start because its port is taken (usually by another running
//! server), offer to move it to the next port or one the user types, then start it.

use std::sync::LazyLock;

use gpui_kit::{
    component::{
        WindowExt,
        button::{Button, ButtonVariants},
        input::{Input, InputState},
    },
    *,
};
use regex::Regex;
use serde_json::{Value, json};

use super::Overview;
use crate::desktop::{
    design::{Palette, TypeRole, column, row, text, typography},
    run,
    tray::TrayExt,
};

/// The port named by the engine's "Port N is already in use" start error, if that's
/// what went wrong.
pub(super) fn taken_port(error: &str) -> Option<u16> {
    static TAKEN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"Port (\d+) is already in use").expect("valid pattern"));
    TAKEN.captures(error)?[1].parse().ok()
}

impl Overview {
    pub(super) fn offer_port(&mut self, taken: u16, window: &mut Window, cx: &mut Context<Self>) {
        let suggested = taken.saturating_add(1);
        let input = cx.new(|cx| InputState::new(window, cx).default_value(suggested.to_string()));
        let this = cx.weak_entity();
        window.open_tray(cx, move |dialog, _, cx| {
            let p = Palette::of(cx);
            let input = input.clone();
            let next = this.clone();
            let custom = this.clone();
            let field = input.clone();
            dialog.title(format!("Port {taken} is in use")).child(
                column()
                    .gap_4()
                    .child(typography(TypeRole::Subhead).text_color(p.muted).child(
                        "Another server or program already uses this port. Move this \
                                 server to a free port and start it?",
                    ))
                    .child(
                        row()
                            .gap_3()
                            .child(typography(TypeRole::RowTitle).child("Port"))
                            .child(
                                div()
                                    .w(px(120.))
                                    .child(Input::new(&input).aria_label("Port")),
                            ),
                    )
                    .child(
                        row()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("port-cancel")
                                    .ghost()
                                    .label("Cancel")
                                    .on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .child(
                                Button::new("port-next")
                                    .ghost()
                                    .label(format!("Use {suggested}"))
                                    .on_click(move |_, window, cx| {
                                        window.close_dialog(cx);
                                        let _ = next.update(cx, |this, cx| {
                                            this.move_port(suggested, window, cx)
                                        });
                                    }),
                            )
                            .child(
                                Button::new("port-custom")
                                    .primary()
                                    .label("Use and start")
                                    .on_click(move |_, window, cx| {
                                        let value = field.read(cx).value();
                                        let Some(port) = value
                                            .trim()
                                            .parse::<u16>()
                                            .ok()
                                            .filter(|port| *port >= 1024)
                                        else {
                                            return;
                                        };
                                        window.close_dialog(cx);
                                        let _ = custom.update(cx, |this, cx| {
                                            this.move_port(port, window, cx)
                                        });
                                    }),
                            ),
                    ),
            )
        });
    }

    /// Writes the new `server-port` into server.properties and starts the server.
    fn move_port(&mut self, port: u16, window: &mut Window, cx: &mut Context<Self>) {
        if self.working {
            return;
        }
        // Otherwise Start stays clickable and can launch the server on the old port.
        self.working = true;
        self.message = None;
        cx.notify();
        let id = self.id.clone();
        run(
            self.service.clone(),
            "getServerProperties",
            json!([id]),
            window,
            cx,
            move |this, result, window, cx| {
                let mut lines = match result {
                    Ok(Value::Array(lines)) => lines,
                    Ok(_) => Vec::new(),
                    Err(error) => {
                        this.working = false;
                        this.message = Some((true, error));
                        cx.notify();
                        return;
                    }
                };
                match lines
                    .iter_mut()
                    .find(|line| text(line, "key") == "server-port")
                {
                    Some(line) => line["value"] = json!(port.to_string()),
                    None => lines.push(json!({"key": "server-port", "value": port.to_string()})),
                }
                let id = this.id.clone();
                run(
                    this.service.clone(),
                    "saveServerProperties",
                    json!([id, lines]),
                    window,
                    cx,
                    |this, result, window, cx| {
                        this.working = false;
                        match result {
                            Ok(_) => {
                                this.mutate("startServerWithSharing", json!([this.id]), window, cx)
                            }
                            Err(error) => {
                                this.message = Some((true, error));
                                cx.notify();
                            }
                        }
                    },
                );
            },
        );
    }
}
