use gpui_kit::*;
use std::{
    sync::LazyLock,
    time::{Duration, Instant},
};

pub(super) mod label;

pub(super) struct Transition {
    started: Option<Instant>,
    distance: f32,
}

impl Default for Transition {
    fn default() -> Self {
        Self {
            started: None,
            distance: 0.,
        }
    }
}

impl Transition {
    pub fn to(&mut self, distance: f32) {
        self.started = Some(Instant::now());
        self.distance = distance;
    }

    pub fn style(&self, element: Div, window: &mut Window, cx: &App) -> Div {
        let Some(elapsed) = self.started.map(|t| t.elapsed()) else {
            return element;
        };
        if elapsed >= Duration::from_millis(300) {
            return element;
        }
        let millis = elapsed.as_secs_f32() * 1000.;
        let fade = ((millis - 40.) / 200.).clamp(0., 1.);
        let element = element.opacity(1. - (1. - fade).powi(3));
        if !cx.reduce_motion() {
            window.request_animation_frame();
            return element
                .relative()
                .left(px(self.distance * (1. - critical(millis / 300.))));
        }
        if fade < 1. {
            window.request_animation_frame();
        }
        element
    }
}

fn critical(t: f32) -> f32 {
    let x = 7.5 * t.clamp(0., 1.);
    (1. - (1. + x) * (-x).exp()) / (1. - 8.5 * (-7.5_f32).exp())
}

/// The dashboard count starts settled and retargets from its currently visible value.
pub(super) fn count(value: usize) -> impl IntoElement {
    use super::design::{TypeRole, typography};
    static FEATURES: LazyLock<FontFeatures> =
        LazyLock::new(|| FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)])));
    let tabular = FEATURES.clone();
    typography(TypeRole::Balance)
        .font_features(tabular)
        .with_spring(
            "live-count",
            SpringAnimation::new(SpringConfig::new(900., 60., 1.))
                .to(value as f32)
                .with_epsilon(0.01),
            |view, number| view.child(format!("{number:.0}")),
        )
}

/// Lets an element fade in while rising a few pixels. `index` staggers siblings, so a
/// list builds itself top to bottom instead of popping in at once.
pub(super) fn rise(id: impl Into<ElementId>, index: usize, element: Div) -> AnyElement {
    let delay = (index.min(8) as f32) * 45.;
    let total = 300. + delay;
    element
        .relative()
        .with_animation(
            id,
            Animation::new(Duration::from_millis(total as u64)),
            move |element, t| {
                let local = ((t * total - delay) / 300.).clamp(0., 1.);
                let eased = 1. - (1. - local).powi(3);
                element.opacity(eased).top(px(10. * (1. - eased)))
            },
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::critical;

    #[::core::prelude::v1::test]
    fn route_spring_stays_within_the_travel_distance() {
        assert_eq!(critical(0.), 0.);
        assert!((critical(1.) - 1.).abs() < 0.00001);
        let mut last = 0.;
        for step in 1..=100 {
            let value = critical(step as f32 / 100.);
            assert!(value >= last && value <= 1.00001);
            last = value;
        }
    }
}
