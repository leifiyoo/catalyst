//! Smooth wheel scrolling for every scroll area in the window.
//!
//! A mouse wheel reports whole notches, which GPUI turns into one big jump. This layer
//! catches notch events before any scroll area sees them and replays the distance as a
//! short run of pixel events, one per frame, easing out. Trackpads and touch already
//! send pixel deltas and pass through untouched.

use std::{cell::RefCell, rc::Rc};

use gpui_kit::*;

/// How many lines one wheel notch scrolls; GPUI's own handler uses one line height per line.
const LINE_SCALE: f32 = 1.0;
/// Share of the remaining distance applied each frame. Higher feels snappier.
const EASE: f32 = 0.22;

#[derive(Default)]
struct Glide {
    remaining: Point<Pixels>,
    running: bool,
}

/// An invisible full-size layer that installs the wheel interceptor while painting.
/// Put it first in the root so its capture listener runs before any scroll area.
pub fn layer(reduce_motion: bool) -> impl IntoElement {
    let glide = Rc::new(RefCell::new(Glide::default()));
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            if reduce_motion {
                return;
            }
            let glide = glide.clone();
            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || event.source != ScrollSource::Pointer {
                    return;
                }
                let ScrollDelta::Lines(lines) = event.delta else {
                    return;
                };
                cx.stop_propagation();
                let line = window.line_height() * LINE_SCALE;
                let mut state = glide.borrow_mut();
                // A change of direction drops what is left of the previous glide.
                let flipped =
                    |a: Pixels, b: f32| a != Pixels::ZERO && (a > Pixels::ZERO) != (b > 0.);
                if flipped(state.remaining.y, lines.y) || flipped(state.remaining.x, lines.x) {
                    state.remaining = Point::default();
                }
                state.remaining.x += line * lines.x;
                state.remaining.y += line * lines.y;
                if !state.running {
                    state.running = true;
                    drop(state);
                    step(glide.clone(), event.modifiers, window);
                }
            });
        },
    )
    .absolute()
    .size_0()
}

fn step(glide: Rc<RefCell<Glide>>, modifiers: Modifiers, window: &mut Window) {
    window.on_next_frame(move |window, cx| {
        let delta = {
            let mut state = glide.borrow_mut();
            let take = |left: Pixels| {
                if left.abs() < px(1.) {
                    left
                } else {
                    left * EASE
                }
            };
            let delta = point(take(state.remaining.x), take(state.remaining.y));
            state.remaining -= delta;
            if delta.x == Pixels::ZERO && delta.y == Pixels::ZERO {
                state.running = false;
                return;
            }
            delta
        };
        window.dispatch_event(
            PlatformInput::Scroll(ScrollEvent {
                position: window.mouse_position(),
                delta: ScrollDelta::Pixels(delta),
                modifiers,
                touch_phase: TouchPhase::Moved,
                source: ScrollSource::Pointer,
            }),
            cx,
        );
        step(glide, modifiers, window);
    });
}

/// Soft fades at the top and bottom edge of a scrolling page, so content slides under
/// the edge instead of being cut off hard. Place inside a `relative` container.
pub fn edge_fades(color: Hsla, size: f32) -> [Div; 2] {
    let fade = |angle: f32| {
        div()
            .absolute()
            .left_0()
            .right_0()
            .h(px(size))
            .bg(linear_gradient(
                angle,
                linear_color_stop(color, 0.),
                linear_color_stop(color.opacity(0.), 1.),
            ))
    };
    [fade(180.).top_0(), fade(0.).bottom_0()]
}
