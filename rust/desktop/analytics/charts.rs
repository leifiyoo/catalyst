mod paint;
use paint::{
    grid_step, paint_dot, paint_extent, paint_rule, paint_series, paint_text, shape, tooltip,
};

use chrono::{DateTime, Local};
use gpui_kit::*;

use super::data::{Sample, Series};
use crate::desktop::design::{Palette, TypeRole, column, row, typography};

#[derive(Clone, Copy)]
pub(super) enum TrendKind {
    Players,
    TickRate,
    TickTime,
    MemoryPercent,
    MemoryMb,
}

impl TrendKind {
    fn title(self) -> &'static str {
        match self {
            Self::Players => "Players Over Time",
            Self::TickRate => "Tick Rate History",
            Self::TickTime => "Tick Time History",
            Self::MemoryPercent => "Memory Pressure",
            Self::MemoryMb => "Memory History",
        }
    }

    fn unit(self) -> &'static str {
        match self {
            Self::Players => "players",
            Self::TickRate => "TPS",
            Self::TickTime => "ms",
            Self::MemoryPercent => "% used",
            Self::MemoryMb => "MB used",
        }
    }

    fn goal(self) -> Option<f64> {
        match self {
            Self::TickRate => Some(20.),
            Self::TickTime => Some(50.),
            _ => None,
        }
    }

    fn value(self, value: f64) -> String {
        let precision = usize::from(!matches!(self, Self::Players | Self::MemoryMb));
        format!("{value:.precision$}\u{a0}{}", self.unit())
    }
}

pub(super) fn trend(
    kind: TrendKind,
    samples: &Series,
    comparison: Option<&Series>,
    cx: &App,
) -> Div {
    let p = Palette::of(cx);
    let title = kind.title();
    let content = column()
        .gap_2()
        .child(typography(TypeRole::Label).child(title));
    let Some(last) = samples.last() else {
        return content.child(
            typography(TypeRole::Subhead)
                .text_color(p.muted)
                .child("No samples recorded yet."),
        );
    };
    let summary = format!(
        "{} samples · Latest: {} · Local time",
        samples.len(),
        kind.value(last.value)
    );
    let mut legend = row()
        .gap_x_4()
        .gap_y_1()
        .flex_wrap()
        .child(
            typography(TypeRole::Subhead)
                .text_color(p.muted)
                .child(summary),
        )
        .children(kind.goal().map(|limit| {
            typography(TypeRole::Subhead)
                .text_color(p.muted)
                .child(format!("{limit}\u{a0}{} reference", kind.unit()))
        }));
    let comparison = comparison.filter(|samples| !samples.is_empty());
    if let Some(limit) = comparison.and_then(|samples| samples.last()) {
        legend = legend.child(
            row()
                .gap_2()
                .child(div().w_3().h(px(2.)).rounded_full().bg(p.muted))
                .child(
                    typography(TypeRole::Subhead)
                        .text_color(p.muted)
                        .child(format!("Memory limit: {:.0}\u{a0}MB", limit.value)),
                ),
        );
    }
    content
        .child(plot(
            title,
            Plot::Trend {
                kind,
                samples: samples.clone(),
                comparison: comparison.cloned(),
            },
            p,
        ))
        .child(legend)
}

pub(super) fn hourly(buckets: Option<&[u64; 24]>, cx: &App) -> Div {
    let p = Palette::of(cx);
    let title = "Joins by Hour";
    let content = column()
        .gap_2()
        .child(typography(TypeRole::Label).child(title));
    let Some(buckets) = buckets else {
        return content.child(
            typography(TypeRole::Subhead)
                .text_color(p.muted)
                .child("No joins recorded yet."),
        );
    };
    let peak = buckets
        .iter()
        .enumerate()
        .max_by_key(|&(hour, count)| (*count, std::cmp::Reverse(hour)))
        .filter(|&(_, count)| *count > 0);
    content
        .child(plot(title, Plot::Hours(*buckets), p))
        .children(peak.map(|(hour, count)| {
            typography(TypeRole::Subhead)
                .text_color(p.muted)
                .child(format!("Peak server hour: {hour:02}:00 · {count} joins"))
        }))
}

