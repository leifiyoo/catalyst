use std::{borrow::Cow, ops::Range, sync::LazyLock};

use gpui_kit::{HighlightStyle, Hsla, rgb};
use regex::Regex;

/// A console line as one plain string, time first, with the color ranges that
/// `SelectableText` paints over it.
pub(super) fn selectable(
    time: &str,
    message: &str,
    default: Hsla,
    time_color: Hsla,
) -> (String, Vec<(Range<usize>, HighlightStyle)>) {
    let (text, colors) = parse(message, default);
    let prefix = format!("{time}  ");
    let offset = prefix.len();
    let mut highlights = vec![(
        0..time.len(),
        HighlightStyle {
            color: Some(time_color),
            ..Default::default()
        },
    )];
    highlights.extend(colors.into_iter().map(|(range, color)| {
        (
            range.start + offset..range.end + offset,
            HighlightStyle {
                color: Some(color),
                ..Default::default()
            },
        )
    }));
    (prefix + &text, highlights)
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

fn parse(message: &str, default: Hsla) -> (Cow<'_, str>, Vec<(Range<usize>, Hsla)>) {
    if !message.contains('\x1b') {
        return (Cow::Borrowed(message), Vec::new());
    }
    let mut text = String::with_capacity(message.len());
    let mut highlights = Vec::new();
    let mut color = default;
    let mut offset = 0;
    let mut append = |fragment: &str, color: Hsla| {
        let start = text.len();
        text.push_str(fragment);
        if color != default && start != text.len() {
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
                None | Some(0 | 39) => color = default,
                Some(38) => match codes.next().flatten() {
                    Some(2) => {
                        if let (Some(r), Some(g), Some(b)) = (
                            codes.next().flatten(),
                            codes.next().flatten(),
                            codes.next().flatten(),
                        ) {
                            color = rgb(u32::from_be_bytes([0, r, g, b])).into();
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
        let (text, colors) = parse(line, rgb(0x606060).into());
        assert_eq!(text, "α世界!");
        assert_eq!(text, plain(line));
        assert_eq!(colors.len(), 1);
        assert_eq!(&text[colors[0].0.clone()], "世界");
        assert_eq!(colors[0].1, rgb(0x29527f).into());
    }
}
