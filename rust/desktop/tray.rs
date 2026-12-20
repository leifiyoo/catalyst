use gpui_kit::{
    component::{
        WindowExt,
        dialog::{Dialog, DialogEntrance, DialogId},
    },
    *,
};

use super::design::{Metrics, Palette, TypeRole};

pub(super) trait TrayExt {
    fn open_tray<F>(&mut self, cx: &mut App, build: F) -> DialogId
    where
        F: Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static;
}

impl TrayExt for Window {
    fn open_tray<F>(&mut self, cx: &mut App, build: F) -> DialogId
    where
        F: Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static,
    {
        self.open_dialog(cx, move |dialog, window, cx| {
            let p = Palette::of(cx);
            let viewport = window.viewport_size();
            // Positioner clamps a popup past the viewport to the bottom margin. Its measured
            // height can change without re-opening the dialog or giving up its focus trap.
            let tray = dialog
                .margin_top(viewport.height)
                .width((viewport.width - px(Metrics::TRAY_OUTER_INSET * 2.)).min(px(480.)))
                .entrance(DialogEntrance::Fade)
                .rounded(px(Metrics::TRAY_RADIUS))
                .bg(p.tray)
                .border_0()
                .shadow(Vec::new())
                .pt(px(Metrics::TRAY_ACTION_INSET))
                .pb(px(Metrics::TRAY_ACTION_INSET))
                .px(px(Metrics::TRAY_TEXT_INSET));
            build(TypeRole::Body.style(tray), window, cx)
        })
    }
}