pub(super) fn sparkline(samples: &Series, color: Hsla) -> impl IntoElement {
    let samples = samples.clone();
    canvas(
        move |_, _, _| samples,
        move |bounds, samples, window, _| {
            let Some((first, last)) = samples.first().zip(samples.last()) else {
                return;
            };
            let (low, high) = samples
                .iter()
                .fold((first.value, first.value), |(low, high), sample| {
                    (low.min(sample.value), high.max(sample.value))
                });
            let start = first.at.timestamp_millis();
            let span = (last.at.timestamp_millis() - start).max(1) as f64;
            let height = bounds.size.height - px(2.);
            let project = |sample: &Sample| {
                point(
                    bounds.left()
                        + bounds.size.width
                            * ((sample.at.timestamp_millis() - start) as f64 / span) as f32,
                    bounds.bottom()
                        - px(1.)
                        - height
                            * if low == high {
                                0.5
                            } else {
                                ((sample.value - low) / (high - low)) as f32
                            },
                )
            };
            paint_series(&samples, project, color, px(1.5), false, window);
        },
    )
    .w(px(70.))
    .h(px(20.))
}

enum Plot {
    Trend {
        kind: TrendKind,
        samples: Series,
        comparison: Option<Series>,
    },
    Hours([u64; 24]),
}

fn plot(id: &'static str, data: Plot, p: Palette) -> impl IntoElement {
    div()
        .id(id)
        .w_full()
        .h(px(190.))
        .on_mouse_move(|_, window, _| window.refresh())
        .on_hover(|_, window, _| window.refresh())
        .child(
            canvas(
                move |_, _, _| data,
                move |bounds, data, window, cx| {
                    let plot = Bounds::new(
                        point(bounds.left() + px(42.), bounds.top() + px(9.)),
                        size(
                            (bounds.size.width - px(52.)).max(px(1.)),
                            bounds.size.height - px(31.),
                        ),
                    );
                    match data {
                        Plot::Trend {
                            kind,
                            samples,
                            comparison,
                        } => {
                            paint_trend(plot, kind, &samples, comparison.as_deref(), p, window, cx);
                        }
                        Plot::Hours(buckets) => paint_hours(plot, &buckets, p, window, cx),
                    }
                },
            )
            .size_full(),
        )
}

