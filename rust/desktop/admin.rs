use crate::desktop::tray::TrayExt;

mod backups;
mod properties;
mod settings;

pub use properties::Properties;

use std::sync::Arc;

use catalyst::App;
use gpui_kit::component::{
    WindowExt,
    button::{Button, ButtonVariants},
    input::{Input, InputState},
};
use gpui_kit::*;
use serde_json::Value;

use super::{
    design::{Metrics, Palette, TypeRole, capsule, column, error, row, scroll, text, typography},
    run,
    segmented::segmented,
};
use backups::Backups;
use settings::Settings;

#[derive(Default)]
enum Feedback {
    #[default]
    None,
    Saved(&'static str),
    Error(String),
}

impl Feedback {
    fn fail(action: &str, message: impl std::fmt::Display) -> Self {
        Self::Error(format!("Couldn't {action}: {message}"))
    }

    fn view(&self, cx: &gpui_kit::App) -> Option<Div> {
        match self {
            Self::None => None,
            Self::Saved(message) => Some(
                typography(TypeRole::Subhead)
                    .text_color(Palette::of(cx).muted)
                    .child(*message),
            ),
            Self::Error(message) => Some(error(message.clone(), cx)),
        }
    }
}

fn muted(message: impl Into<SharedString>, cx: &gpui_kit::App) -> Div {
    typography(TypeRole::Subhead)
        .text_color(Palette::of(cx).muted)
        .child(message.into())
}

/// A filled text field; a visible surface makes it obvious the value can be edited.
pub(super) fn naked_input(state: &Entity<InputState>, cx: &gpui_kit::App) -> Input {
    let p = Palette::of(cx);
    TypeRole::RowTitle.style(
        Input::new(state)
            .bg(p.background)
            .border_color(p.border)
            .rounded(px(10.))
            .h(px(Metrics::CONTROL_HEIGHT))
            .px_3(),
    )
}

pub(super) fn search_input(state: &Entity<InputState>, cx: &gpui_kit::App) -> Input {
    Input::new(state)
        .bg(Palette::of(cx).inset)
        .border_color(transparent_black())
        .rounded_full()
        .h(px(Metrics::CONTROL_HEIGHT))
        .px_4()
        .cleanable(true)
}

fn confirm<T: 'static>(
    window: &mut Window,
    cx: &mut Context<T>,
    title: &'static str,
    message: impl Into<SharedString>,
    label: &'static str,
    action: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
) {
    let target = cx.weak_entity();
    let message = message.into();
    let action = std::rc::Rc::new(action);
    window.open_tray(cx, move |dialog, _, _| {
        let target = target.clone();
        let action = action.clone();
        dialog
            .title(title)
            .close_button(false)
            .overlay_closable(false)
            .child(message.clone())
            .footer(
                row().justify_end().gap_2().child(cancel_dialog()).child(
                    capsule("admin-confirm").danger().label(label).on_click(
                        move |_, window, cx| {
                            window.close_dialog(cx);
                            let _ = target.update(cx, |this, cx| action(this, window, cx));
                        },
                    ),
                ),
            )
    });
}

fn cancel_dialog() -> Button {
    capsule("admin-cancel")
        .label("Cancel")
        .on_click(|_, window, cx| window.close_dialog(cx))
}

fn timestamp(stamp: &str, format: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(stamp).map_or_else(
        |_| stamp.to_owned(),
        |value| {
            value
                .with_timezone(&chrono::Local)
                .format(format)
                .to_string()
        },
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Settings,
    Backups,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::Settings => "Settings",
            Self::Backups => "Backups",
        }
    }
}

type RestoreCallback = Box<dyn Fn(&mut Window, &mut gpui_kit::App)>;

pub struct Admin {
    app: Arc<App>,
    server: Value,
    page: Page,
    generation: u64,
    reset_pending: bool,
    files_dirty: bool,
    files_mutating: bool,
    restore_callback: Option<RestoreCallback>,
    settings: Settings,
    backups: Backups,
}

