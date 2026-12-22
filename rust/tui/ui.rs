use crate::app::Tui;
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::{Constraint, Flex, Layout, Rect},
    prelude::*,
    widgets::{Block, BorderType, Clear, List, ListItem, ListState, Padding, Paragraph, Wrap},
};
use serde_json::Value;

// The desktop app's dark palette (rust/desktop/design.rs).
pub const ACCENT: Color = Color::Rgb(0xe8, 0x67, 0x8e);
pub const GOOD: Color = Color::Rgb(0x04, 0xc5, 0x4c);
pub const BAD: Color = Color::Rgb(0xff, 0x3b, 0x50);
pub const WARN: Color = Color::Rgb(0xf5, 0xc6, 0x64);
pub const BACKGROUND: Color = Color::Rgb(0x18, 0x18, 0x1b);
pub const PANEL: Color = Color::Rgb(0x23, 0x23, 0x27);
pub const SELECTED: Color = Color::Rgb(0x3d, 0x3d, 0x45);
pub const BORDER: Color = Color::Rgb(0x3a, 0x3a, 0x40);
pub const TEXT: Color = Color::Rgb(0xff, 0xff, 0xff);
pub const MUTED: Color = Color::Rgb(0x8e, 0x8e, 0x95);
pub const ON_ACCENT: Color = Color::Rgb(0xff, 0xff, 0xff);

pub fn dim() -> Style {
    Style::new().fg(MUTED)
}

pub fn bold() -> Style {
    Style::new().add_modifier(Modifier::BOLD)
}

pub fn bytes(value: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut size = value as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{value} B")
    } else {
        format!("{size:.1} {}", UNITS[unit])
    }
}

/// Terminal columns a character takes: two for most Asian characters and emoji.
pub fn char_width(ch: char) -> usize {
    if ch.is_ascii() {
        1
    } else {
        Span::raw(&*ch.encode_utf8(&mut [0; 4])).width()
    }
}

pub fn width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

pub fn text(value: &Value, key: &str) -> String {
    match &value[key] {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

pub fn status_color(status: &str) -> Color {
    match status {
        "Online" => GOOD,
        "Starting" | "Stopping" | "Restarting" => WARN,
        "Crashed" | "Error" => BAD,
        _ => MUTED,
    }
}

pub fn block(title: impl Into<String>) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(BORDER))
        .padding(Padding::symmetric(2, 1))
        .title(Span::styled(format!(" {} ", title.into()), bold()))
}

pub fn field(title: impl Into<String>) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(BORDER))
        .padding(Padding::horizontal(1))
        .title(Span::styled(format!(" {} ", title.into()), bold()))
}

fn clear(frame: &mut Frame, area: Rect) {
    frame.render_widget(Clear, area);
    frame.render_widget(Block::new().style(Style::new().bg(PANEL).fg(TEXT)), area);
}

pub fn hints(text: &str) -> Line<'static> {
    let mut spans = vec![Span::raw(" ")];
    for (index, part) in text.split(" · ").enumerate() {
        if index > 0 {
            spans.push(Span::raw("   "));
        }
        match part.split_once(' ') {
            Some((key, rest)) => {
                spans.push(Span::styled(
                    key.to_owned(),
                    Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
                ));
                spans.push(Span::styled(format!(" {rest}"), dim()));
            }
            None => spans.push(Span::styled(
                part.to_owned(),
                Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
            )),
        }
    }
    Line::from(spans)
}

pub fn kv(key: &str, value: impl Into<String>) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{key:<16}"), dim()),
        Span::raw(value.into()),
    ])
}

pub fn kv_styled(key: &str, value: Span<'static>) -> Line<'static> {
    Line::from(vec![Span::styled(format!("{key:<16}"), dim()), value])
}

pub fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let [vertical] = Layout::vertical([Constraint::Length(height.min(area.height))])
        .flex(Flex::Center)
        .areas(area);
    let [rect] = Layout::horizontal([Constraint::Length(width.min(area.width))])
        .flex(Flex::Center)
        .areas(vertical);
    rect
}

