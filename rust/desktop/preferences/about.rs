use crate::desktop::tray::TrayExt;

use gpui_kit::{
    component::{
        Disableable,
        button::{Button, ButtonVariants},
    },
    prelude::FluentBuilder,
    *,
};
use serde_json::{Value, json};

use super::{
    Preferences, column, failure, group_card, group_title, muted, row, run, setting_row,
    settings_separator, text_action,
};
use crate::desktop::design::{Metrics, TypeRole, capsule, scroll, text, typography};

const PROJECT: &str = "https://github.com/leifiyoo/catalyst";
const RELEASES: &str = "https://github.com/leifiyoo/catalyst/releases";
const LICENSES: [(&str, &str, &str); 4] = [
    (
        "catalyst-license",
        "Catalyst",
        include_str!("../../../LICENSE"),
    ),
    (
        "sn-pro-license",
        "SN Pro",
        include_str!("../../../resources/fonts/SNPro-OFL.txt"),
    ),
    (
        "sans-code-license",
        "Google Sans Code",
        include_str!("../../../resources/fonts/GoogleSansCode-OFL.txt"),
    ),
    (
        "tabler-license",
        "Tabler Icons",
        include_str!("../../../resources/tabler/LICENSE"),
    ),
];

#[derive(Default)]
pub(super) struct About {
    pub(super) checked: bool,
    checking: bool,
    check_error: bool,
    opening: bool,
    link_error: bool,
    downloading: bool,
    download_error: bool,
    queued: bool,
    update: Option<Value>,
    notice: bool,
    /// "You're up to date" shows only after the user asked, until they leave the page.
    pub(super) confirmed: bool,
}