impl Admin {
    pub fn new(app: Arc<App>, server: &Value, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            app,
            server: server.clone(),
            page: Page::Settings,
            generation: 0,
            reset_pending: false,
            files_dirty: false,
            files_mutating: false,
            restore_callback: None,
            settings: Settings::new(server, window, cx),
            backups: Backups::new(server, window, cx),
        }
    }

    pub fn set_server(&mut self, server: &Value, cx: &mut Context<Self>) {
        if self.server == *server {
            return;
        }
        if self.id() != text(server, "id") {
            self.generation = self.generation.wrapping_add(1);
            self.reset_pending = true;
        }
        self.server.clone_from(server);
        cx.notify();
    }

    pub fn set_file_guards(&mut self, dirty: bool, mutating: bool) -> bool {
        let changed = (self.files_dirty, self.files_mutating) != (dirty, mutating);
        self.files_dirty = dirty;
        self.files_mutating = mutating;
        changed
    }

    pub fn on_restore(&mut self, callback: impl Fn(&mut Window, &mut gpui_kit::App) + 'static) {
        self.restore_callback = Some(Box::new(callback));
    }

    pub fn dirty(&self, cx: &gpui_kit::App) -> bool {
        !self.reset_pending && (self.settings.dirty(cx) || self.backups.dirty(cx))
    }

    pub fn restoring(&self) -> bool {
        self.backups.restoring()
    }

    pub fn mutating(&self) -> bool {
        self.restoring() || self.settings.writing_files()
    }

    fn id(&self) -> &str {
        text(&self.server, "id")
    }

    fn stopped(&self) -> bool {
        matches!(text(&self.server, "status"), "Offline" | "Idle")
    }

    fn request(
        &self,
        action: &'static str,
        args: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<Value, String>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let generation = self.generation;
        run(
            self.app.clone(),
            action,
            args,
            window,
            cx,
            move |this, result, window, cx| {
                if this.generation == generation {
                    done(this, result, window, cx);
                    cx.notify();
                }
            },
        );
        cx.notify();
    }

    fn set_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == page {
            return;
        }
        self.page = page;
        if page == Page::Backups {
            // Also retries a history that failed to load.
            self.backups.list_stale = true;
            self.read_backup_status(window, cx);
        }
        cx.notify();
    }

    fn restore_finished(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(callback) = &self.restore_callback {
            callback(window, cx);
        }
        self.refresh_disk(window, cx);
    }

    fn can_change_files(&self) -> Result<(), &'static str> {
        if self.files_dirty {
            return Err("Save or discard file and property edits first.");
        }
        if self.files_mutating
            || self.settings.file_operation()
            || self.settings.writing_files()
            || self.backups.working()
        {
            return Err("Wait for the current operation to finish.");
        }
        Ok(())
    }
}

impl Render for Admin {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.reset_pending {
            self.settings = Settings::new(&self.server, window, cx);
            self.backups = Backups::new(&self.server, window, cx);
            self.page = Page::Settings;
            self.reset_pending = false;
        }
        self.observe_settings(window, cx);
        self.observe_backups(window, cx);
        let pane = match self.page {
            Page::Settings => self.settings_panel(window, cx),
            Page::Backups => self.backups_panel(window, cx),
        };
        column()
            .size_full()
            .min_h_0()
            .gap(px(Metrics::HEADER_GAP))
            .child({
                let target = cx.weak_entity();
                let pages = [Page::Settings, Page::Backups];
                segmented(
                    "admin-pages",
                    &["Settings", "Backups"],
                    pages
                        .iter()
                        .position(|page| *page == self.page)
                        .unwrap_or(0),
                    110.,
                    move |index, window, cx| {
                        let page = pages[index];
                        let _ = target.update(cx, |this, cx| this.set_page(page, window, cx));
                    },
                    window,
                    cx,
                )
            })
            .child(super::design::faded(
                scroll(format!("admin-content-{}", self.page.title()))
                    .pt(px(6.))
                    .child(div().w_full().child(pane)),
                &super::design::scroll_handle(format!("admin-{}", self.page.title()), window, cx),
                cx,
            ))
    }
}
