use crate::{
    app::Tui,
    ui::{self, ACCENT, BAD, Input, WARN, dim},
};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::{Constraint, Layout, Rect},
    prelude::*,
    widgets::Paragraph,
};
use serde_json::{Value, json};
use std::time::Instant;

const MAX_LINE_CHARS: usize = 4096;

pub struct Console {
    lines: Vec<(String, String)>,
    rows: Vec<Line<'static>>,
    rows_width: Option<usize>,
    pub input: Input,
    history: Vec<String>,
    cursor: Option<usize>,
    pub scroll: usize,
    /// Lines that arrived while scrolled back, to keep the text in view from moving.
    appended: usize,
    pub polled: Instant,
}

impl Default for Console {
    fn default() -> Self {
        Self {
            lines: Vec::new(),
            rows: Vec::new(),
            rows_width: None,
            input: Input::default(),
            history: Vec::new(),
            cursor: None,
            scroll: 0,
            appended: 0,
            polled: Instant::now(),
        }
    }
}

/// The console keeps a fixed number of lines, so new ones push old ones out at the top.
fn appended(old: &[(String, String)], new: &[(String, String)]) -> usize {
    (new.len().saturating_sub(old.len())..new.len())
        .find(|added| {
            let kept = new.len() - added;
            old[old.len() - kept..] == new[..kept]
        })
        .unwrap_or(new.len())
}

fn parse(lines: &Value) -> Vec<(String, String)> {
    lines
        .as_array()
        .map(|lines| {
            lines
                .iter()
                .map(|line| (ui::text(line, "type"), ui::text(line, "text")))
                .collect()
        })
        .unwrap_or_default()
}

fn palette(index: u8) -> Color {
    match index {
        0 => Color::Black,
        1 => Color::Red,
        2 => Color::Green,
        3 => Color::Yellow,
        4 => Color::Blue,
        5 => Color::Magenta,
        6 => Color::Cyan,
        7 => Color::Gray,
        8 => Color::DarkGray,
        9 => Color::LightRed,
        10 => Color::LightGreen,
        11 => Color::LightYellow,
        12 => Color::LightBlue,
        13 => Color::LightMagenta,
        14 => Color::LightCyan,
        15 => Color::White,
        other => Color::Indexed(other),
    }
}

/// Splits a console line into characters with the colors its ANSI escape codes ask for.
/// Minecraft's § formatting codes are dropped.
fn colored(text: &str, base: Style) -> Vec<(char, Style)> {
    let cutoff = text
        .char_indices()
        .nth(MAX_LINE_CHARS)
        .map(|(byte, _)| byte);
    let text = &text[..cutoff.unwrap_or(text.len())];
    let mut cells = Vec::with_capacity(text.len());
    let mut style = base;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\x1b' if chars.peek() == Some(&'[') => {
                chars.next();
                let mut params = String::new();
                let mut end = None;
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        end = Some(next);
                        break;
                    }
                    params.push(next);
                }
                if end != Some('m') {
                    continue;
                }
                let mut codes = params
                    .split(';')
                    .map(|code| code.parse::<u16>().unwrap_or(0));
                while let Some(code) = codes.next() {
                    style = match code {
                        0 => base,
                        1 => style.add_modifier(Modifier::BOLD),
                        22 => style.remove_modifier(Modifier::BOLD),
                        30..=37 => style.fg(palette((code - 30) as u8)),
                        90..=97 => style.fg(palette((code - 82) as u8)),
                        39 => style.fg(base.fg.unwrap_or(Color::Reset)),
                        38 => match codes.next() {
                            Some(5) => style.fg(palette(codes.next().unwrap_or(7) as u8)),
                            Some(2) => {
                                let mut channel = || codes.next().unwrap_or(0) as u8;
                                style.fg(Color::Rgb(channel(), channel(), channel()))
                            }
                            _ => style,
                        },
                        _ => style,
                    };
                }
            }
            '§' => {
                chars.next();
            }
            '\t' => cells.extend([(' ', style), (' ', style)]),
            ch if ch.is_control() => {}
            ch => cells.push((ch, style)),
        }
    }
    if cutoff.is_some() {
        cells.push(('…', base));
    }
    cells
}