pub fn list(frame: &mut Frame, area: Rect, title: &str, rows: Vec<Line<'static>>, selected: usize) {
    let empty = rows.is_empty();
    let items: Vec<ListItem> = rows.into_iter().map(ListItem::new).collect();
    let widget = List::new(items)
        .block(block(title))
        .highlight_style(Style::new().bg(SELECTED).add_modifier(Modifier::BOLD))
        .highlight_symbol("▸ ");
    let mut state = ListState::default().with_selected((!empty).then_some(selected));
    frame.render_stateful_widget(widget, area, &mut state);
}

pub fn notice(frame: &mut Frame, title: &str, body: &str, area: Rect) {
    frame.render_widget(
        Paragraph::new(body.to_owned())
            .style(dim())
            .wrap(Wrap { trim: false })
            .block(block(title)),
        area,
    );
}

pub fn mv(selected: &mut usize, len: usize, key: &KeyEvent) -> bool {
    if len == 0 {
        *selected = 0;
        return false;
    }
    let last = len - 1;
    match key.code {
        KeyCode::Up => *selected = selected.saturating_sub(1),
        KeyCode::Down => *selected = (*selected + 1).min(last),
        KeyCode::PageUp => *selected = selected.saturating_sub(10),
        KeyCode::PageDown => *selected = (*selected + 10).min(last),
        KeyCode::Home => *selected = 0,
        KeyCode::End => *selected = last,
        _ => return false,
    }
    true
}

pub fn ctrl(key: &KeyEvent, ch: char) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char(ch)
}

#[derive(Default, Clone)]
pub struct Input {
    pub text: String,
    pub cursor: usize,
    pub secret: bool,
}

impl Input {
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            cursor: text.chars().count(),
            text,
            secret: false,
        }
    }

    pub fn secret() -> Self {
        Self {
            secret: true,
            ..Self::default()
        }
    }

    fn byte(&self, index: usize) -> usize {
        self.text
            .char_indices()
            .nth(index)
            .map_or(self.text.len(), |(byte, _)| byte)
    }

    pub fn set(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.cursor = self.text.chars().count();
    }

    pub fn take(&mut self) -> String {
        self.cursor = 0;
        std::mem::take(&mut self.text)
    }

    pub fn handle(&mut self, key: &KeyEvent) -> bool {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Char('u') if control => {
                self.text.clear();
                self.cursor = 0;
            }
            KeyCode::Char('a') if control => self.cursor = 0,
            KeyCode::Char('e') if control => self.cursor = self.text.chars().count(),
            KeyCode::Char(ch) if !control || alt => {
                let at = self.byte(self.cursor);
                self.text.insert(at, ch);
                self.cursor += 1;
            }
            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                let at = self.byte(self.cursor);
                self.text.remove(at);
            }
            KeyCode::Delete if self.cursor < self.text.chars().count() => {
                let at = self.byte(self.cursor);
                self.text.remove(at);
            }
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.text.chars().count()),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.text.chars().count(),
            KeyCode::Backspace | KeyCode::Delete => {}
            _ => return false,
        }
        true
    }

    pub fn line(&self, focused: bool) -> Line<'static> {
        let chars: Vec<char> = self
            .text
            .chars()
            .map(|ch| if self.secret { '•' } else { ch })
            .collect();
        if !focused {
            return Line::from(chars.into_iter().collect::<String>());
        }
        let before: String = chars.iter().take(self.cursor).collect();
        let at = chars.get(self.cursor).copied().unwrap_or(' ');
        let after: String = chars.iter().skip(self.cursor + 1).collect();
        Line::from(vec![
            Span::raw(before),
            Span::styled(
                at.to_string(),
                Style::new().add_modifier(Modifier::REVERSED),
            ),
            Span::raw(after),
        ])
    }
}

type Callback<T> = Box<dyn FnOnce(&mut Tui, T)>;

