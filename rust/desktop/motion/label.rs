use gpui_kit::*;
use std::{collections::BTreeMap, time::Instant};

/// Shared letters travel on a fixed baseline; unmatched letters fade at their original offsets.
#[derive(IntoElement)]
pub(crate) struct MorphLabel {
    pub without: &'static str,
    pub with: &'static str,
    pub selected: bool,
    pub changed_at: Option<Instant>,
}

impl RenderOnce for MorphLabel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let active = if self.selected {
            self.with
        } else {
            self.without
        };
        let Some(elapsed) = self
            .changed_at
            .map(|time| time.elapsed().as_secs_f32())
            .filter(|&elapsed| elapsed < 0.25 && !cx.reduce_motion())
        else {
            return div().child(active).into_any_element();
        };
        window.request_animation_frame();
        let style = window.text_style();
        let color = style.color;
        let font_size = style.font_size.to_pixels(window.rem_size());
        let layout = |label: &'static str| {
            window.text_system().shape_line(
                label.into(),
                font_size,
                &[TextRun {
                    len: label.len(),
                    font: style.font(),
                    color,
                    ..Default::default()
                }],
                None,
            )
        };
        let labels = if self.selected {
            [self.without, self.with]
        } else {
            [self.with, self.without]
        };
        let layouts = labels.map(layout);
        let width = layouts[0].width.max(layouts[1].width);
        let mut offsets = BTreeMap::<(char, usize), [Option<Pixels>; 2]>::new();
        for (i, (label, layout)) in labels.into_iter().zip(layouts).enumerate() {
            let mut used = BTreeMap::<char, usize>::new();
            for (index, ch) in label.char_indices().filter(|(_, ch)| !ch.is_whitespace()) {
                let occurrence = used.entry(ch).or_default();
                offsets.entry((ch, *occurrence)).or_default()[i] =
                    Some((width - layout.width) / 2. + layout.x_for_index(index));
                *occurrence += 1;
            }
        }
        let movement = super::critical(elapsed / 0.25);
        let leaving = (1. - elapsed / 0.08).clamp(0., 1.);
        let entering = (1. - (1. - (elapsed / 0.2).clamp(0., 1.)).powi(3)).clamp(0., 1.);
        div()
            .relative()
            .flex_shrink_0()
            .w(width)
            .h(font_size * 1.25)
            .children(offsets.into_iter().filter_map(|((ch, _), placements)| {
                let (x, alpha) = match placements {
                    [Some(from), Some(to)] => (from + (to - from) * movement, 1.),
                    [Some(from), None] => (from, leaving),
                    [None, Some(to)] => (to, entering),
                    [None, None] => return None,
                };
                (alpha > 0.).then(|| {
                    div()
                        .absolute()
                        .top_0()
                        .left(x)
                        .text_color(color.opacity(alpha))
                        .child(ch.to_string())
                })
            }))
            .into_any_element()
    }
}
