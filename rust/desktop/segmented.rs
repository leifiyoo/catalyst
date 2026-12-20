//! A segmented switch with a pill that glides to the chosen option.

use std::{
    rc::Rc,
    time::{Duration, Instant},
};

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
    // The pill's last resting place and when it set off for the current option, kept
    // per control so the glide runs across frames instead of jumping after one.
    let segment = width;
    let target = selected as f32 * segment;
    let glide = window.use_keyed_state(
        SharedString::from(format!("{id}-segment-glide")),
        cx,
        |_, _| Glide {
            selected,
            from: target,
            since: None,
        },
    );
    let state = *glide.read(cx);
    let now = Instant::now();
    let left = if state.selected != selected {
        // A new choice starts from wherever the pill is drawn right now.
        let from = position(&state, selected_target(&state, segment), now);
        glide.update(cx, |glide, _| {
            *glide = Glide {
                selected,
                from,
                since: Some(now),
            }
        });
        from
    } else {
        position(&state, target, now)
    };
    let moving = !cx.reduce_motion()
        && glide
            .read(cx)
            .since
            .is_some_and(|since| now.duration_since(since) < GLIDE);
    if moving {
        window.request_animation_frame();
    }
    let left = if cx.reduce_motion() { target } else { left };
    let on_select = Rc::new(on_select);
    let pill = div()
        .absolute()
        .top(px(PAD))
        .h(px(HEIGHT - PAD * 2.))
        .w(px(segment))
        .rounded_full()
        .bg(p.control)
        .left(px(PAD + left));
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

const GLIDE: Duration = Duration::from_millis(280);

#[derive(Clone, Copy)]
struct Glide {
    selected: usize,
    /// Where the pill started from, in pixels from the first option.
    from: f32,
    since: Option<Instant>,
}

fn selected_target(glide: &Glide, segment: f32) -> f32 {
    glide.selected as f32 * segment
}

/// Where the pill is at `now` on its way from `glide.from` to `target`.
fn position(glide: &Glide, target: f32, now: Instant) -> f32 {
    let Some(since) = glide.since else {
        return target;
    };
    let t = (now.duration_since(since).as_secs_f32() / GLIDE.as_secs_f32()).clamp(0., 1.);
    let eased = 1. - (1. - t).powi(4);
    glide.from + (target - glide.from) * eased
}