pub enum Modal {
    Input {
        title: String,
        hint: String,
        input: Input,
        done: Callback<String>,
    },
    Confirm {
        title: String,
        body: String,
        scroll: u16,
        done: Box<dyn FnOnce(&mut Tui)>,
    },
    Select {
        title: String,
        items: Vec<String>,
        filter: Input,
        selected: usize,
        done: Callback<usize>,
    },
    Text {
        title: String,
        body: String,
        scroll: u16,
    },
}

fn visible(items: &[String], filter: &str) -> Vec<usize> {
    let needle = filter.to_lowercase();
    items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.to_lowercase().contains(&needle))
        .map(|(index, _)| index)
        .collect()
}

impl Modal {
    pub fn input(
        title: impl Into<String>,
        hint: impl Into<String>,
        initial: impl Into<String>,
        done: impl FnOnce(&mut Tui, String) + 'static,
    ) -> Self {
        Self::Input {
            title: title.into(),
            hint: hint.into(),
            input: Input::new(initial),
            done: Box::new(done),
        }
    }

    pub fn secret(
        title: impl Into<String>,
        hint: impl Into<String>,
        done: impl FnOnce(&mut Tui, String) + 'static,
    ) -> Self {
        Self::Input {
            title: title.into(),
            hint: hint.into(),
            input: Input::secret(),
            done: Box::new(done),
        }
    }

    pub fn confirm(
        title: impl Into<String>,
        body: impl Into<String>,
        done: impl FnOnce(&mut Tui) + 'static,
    ) -> Self {
        Self::Confirm {
            title: title.into(),
            body: body.into(),
            scroll: 0,
            done: Box::new(done),
        }
    }

    pub fn select(
        title: impl Into<String>,
        items: Vec<String>,
        done: impl FnOnce(&mut Tui, usize) + 'static,
    ) -> Self {
        Self::Select {
            title: title.into(),
            items,
            filter: Input::default(),
            selected: 0,
            done: Box::new(done),
        }
    }

    pub fn text(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self::Text {
            title: title.into(),
            body: body.into(),
            scroll: 0,
        }
    }

