use std::{borrow::Cow, ops::Range, sync::LazyLock};

use gpui_kit::{HighlightStyle, Hsla, SharedString, rgb};
use regex::Regex;
use serde_json::Value;

use super::design::text;

/// A console line as one plain string, time first, with its color ranges. Parsed once when
/// it arrives, because the console draws every line again on each frame of a scroll.
#[derive(PartialEq)]
pub(super) struct Line {
    pub text: SharedString,
    pub kind: Kind,
    time: usize,
    colors: Vec<(Range<usize>, Hsla)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Output,
    Error,
    System,
}

impl Line {
    pub fn new(line: &Value) -> Self {
        let time = clock(line);
        let (message, mut colors) = parse(text(line, "text"));
        let prefix = format!("{time}  ");
        for (range, _) in &mut colors {
            *range = range.start + prefix.len()..range.end + prefix.len();
        }
        Self {
            time: time.len(),
            text: (prefix + &message).into(),
            kind: match text(line, "type") {
                "stderr" => Kind::Error,
                "system" => Kind::System,
                _ => Kind::Output,
            },
            colors,
        }
    }

    /// The color ranges `SelectableText` paints over the line.
    pub fn highlights(&self, time: Hsla) -> impl Iterator<Item = (Range<usize>, HighlightStyle)> {
        std::iter::once((0..self.time, time))
            .chain(self.colors.iter().cloned())
            .map(|(range, color)| {
                (
                    range,
                    HighlightStyle {
                        color: Some(color),
                        ..Default::default()
                    },
                )
            })
    }
}

fn clock(line: &Value) -> &str {
    let stamp = text(line, "timestamp");
    stamp
        .split_once('T')
        .and_then(|(_, time)| time.get(..8))
        .unwrap_or(stamp)
}

#[cfg(test)]
pub(super) fn plain(message: &str) -> Cow<'_, str> {
    escapes().replace_all(message, "")
}

fn escapes() -> &'static Regex {
    static ESCAPES: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\x1b\[([0-?]*)[ -/]*[@-~]").expect("valid escape pattern"));
    &ESCAPES
}

fn parse(message: &str) -> (Cow<'_, str>, Vec<(Range<usize>, Hsla)>) {
    if !message.contains('\x1b') {
        return (Cow::Borrowed(message), Vec::new());
    }
    let mut text = String::with_capacity(message.len());
    let mut highlights = Vec::new();
    let mut color = None;
    let mut offset = 0;
    let mut append = |fragment: &str, color: Option<Hsla>| {
        let start = text.len();
        text.push_str(fragment);
        if let Some(color) = color
            && start != text.len()
        {
            highlights.push((start..text.len(), color));
        }
    };
    for tag in escapes().captures_iter(message) {
        let full = tag.get(0).expect("match");
        append(&message[offset..full.start()], color);
        offset = full.end();
        if !full.as_str().ends_with('m') {
            continue;
        }
        let mut codes = tag[1].split(';').map(|value| value.parse::<u8>().ok());
        while let Some(code) = codes.next() {
            match code {
                None | Some(0 | 39) => color = None,
                Some(38) => match codes.next().flatten() {
                    Some(2) => {
                        if let (Some(r), Some(g), Some(b)) = (
                            codes.next().flatten(),
                            codes.next().flatten(),
                            codes.next().flatten(),
                        ) {
                            color = Some(rgb(u32::from_be_bytes([0, r, g, b])).into());
                        }
                    }
                    Some(5) => {
                        codes.next();
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }
    append(&message[offset..], color);
    (Cow::Owned(text), highlights)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_plain_output_and_restores_color_after_a_reset() {
        let line = "α\x1b[38;2;41;82;127m世界\x1b[39m!\x1b[2J";
        let (text, colors) = parse(line);
        assert_eq!(text, "α世界!");
        assert_eq!(text, plain(line));
        assert_eq!(colors.len(), 1);
        assert_eq!(&text[colors[0].0.clone()], "世界");
        assert_eq!(colors[0].1, rgb(0x29527f).into());
    }

    #[test]
    fn color_ranges_follow_the_time_in_front_of_the_message() {
        let line = Line::new(&serde_json::json!({
            "timestamp": "2026-04-04T10:20:30.000Z",
            "type": "stderr",
            "text": "a\x1b[38;2;1;2;3mβ\x1b[0m",
        }));
        assert_eq!(line.text.as_ref(), "10:20:30  aβ");
        assert_eq!(line.kind, Kind::Error);
        let ranges: Vec<_> = line.highlights(rgb(0).into()).map(|(r, _)| r).collect();
        assert_eq!(&line.text[ranges[0].clone()], "10:20:30");
        assert_eq!(&line.text[ranges[1].clone()], "β");
    }
}
