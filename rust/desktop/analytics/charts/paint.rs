use super::*;

pub(super) fn grid_step(max_value: f64, integer: bool) -> f64 {
    let raw = max_value / 4.;
    let magnitude = 10_f64.powf(raw.log10().floor());
    let step = [1., 2., 2.5, 5., 10.]
        .into_iter()
        .map(|n| n * magnitude)
        .find(|&n| n >= raw && (!integer || n.fract() == 0.))
        .unwrap_or(1.);
    if integer { step.max(1.) } else { step }
}

pub(super) fn paint_extent(
    plot: Bounds<Pixels>,
    ceiling: f64,
    p: Palette,
    window: &mut Window,
    cx: &mut App,
) {
    for (value, y) in [(0., plot.bottom()), (ceiling, plot.top())] {
        let label = shape(
            if value.fract() == 0. {
                format!("{value:.0}")
            } else {
                format!("{value:.2}")
            },
            p.muted,
            window,
        );
        paint_text(
            &label,
            point(
                (plot.left() - label.width() - px(6.)).max(px(0.)),
                y - px(7.),
            ),
            window,
            cx,
        );
    }
}

pub(super) fn paint_series(
    samples: &[Sample],
    project: impl Fn(&Sample) -> Point<Pixels>,
    color: Hsla,
    width: Pixels,
    dashed: bool,
    window: &mut Window,
) {
    match samples {
        [] => {}
        [sample] => paint_dot(project(sample), color, window),
        [first, rest @ ..] => {
            let first = project(first);
            let mut path =
                PathBuilder::stroke(width).with_style(PathStyle::Stroke(StrokeOptions {
                    line_width: width.into(),
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..StrokeOptions::default()
                }));
            if dashed {
                path = path.dash_array(&[px(6.), px(4.)]);
            }
            path.move_to(first);
            let mut last = first;
            let mut has_segments = false;
            for position in rest.iter().map(project) {
                if last != position {
                    path.line_to(position);
                    last = position;
                    has_segments = true;
                }
            }
            if !has_segments {
                paint_dot(first, color, window);
            } else if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        }
    }
}

pub(super) fn paint_rule(
    start: Point<Pixels>,
    end: Point<Pixels>,
    color: Hsla,
    window: &mut Window,
) {
    let mut path = PathBuilder::stroke(px(1.)).dash_array(&[px(4.), px(4.)]);
    path.move_to(start);
    path.line_to(end);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

pub(super) fn paint_dot(position: Point<Pixels>, color: Hsla, window: &mut Window) {
    let bounds = Bounds::new(
        point(position.x - px(3.), position.y - px(3.)),
        size(px(6.), px(6.)),
    );
    window.paint_quad(quad(
        bounds,
        px(3.),
        color,
        px(0.),
        color,
        BorderStyle::default(),
    ));
}

pub(super) fn shape(text: String, color: Hsla, window: &Window) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font: window.text_style().font(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text.into(), px(12.), &[run], None)
}

pub(super) fn paint_text(
    text: &ShapedLine,
    origin: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let _ = text.paint(origin, px(14.), TextAlign::Left, None, window, cx);
}

pub(super) fn tooltip(
    mouse: Point<Pixels>,
    plot: Bounds<Pixels>,
    value: String,
    detail: String,
    p: Palette,
    window: &mut Window,
    cx: &mut App,
) {
    let title = shape(value, p.text, window);
    let detail = shape(detail, p.muted, window);
    let width = title.width().max(detail.width()) + px(16.);
    let height = px(38.);
    let left = if mouse.x + px(12.) + width <= plot.right() {
        mouse.x + px(12.)
    } else {
        (mouse.x - px(12.) - width).max(plot.left())
    };
    let top = (mouse.y - height - px(7.)).max(plot.top());
    let bounds = Bounds::new(point(left, top), size(width, height));
    window.paint_quad(quad(
        bounds,
        px(12.),
        p.inset,
        px(1.),
        p.border,
        BorderStyle::default(),
    ));
    paint_text(&title, point(left + px(8.), top + px(5.)), window, cx);
    paint_text(&detail, point(left + px(8.), top + px(19.)), window, cx);
}