impl Preferences {
    pub(super) fn check_release(
        &mut self,
        startup: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.about.checking || self.about.downloading {
            return;
        }
        self.about.checked = true;
        self.about.checking = true;
        self.about.check_error = false;
        self.about.download_error = false;
        run(
            self.app.clone(),
            "checkForUpdates",
            json!([]),
            window,
            cx,
            move |this, result, _, cx| {
                let about = &mut this.about;
                about.checking = false;
                match result {
                    Ok(value) => {
                        about.confirmed = !startup;
                        let available = value["updateAvailable"].as_bool() == Some(true);
                        about.notice = available && !about.queued && (startup || about.notice);
                        about.update = Some(value);
                    }
                    _ => about.check_error = !startup,
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn queue_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.about.downloading = true;
        self.about.download_error = false;
        run(
            self.app.clone(),
            "queueAppUpdate",
            json!([]),
            window,
            cx,
            |this, result, window, cx| {
                this.about.downloading = false;
                match result {
                    Ok(value) if value["ready"] == true => {
                        this.about.queued = true;
                    }
                    Ok(_) => this.check_release(false, window, cx),
                    Err(_) => this.about.download_error = true,
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn update_action(&mut self, dismiss_notice: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.about.managed() {
            self.queue_update(window, cx);
        } else {
            self.open_release(dismiss_notice, window, cx);
        }
    }

    fn open_about_link(
        &mut self,
        url: &str,
        dismiss_notice: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.about.opening {
            return;
        }
        self.about.opening = true;
        self.about.link_error = false;
        run(
            self.app.clone(),
            "openExternal",
            json!([url]),
            window,
            cx,
            move |this, result, _, cx| {
                this.about.opening = false;
                this.about.link_error = result.is_err();
                if dismiss_notice && !this.about.link_error {
                    this.about.notice = false;
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn open_release(&mut self, dismiss_notice: bool, window: &mut Window, cx: &mut Context<Self>) {
        let url = self
            .about
            .update
            .as_ref()
            .map(|release| text(release, "releaseUrl"))
            .filter(|url| url.starts_with("https://github.com/leifiyoo/catalyst/releases/"))
            .unwrap_or(RELEASES)
            .to_owned();
        self.open_about_link(&url, dismiss_notice, window, cx);
    }

    pub fn update_notice(&self, cx: &App) -> Option<Div> {
        let release = self.about.update.as_ref().filter(|_| self.about.notice)?;
        let later = self.owner.clone();
        let open = self.owner.clone();
        Some(
            row()
                .w_full()
                .flex_wrap()
                .justify_between()
                .gap(px(Metrics::GRID_GUTTER))
                .px(px(Metrics::PAGE_INSET))
                .min_h(px(Metrics::ROW_PITCH))
                .child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(typography(TypeRole::Label).child("Update Available"))
                        .child(release_status(&self.about, release, cx))
                        .when(self.about.link_error, |body| {
                            body.child(failure(
                                "Couldn’t open the release page in your browser.",
                                cx,
                            ))
                        }),
                )
                .child(
                    row()
                        .gap(px(Metrics::TITLE_GAP))
                        .child(
                            text_action("update-later", "Later").on_click(move |_, _, cx| {
                                let _ = later.update(cx, |this, cx| {
                                    this.about.notice = false;
                                    cx.notify();
                                });
                            }),
                        )
                        .child(
                            text_action("startup-release", self.about.action_label())
                                .disabled(self.about.action_disabled())
                                .on_click(move |_, window, cx| {
                                    let _ = open.update(cx, |this, cx| {
                                        this.update_action(true, window, cx)
                                    });
                                }),
                        ),
                ),
        )
    }

    pub(super) fn about_page(&self, cx: &Context<Self>) -> Div {
        let available = self
            .about
            .update
            .as_ref()
            .filter(|update| update["updateAvailable"].as_bool() == Some(true));
        let check = Button::new("check-updates")
            .ghost()
            .rounded_full()
            .label("Check for updates")
            .loading(self.about.checking)
            .disabled(self.about.downloading || self.about.queued)
            .on_click(cx.listener(|this, _, window, cx| this.check_release(false, window, cx)));

        column()
            .gap(px(Metrics::PAGE_INSET))
            .child(
                group_card(cx)
                    .child(group_title("Catalyst", cx))
                    .child(
                        setting_row("Version", None, cx)
                            .child(muted(concat!("v", env!("CARGO_PKG_VERSION")), cx)),
                    )
                    .child(settings_separator(cx))
                    .child(
                        setting_row(
                            "Updates",
                            (self.about.confirmed
                                && !self.about.check_error
                                && !self.about.checking
                                && available.is_none()
                                && self.about.update.is_some())
                            .then_some("You're up to date."),
                            cx,
                        )
                        .child(check),
                    )
                    .when_some(available, |body, update| {
                        body.child(
                            column()
                                .gap(px(Metrics::GRID_GUTTER))
                                .pb(px(Metrics::GRID_GUTTER))
                                .child(release_details(update, &self.about, cx))
                                .child(
                                    row().justify_end().child(
                                        capsule("manual-release")
                                            .primary()
                                            .label(self.about.action_label())
                                            .disabled(self.about.action_disabled())
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.update_action(false, window, cx)
                                            })),
                                    ),
                                ),
                        )
                    })
                    .when(self.about.check_error, |body| {
                        body.child(failure(
                            "Couldn’t check for updates. Check your connection and try again.",
                            cx,
                        ))
                    })
                    .child(settings_separator(cx))
                    .children(
                        [
                            ("project-link", "GitHub", "Open", PROJECT),
                            ("releases-link", "Releases", "Open", RELEASES),
                        ]
                        .map(|(id, title, label, url)| {
                            setting_row(title, None, cx).child(
                                text_action(id, label)
                                    .disabled(self.about.opening)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_about_link(url, false, window, cx)
                                    })),
                            )
                        }),
                    )
                    .when(self.about.link_error, |body| {
                        body.child(failure("Couldn’t open the link in your browser.", cx))
                    }),
            )
            .child(
                group_card(cx).child(group_title("Licenses", cx)).children(
                    LICENSES
                        .into_iter()
                        .enumerate()
                        .map(|(index, (id, title, license))| {
                            column()
                                .child(
                                    setting_row(title, None, cx).child(
                                        text_action(id, "View")
                                            .accessibility_label(format!(
                                                "View License for {title}"
                                            ))
                                            .on_click(move |_, window, cx| {
                                                window.open_tray(cx, move |dialog, window, _| {
                                                    dialog.title(title).width(px(640.)).child(
                                                        scroll("license-text")
                                                            .max_h(
                                                                window.viewport_size().height
                                                                    * 0.53,
                                                            )
                                                            .child(
                                                                typography(TypeRole::Subhead)
                                                                    .child(license),
                                                            ),
                                                    )
                                                });
                                            }),
                                    ),
                                )
                                .when(index + 1 < LICENSES.len(), |body| {
                                    body.child(settings_separator(cx))
                                })
                        }),
                ),
            )
    }
}

impl About {
    fn managed(&self) -> bool {
        self.update
            .as_ref()
            .is_some_and(|update| update["managed"] == true)
    }

    fn action_label(&self) -> &'static str {
        if self.queued {
            "Update ready"
        } else if self.downloading {
            "Downloading update"
        } else if self.managed() {
            "Download update"
        } else {
            "Open release page"
        }
    }

    fn action_disabled(&self) -> bool {
        self.queued || self.downloading || self.checking || self.opening
    }
}

fn release_status(about: &About, release: &Value, cx: &App) -> Div {
    let summary = if about.queued {
        "Close Catalyst to install the update. Running servers will save their worlds first."
            .to_owned()
    } else {
        format!(
            "Catalyst {} is available (installed: {}).",
            text(release, "latestVersion"),
            text(release, "currentVersion")
        )
    };
    column()
        .gap_1()
        .child(muted(summary, cx))
        .when(about.download_error, |body| {
            body.child(failure(
                "Couldn’t download the update. Check your connection and try again.",
                cx,
            ))
        })
}

fn release_details(release: &Value, about: &About, cx: &App) -> Div {
    let notes = text(release, "releaseNotes");
    column()
        .gap(px(Metrics::TITLE_GAP))
        .child(release_status(about, release, cx))
        .when(!notes.is_empty(), |body| {
            body.child(typography(TypeRole::Subhead).child(notes.to_owned()))
        })
}