    pub fn key(self, tui: &mut Tui, key: KeyEvent) -> Option<Modal> {
        match self {
            Modal::Input {
                title,
                hint,
                mut input,
                done,
            } => match key.code {
                KeyCode::Esc => None,
                KeyCode::Enter => {
                    done(tui, input.text.trim().to_owned());
                    None
                }
                _ => {
                    input.handle(&key);
                    Some(Modal::Input {
                        title,
                        hint,
                        input,
                        done,
                    })
                }
            },
            Modal::Confirm {
                title,
                body,
                scroll,
                done,
            } => match key.code {
                KeyCode::Char('y' | 'Y') | KeyCode::Enter => {
                    done(tui);
                    None
                }
                KeyCode::Char('n' | 'N') | KeyCode::Esc => None,
                code => Some(Modal::Confirm {
                    title,
                    body,
                    scroll: match code {
                        KeyCode::Up => scroll.saturating_sub(1),
                        KeyCode::Down => scroll.saturating_add(1),
                        KeyCode::PageUp => scroll.saturating_sub(10),
                        KeyCode::PageDown => scroll.saturating_add(10),
                        _ => scroll,
                    },
                    done,
                }),
            },
            Modal::Select {
                title,
                items,
                mut filter,
                mut selected,
                done,
            } => {
                let shown = visible(&items, &filter.text);
                match key.code {
                    KeyCode::Esc => return None,
                    KeyCode::Enter => {
                        if let Some(&index) = shown.get(selected) {
                            done(tui, index);
                            return None;
                        }
                    }
                    KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => {
                        mv(&mut selected, shown.len(), &key);
                    }
                    _ => {
                        if filter.handle(&key) {
                            selected = 0;
                        }
                    }
                }
                Some(Modal::Select {
                    title,
                    items,
                    filter,
                    selected,
                    done,
                })
            }
            Modal::Text {
                title,
                body,
                mut scroll,
            } => match key.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => None,
                KeyCode::Up => {
                    scroll = scroll.saturating_sub(1);
                    Some(Modal::Text {
                        title,
                        body,
                        scroll,
                    })
                }
                KeyCode::Down => Some(Modal::Text {
                    title,
                    body,
                    scroll: scroll.saturating_add(1),
                }),
                KeyCode::PageUp => Some(Modal::Text {
                    title,
                    body,
                    scroll: scroll.saturating_sub(10),
                }),
                KeyCode::PageDown => Some(Modal::Text {
                    title,
                    body,
                    scroll: scroll.saturating_add(10),
                }),
                _ => Some(Modal::Text {
                    title,
                    body,
                    scroll,
                }),
            },
        }
    }

    pub fn draw(&self, frame: &mut Frame) {
        let screen = frame.area();
        match self {
            Modal::Input {
                title, hint, input, ..
            } => {
                let area = centered(
                    screen,
                    70.min(screen.width),
                    5 + u16::from(!hint.is_empty()),
                );
                clear(frame, area);
                let mut lines = vec![Line::raw(""), input.line(true)];
                if !hint.is_empty() {
                    lines.push(Line::styled(hint.clone(), dim()));
                }
                frame.render_widget(
                    Paragraph::new(lines)
                        .block(field(title.clone()).border_style(Style::new().fg(ACCENT))),
                    area,
                );
            }
            Modal::Confirm {
                title,
                body,
                scroll,
                ..
            } => {
                let long = body.lines().count() > 10;
                let width = if long { 100 } else { 64 }.min(screen.width);
                // Borders and padding take six columns; a wrapped line must not hide the keys.
                let inner = usize::from(width.saturating_sub(6)).max(1);
                let rows: usize = body.lines().map(|line| 1 + self::width(line) / inner).sum();
                let lines = rows.min(100) as u16 + 6;
                let area = centered(screen, width, lines.max(5));
                clear(frame, area);
                let border = block(title.clone()).border_style(Style::new().fg(WARN));
                let [text, _, keys] = Layout::vertical([
                    Constraint::Fill(1),
                    Constraint::Length(1),
                    Constraint::Length(1),
                ])
                .areas(border.inner(area));
                frame.render_widget(border, area);
                frame.render_widget(
                    Paragraph::new(body.clone())
                        .wrap(Wrap { trim: false })
                        .scroll((*scroll, 0)),
                    text,
                );
                let mut choices = vec![
                    Span::styled("y", Style::new().fg(GOOD).add_modifier(Modifier::BOLD)),
                    Span::styled(" yes   ", dim()),
                    Span::styled("n", Style::new().fg(BAD).add_modifier(Modifier::BOLD)),
                    Span::styled(" no", dim()),
                ];
                if *scroll > 0 || rows > usize::from(text.height) {
                    choices.push(Span::styled("   ↑↓ PgUp PgDn read all of it", dim()));
                }
                frame.render_widget(Paragraph::new(Line::from(choices)), keys);
            }
            Modal::Select {
                title,
                items,
                filter,
                selected,
                ..
            } => {
                let height =
                    (items.len() as u16 + 8).clamp(10, screen.height.saturating_sub(2).max(10));
                let area = centered(screen, 60.min(screen.width), height);
                clear(frame, area);
                let shown = visible(items, &filter.text);
                let rows = shown.iter().map(|&i| Line::raw(items[i].clone())).collect();
                let [top, rest] =
                    Layout::vertical([Constraint::Length(3), Constraint::Fill(1)]).areas(area);
                frame.render_widget(
                    Paragraph::new(filter.line(true)).block(
                        field(format!("{title} (type to filter)"))
                            .border_style(Style::new().fg(ACCENT)),
                    ),
                    top,
                );
                list(frame, rest, "", rows, *selected);
            }
            Modal::Text {
                title,
                body,
                scroll,
            } => {
                let area = centered(
                    screen,
                    90.min(screen.width),
                    screen.height.saturating_sub(4).max(6),
                );
                clear(frame, area);
                frame.render_widget(
                    Paragraph::new(body.clone())
                        .wrap(Wrap { trim: false })
                        .scroll((*scroll, 0))
                        .block(
                            block(format!("{title} (Esc closes)"))
                                .border_style(Style::new().fg(ACCENT)),
                        ),
                    area,
                );
            }
        }
    }
}