fn paint_trend(
    plot: Bounds<Pixels>,
    kind: TrendKind,
    samples: &[Sample],
    comparison: Option<&[Sample]>,
    p: Palette,
    window: &mut Window,
    cx: &mut App,
) {
    let alt = comparison.unwrap_or_default();
    let first = samples[0].at;
    let last = samples[samples.len() - 1].at;
    let start = alt
        .first()
        .map_or(first, |sample| first.min(sample.at))
        .timestamp_millis();
    let end = alt
        .last()
        .map_or(last, |sample| last.max(sample.at))
        .timestamp_millis();
    let max_value = samples.iter().chain(alt).map(|sample| sample.value).fold(
        kind.goal()
            .unwrap_or(if matches!(kind, TrendKind::MemoryPercent) {
                100.
            } else {
                1.
            }),
        f64::max,
    );
    let step = grid_step(max_value, matches!(kind, TrendKind::Players));
    let ceiling = ((max_value / step).ceil() * step).min(f64::MAX);
    paint_extent(plot, ceiling, p, window, cx);
    let x = |share: f32| plot.left() + plot.size.width * share;
    let y = |value: f64| plot.bottom() - plot.size.height * (value / ceiling).clamp(0., 1.) as f32;
    let project = |sample: &Sample| {
        let share = if end == start {
            0.5
        } else {
            (sample.at.timestamp_millis() - start) as f64 / (end - start) as f64
        };
        point(x(share as f32), y(sample.value))
    };
    if let Some(limit) = kind.goal() {
        paint_rule(
            point(plot.left(), y(limit)),
            point(plot.right(), y(limit)),
            p.muted.opacity(0.45),
            window,
        );
    }
    let mouse = window.mouse_position();
    let active = if plot.contains(&mouse) && window.content_mask().bounds.contains(&mouse) {
        samples
            .iter()
            .enumerate()
            .min_by_key(|(_, sample)| (project(sample).x - mouse.x).abs())
            .map(|(index, _)| index)
    } else {
        None
    };
    match active {
        Some(index) if samples.len() > 1 => {
            if index > 0 {
                paint_series(&samples[..=index], project, p.accent, px(4.), false, window);
            }
            if index + 1 < samples.len() {
                paint_series(
                    &samples[index..],
                    project,
                    p.accent.opacity(0.28),
                    px(4.),
                    false,
                    window,
                );
            }
        }
        _ => paint_series(samples, project, p.accent, px(4.), false, window),
    }
    paint_series(alt, project, p.muted, px(1.5), true, window);

    let span = end - start;
    let fmt = if span >= 86_400_000 {
        "%b %d %H:%M"
    } else if span < 90_000 {
        "%H:%M:%S"
    } else {
        "%H:%M"
    };
    let shares: &[f32] = if span == 0 {
        &[0.5]
    } else if plot.size.width < px(290.) {
        &[0., 1.]
    } else {
        &[0., 0.5, 1.]
    };
    for &share in shares {
        if let Some(at) =
            DateTime::from_timestamp_millis(start + (span as f64 * f64::from(share)) as i64)
        {
            let label = shape(
                at.with_timezone(&Local).format(fmt).to_string(),
                p.muted,
                window,
            );
            let left = (x(share) - label.width() / 2.).clamp(
                plot.left(),
                plot.right().max(plot.left() + label.width()) - label.width(),
            );
            paint_text(&label, point(left, plot.bottom() + px(5.)), window, cx);
        }
    }

    if let Some(index) = active {
        let sample = &samples[index];
        let xy = project(sample);
        paint_rule(
            point(xy.x, plot.top()),
            point(xy.x, plot.bottom()),
            p.muted.opacity(0.65),
            window,
        );
        paint_dot(xy, p.accent, window);
        let detail = sample
            .at
            .with_timezone(&Local)
            .format("%b %d, %H:%M:%S")
            .to_string();
        let mut value = kind.value(sample.value);
        if let Ok(index) = alt.binary_search_by_key(&sample.at, |point| point.at) {
            value.push_str(&format!(" / {:.0}\u{a0}MB limit", alt[index].value));
        }
        tooltip(mouse, plot, value, detail, p, window, cx);
    }
}

fn paint_hours(
    plot: Bounds<Pixels>,
    buckets: &[u64; 24],
    p: Palette,
    window: &mut Window,
    cx: &mut App,
) {
    let max_value = buckets.iter().copied().max().unwrap_or_default().max(1) as f64;
    let step = grid_step(max_value, true);
    let ceiling = (max_value / step).ceil() * step;
    paint_extent(plot, ceiling, p, window, cx);
    let width = plot.size.width / 24.;
    let mouse = window.mouse_position();
    let hovered = (plot.contains(&mouse) && window.content_mask().bounds.contains(&mouse))
        .then(|| ((f32::from(mouse.x - plot.left()) / f32::from(width)) as usize).min(23));
    for (hour, &joins) in buckets.iter().enumerate() {
        let center = plot.left() + width * (hour as f32 + 0.5);
        if joins > 0 {
            let height = (plot.size.height * (joins as f64 / ceiling) as f32).max(px(1.));
            let color = p.accent.opacity(match hovered {
                Some(active) if active != hour => 0.28,
                _ => 1.,
            });
            window.paint_quad(quad(
                Bounds::new(
                    point(center - width * 0.35, plot.bottom() - height),
                    size(width * 0.7, height),
                ),
                px(4.).min(height / 2.),
                color,
                px(0.),
                color,
                BorderStyle::default(),
            ));
        }
        let tick_every = if plot.size.width < px(290.) { 6 } else { 4 };
        if hour % tick_every == 0 {
            let label = shape(format!("{hour:02}:00"), p.muted, window);
            let left = (center - label.width() / 2.).max(plot.left());
            paint_text(&label, point(left, plot.bottom() + px(5.)), window, cx);
        }
    }
    if let Some(hour) = hovered {
        let joins = buckets[hour];
        tooltip(
            mouse,
            plot,
            format!("{joins} {}", if joins == 1 { "join" } else { "joins" }),
            format!("Server hour: {hour:02}:00"),
            p,
            window,
            cx,
        );
    }
}