impl Console {
    fn update_lines(&mut self, lines: Vec<(String, String)>) {
        if lines != self.lines {
            if self.scroll > 0 {
                self.appended += appended(&self.lines, &lines);
            }
            self.lines = lines;
            self.rows_width = None;
        }
    }

    fn wrap_rows(&mut self, width: usize) {
        if self.rows_width == Some(width) {
            return;
        }
        self.rows_width = Some(width);
        self.rows.clear();
        let appended = std::mem::take(&mut self.appended);
        let first_new = self.lines.len().saturating_sub(appended);
        let mut old_rows = 0;
        for (index, (kind, text)) in self.lines.iter().enumerate() {
            if index == first_new {
                old_rows = self.rows.len();
            }
            let base = match kind.as_str() {
                "stderr" => Style::new().fg(BAD),
                "system" => Style::new().fg(WARN),
                "command" => Style::new().fg(ACCENT),
                _ => Style::new(),
            };
            let cells = colored(text, base);
            if cells.is_empty() {
                self.rows.push(Line::raw(""));
            }
            let mut spans: Vec<Span> = Vec::new();
            let mut used = 0;
            for (ch, style) in cells {
                let columns = ui::char_width(ch);
                if used + columns > width {
                    self.rows.push(Line::from(std::mem::take(&mut spans)));
                    used = 0;
                }
                used += columns;
                match spans.last_mut() {
                    Some(span) if span.style == style => span.content.to_mut().push(ch),
                    _ => spans.push(Span::styled(ch.to_string(), style)),
                }
            }
            if !spans.is_empty() {
                self.rows.push(Line::from(spans));
            }
        }
        if appended > 0 && self.scroll > 0 {
            self.scroll += self.rows.len() - old_rows;
        }
    }
}

impl Tui {
    pub fn console_enter(&mut self) {
        self.poll_logs();
    }

    fn poll_logs(&mut self) {
        let id = self.sid();
        if let Some(s) = self.server.as_mut() {
            s.console.polled = Instant::now();
        }
        self.load("getServerLogs", json!([id.clone()]), move |t, r| {
            if let (Ok(lines), Some(s)) = (r, t.server.as_mut().filter(|s| s.id == id)) {
                s.console.update_lines(parse(&lines));
            }
        });
    }

    pub fn console_tick(&mut self) {
        if self.server.as_ref().is_some_and(|s| {
            s.console.polled.elapsed().as_millis() > 400 && !self.loading(&s.id, "getServerLogs")
        }) {
            self.poll_logs();
        }
    }

    pub fn console_key(&mut self, key: &KeyEvent) -> bool {
        let id = self.sid();
        let Some(server) = self.server.as_mut() else {
            return false;
        };
        let console = &mut server.console;
        match key.code {
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Esc => return false,
            KeyCode::PageUp => console.scroll += 10,
            KeyCode::PageDown => console.scroll = console.scroll.saturating_sub(10),
            KeyCode::End => console.scroll = 0,
            KeyCode::Up if !console.history.is_empty() => {
                let next = console
                    .cursor
                    .map_or(console.history.len() - 1, |c| c.saturating_sub(1));
                console.cursor = Some(next);
                console.input.set(console.history[next].clone());
            }
            KeyCode::Down => match console.cursor {
                Some(c) if c + 1 < console.history.len() => {
                    console.cursor = Some(c + 1);
                    console.input.set(console.history[c + 1].clone());
                }
                Some(_) => {
                    console.cursor = None;
                    console.input.take();
                }
                None => {}
            },
            KeyCode::Enter => {
                let command = console.input.take().trim().to_owned();
                console.cursor = None;
                console.scroll = 0;
                if command.is_empty() {
                    return true;
                }
                if console.history.last() != Some(&command) {
                    console.history.push(command.clone());
                }
                let command = command.trim_start_matches('/').to_owned();
                self.run("sendCommand", json!([id, command]), |t, r| {
                    if let Err(error) = r {
                        t.fail(error);
                    }
                });
            }
            _ => {
                console.input.handle(key);
            }
        }
        true
    }

