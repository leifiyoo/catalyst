//! A segmented switch with a pill that glides to the chosen option.

use std::{rc::Rc, time::Duration};

use gpui_kit::{
    component::button::{Button, ButtonVariants},
    *,
};

use super::design::{Palette, TypeRole, row, typography};

const HEIGHT: f32 = 36.;
const PAD: f32 = 3.;

/// Draws equal-width segments on a track. `on_select` gets the index that was clicked.
/// Equal widths let the indicator slide by a known distance instead of jumping.
pub fn segmented(
    id: impl Into<SharedString>,
    options: &[&'static str],
    selected: usize,
    width: f32,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let p = Palette::of(cx);
    let id: SharedString = id.into();
    let selected = selected.min(options.len().saturating_sub(1));
    // Remember where the pill was drawn last, so a change animates from there.
    let previous = window.use_keyed_state(
        SharedString::from(format!("{id}-segment-from")),
        cx,
        |_, _| selected,
    );
    let from = *previous.read(cx);
    if from != selected {
        previous.update(cx, |value, _| *value = selected);
    }
    let segment = width;
    let target = selected as f32 * segment;
    let start = from as f32 * segment;
    let reduce = cx.reduce_motion();
    let on_select = Rc::new(on_select);
    let pill = div()
        .absolute()
        .top(px(PAD))
        .h(px(HEIGHT - PAD * 2.))
        .w(px(segment))
        .rounded_full()
        .bg(p.control)
        .left(px(PAD + target));
    let pill = if reduce || from == selected {
        pill.into_any_element()
    } else {
        pill.with_animation(
            SharedString::from(format!("{id}-pill-{from}-{selected}")),
            Animation::new(Duration::from_millis(260)).with_easing(ease_out_quint()),
            move |el, t| el.left(px(PAD + start + (target - start) * t)),
        )
        .into_any_element()
    };
    row()
        .relative()
        .h(px(HEIGHT))
        .p(px(PAD))
        .rounded_full()
        .bg(p.panel)
        .flex_shrink_0()
        .self_start()
        .child(pill)
        .children(options.iter().enumerate().map(|(index, label)| {
            let on_select = on_select.clone();
            let active = index == selected;
            Button::new(SharedString::from(format!("{id}-{index}")))
                .ghost()
                .accessibility_label(*label)
                .aria_selected(active)
                .rounded_full()
                .w(px(segment))
                .h(px(HEIGHT - PAD * 2.))
                .bg(p.panel.opacity(0.))
                .child(
                    typography(TypeRole::Footnote)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if active { p.text } else { p.muted })
                        .child(*label),
                )
                .on_click(move |_, window, cx| on_select(index, window, cx))
        }))
}

fn ease_out_quint() -> impl Fn(f32) -> f32 {
    |t| 1. - (1. - t).powi(5)
}