    pub fn console_draw(&mut self, frame: &mut Frame, area: Rect) {
        let Some(server) = self.server.as_mut() else {
            return;
        };
        let console = &mut server.console;
        let [log, input] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(3)]).areas(area);
        let inner = ui::block("").inner(log);
        let inner_height = inner.height as usize;
        if inner.is_empty() {
            frame.render_widget(ui::block("Console"), log);
        } else {
            console.wrap_rows(usize::from(inner.width.max(10)));
            let max_scroll = console.rows.len().saturating_sub(inner_height);
            let scroll = console.scroll.min(max_scroll);
            console.scroll = scroll;
            let end = console.rows.len() - scroll;
            let start = end.saturating_sub(inner_height);
            let title = if scroll > 0 {
                format!("Console (scrolled {scroll}, End to follow)")
            } else {
                "Console".into()
            };
            frame.render_widget(
                Paragraph::new(console.rows[start..end].to_vec()).block(ui::block(title)),
                log,
            );
        }
        let mut line = vec![Span::styled("› ", Style::new().fg(ACCENT))];
        line.extend(console.input.line(true).spans);
        frame.render_widget(
            Paragraph::new(Line::from(line)).block(ui::field("Command").border_style(dim())),
            input,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_caps_long_ansi_lines_and_reuses_rows_until_snapshot_or_width_changes() {
        let mut console = Console::default();
        let long = format!("\x1b[31m{}", "á".repeat(10_000));
        let lines = vec![("stdout".into(), long); 200];
        console.update_lines(lines.clone());
        console.wrap_rows(80);
        let rows_per_line = MAX_LINE_CHARS.div_ceil(80);
        assert_eq!(console.rows.len(), 200 * rows_per_line);
        assert_eq!(console.rows[0].spans[0].style.fg, Some(Color::Red));
        assert!(
            console.rows[rows_per_line - 1]
                .spans
                .last()
                .unwrap()
                .content
                .ends_with('…')
        );

        console.rows[0] = Line::raw("cached");
        console.update_lines(lines);
        console.wrap_rows(80);
        assert_eq!(console.rows[0], Line::raw("cached"));
        console.wrap_rows(40);
        assert_ne!(console.rows[0], Line::raw("cached"));
        console.update_lines(vec![("stdout".into(), "fresh".into())]);
        console.wrap_rows(40);
        assert_eq!(console.rows[0].spans[0].content, "fresh");
    }

    #[test]
    fn scrolled_back_text_stays_put_when_a_full_console_gets_wrapped_lines() {
        let line = |text: &str| ("stdout".to_owned(), text.to_owned());
        let mut console = Console::default();
        console.update_lines((0..20).map(|i| line(&i.to_string())).collect());
        console.wrap_rows(10);
        console.scroll = 5;
        let shown =
            |console: &Console| console.rows[console.rows.len() - console.scroll - 1].to_string();
        assert_eq!(shown(&console), "14");
        let mut lines: Vec<_> = (2..20).map(|i| line(&i.to_string())).collect();
        lines.extend([line(&"x".repeat(25)), line("last")]);
        console.update_lines(lines);
        console.wrap_rows(10);
        assert_eq!(shown(&console), "14");
    }

    #[test]
    fn wide_characters_wrap_at_the_edge_of_the_console() {
        let mut console = Console::default();
        console.update_lines(vec![("stdout".into(), "漢".repeat(12))]);
        console.wrap_rows(11);
        let widths: Vec<_> = console.rows.iter().map(Line::width).collect();
        assert_eq!(widths, [10, 10, 4]);
    }
}
