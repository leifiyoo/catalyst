use crate::{
    app::{Tui, View},
    ui::{self, ACCENT, BAD, Input, Modal, dim},
};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::{Constraint, Layout, Rect},
    prelude::*,
    widgets::{Gauge, Paragraph},
};
use serde_json::{Value, json};

const FRAMEWORKS: [(&str, &str); 4] = [
    ("Paper", "Fast, plugin support (recommended)"),
    ("Purpur", "Paper fork with extra options, plugins"),
    ("Vanilla", "Official Mojang server"),
    ("Fabric", "Lightweight mod loader"),
];

#[derive(Default)]
pub struct Create {
    name: Input,
    framework: usize,
    versions: Vec<String>,
    version: usize,
    loading: bool,
    ram: Input,
    analytics: bool,
    field: usize,
    pub busy: bool,
    progress: Option<(String, f64)>,
    revision: u64,
    max_ram: u64,
    error: Option<String>,
    generation: u64,
}

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Name,
    Framework,
    Version,
    Ram,
    Analytics,
    Submit,
}

impl Create {
    /// Counts on from the previous form, so its late version list can't land in this one.
    pub fn new(system: &Value, previous: &Self) -> Self {
        let max_ram = system["maxRamMB"].as_u64().unwrap_or(4096).max(512);
        Self {
            name: Input::default(),
            ram: Input::new(max_ram.min(2048).to_string()),
            analytics: true,
            max_ram,
            generation: previous.generation,
            ..Self::default()
        }
    }

    fn fields(&self) -> Vec<Field> {
        let mut fields = vec![Field::Name, Field::Framework, Field::Version, Field::Ram];
        if self.framework < 2 {
            fields.push(Field::Analytics);
        }
        fields.push(Field::Submit);
        fields
    }

    fn current(&self) -> Field {
        let fields = self.fields();
        fields[self.field.min(fields.len() - 1)]
    }

    pub fn typing(&self) -> bool {
        !self.busy && matches!(self.current(), Field::Name | Field::Ram)
    }
}

impl Tui {
    pub fn create_enter(&mut self) {
        self.load_versions();
    }

    fn load_versions(&mut self) {
        let create = &mut self.create;
        create.loading = true;
        create.versions.clear();
        create.version = 0;
        create.generation += 1;
        let generation = create.generation;
        let framework = FRAMEWORKS[create.framework].0;
        self.run("listMinecraftVersions", json!([framework]), move |t, r| {
            if t.create.generation != generation {
                return;
            }
            t.create.loading = false;
            match r {
                Ok(Value::Array(versions)) => {
                    t.create.versions = versions
                        .iter()
                        .filter_map(|version| version.as_str().map(str::to_owned))
                        .collect();
                }
                Ok(_) => {}
                Err(error) => t.fail(error),
            }
        });
    }

    pub fn create_tick(&mut self) {
        if !self.create.busy {
            return;
        }
        if let Some((revision, event)) = self
            .app
            .event("serverCreationProgress", self.create.revision)
        {
            self.create.revision = revision;
            self.create.progress = Some((
                ui::text(&event, "message"),
                event["percent"].as_f64().unwrap_or(0.0),
            ));
        }
    }

    pub fn create_key(&mut self, key: KeyEvent) {
        if self.create.busy {
            return;
        }
        let field = self.create.current();
        let count = self.create.fields().len();
        match key.code {
            KeyCode::Esc => {
                self.view = View::Home;
                return;
            }
            KeyCode::Down | KeyCode::Tab => {
                self.create.field = (self.create.field + 1) % count;
                return;
            }
            KeyCode::Up | KeyCode::BackTab => {
                self.create.field = (self.create.field + count - 1) % count;
                return;
            }
            _ => {}
        }
        match field {
            Field::Name => {
                if key.code == KeyCode::Enter {
                    self.create.field += 1;
                } else {
                    self.create.name.handle(&key);
                }
            }
            Field::Ram => match key.code {
                KeyCode::Enter => self.create.field += 1,
                KeyCode::Char(ch) if !ch.is_ascii_digit() => {}
                _ => {
                    self.create.ram.handle(&key);
                }
            },
            Field::Framework => match key.code {
                KeyCode::Enter | KeyCode::Char(' ') => {
                    self.modal = Some(Modal::select(
                        "Framework",
                        FRAMEWORKS
                            .iter()
                            .map(|(name, about)| format!("{name:<8} {about}"))
                            .collect(),
                        |t, index| {
                            if t.create.framework != index {
                                t.create.framework = index;
                                t.load_versions();
                            }
                        },
                    ));
                }
                KeyCode::Left | KeyCode::Right => {
                    let step = if key.code == KeyCode::Left {
                        FRAMEWORKS.len() - 1
                    } else {
                        1
                    };
                    self.create.framework = (self.create.framework + step) % FRAMEWORKS.len();
                    self.load_versions();
                }
                _ => {}
            },
            Field::Version => match key.code {
                KeyCode::Enter | KeyCode::Char(' ') => {
                    if self.create.versions.is_empty() {
                        return;
                    }
                    self.modal = Some(Modal::select(
                        "Minecraft version",
                        self.create.versions.clone(),
                        |t, index| t.create.version = index,
                    ));
                }
                KeyCode::Right => self.create.version = self.create.version.saturating_sub(1),
                KeyCode::Left => {
                    self.create.version =
                        (self.create.version + 1).min(self.create.versions.len().saturating_sub(1))
                }
                _ => {}
            },
            Field::Analytics => {
                if matches!(
                    key.code,
                    KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right
                ) {
                    self.create.analytics = !self.create.analytics;
                }
            }
            Field::Submit => {
                if key.code == KeyCode::Enter {
                    self.submit_create();
                }
            }
        }
    }

    fn submit_create(&mut self) {
        let create = &mut self.create;
        let name = match create.name.text.trim() {
            "" => "My Server".to_owned(),
            typed => typed.to_owned(),
        };
        if name.is_empty() {
            create.error = Some("Give the server a name".into());
            return;
        }
        let Some(version) = create.versions.get(create.version).cloned() else {
            create.error = Some("Choose a Minecraft version".into());
            return;
        };
        let ram: u64 = create.ram.text.parse().unwrap_or(0);
        if ram < 512 {
            create.error = Some("Memory must be at least 512 MB".into());
            return;
        }
        create.error = None;
        create.busy = true;
        create.progress = Some(("Starting…".into(), 0.0));
        let analytics = create.framework < 2 && create.analytics;
        let args = json!([{
            "name": name, "framework": FRAMEWORKS[create.framework].0, "version": version,
            "ramMB": ram, "enableAnalytics": analytics,
        }]);
        self.create.revision = self.app.event_revision("serverCreationProgress");
        self.run("createServer", args, |t, r| {
            t.create.busy = false;
            match r {
                Ok(value) => {
                    let id = ui::text(&value["server"], "id");
                    t.notify("Created");
                    t.refresh();
                    t.open_server(&id);
                }
                Err(error) => t.create.error = Some(error),
            }
        });
    }

    pub fn create_draw(&mut self, frame: &mut Frame, area: Rect) {
        let [form, bottom] =
            Layout::vertical([Constraint::Length(16), Constraint::Fill(1)]).areas(area);
        let create = &self.create;
        let current = create.current();
        let marker = |field: Field| {
            if field == current && !create.busy {
                Span::styled("▸ ", Style::new().fg(ACCENT))
            } else {
                Span::raw("  ")
            }
        };
        let label = |text: &str| Span::styled(format!("{text:<14}"), dim());
        let version = if create.loading {
            "loading…".to_owned()
        } else {
            create
                .versions
                .get(create.version)
                .cloned()
                .unwrap_or_else(|| "none available".into())
        };
        let mut lines = vec![
            Line::from(vec![marker(Field::Name), label("Name"), Span::raw("")])
                .patch_style(Style::new()),
        ];
        if create.name.text.is_empty() {
            if current == Field::Name {
                lines[0].spans.push(Span::styled(
                    " ",
                    Style::new().add_modifier(Modifier::REVERSED),
                ));
            }
            lines[0].spans.push(Span::styled("My Server", dim()));
        } else {
            let name_line = create.name.line(current == Field::Name);
            lines[0].spans.extend(name_line.spans);
        }
        lines.push(Line::from(vec![
            marker(Field::Framework),
            label("Framework"),
            Span::styled(
                format!("◂ {} ▸", FRAMEWORKS[create.framework].0),
                ui::bold(),
            ),
            Span::styled(format!("  {}", FRAMEWORKS[create.framework].1), dim()),
        ]));
        lines.push(Line::from(vec![
            marker(Field::Version),
            label("Version"),
            Span::styled(format!("◂ {version} ▸"), ui::bold()),
            Span::styled("  Enter to search the list", dim()),
        ]));
        let mut ram = vec![marker(Field::Ram), label("Memory (MB)")];
        ram.extend(create.ram.line(current == Field::Ram).spans);
        ram.push(Span::styled(
            format!(
                "   = {:.1} GB, max {:.1} GB",
                create.ram.text.parse::<f64>().unwrap_or(0.0) / 1024.0,
                create.max_ram as f64 / 1024.0
            ),
            dim(),
        ));
        lines.push(Line::from(ram));
        if create.framework < 2 {
            lines.push(Line::from(vec![
                marker(Field::Analytics),
                label("Analytics"),
                Span::raw(if create.analytics {
                    "[x] install the CatalystAnalytics plugin"
                } else {
                    "[ ] install the CatalystAnalytics plugin"
                }),
            ]));
        }
        lines.push(Line::raw(""));
        lines.push(Line::from(vec![
            marker(Field::Submit),
            Span::styled(
                if create.busy {
                    " Creating… "
                } else {
                    " Create server "
                },
                if current == Field::Submit {
                    Style::new()
                        .fg(ui::ON_ACCENT)
                        .bg(ACCENT)
                        .add_modifier(Modifier::BOLD)
                } else {
                    ui::bold()
                },
            ),
        ]));
        if let Some(error) = &create.error {
            lines.push(Line::raw(""));
            lines.push(Line::styled(error.clone(), Style::new().fg(BAD)));
        }
        frame.render_widget(Paragraph::new(lines).block(ui::block("New server")), form);
        if let Some((message, percent)) = &create.progress
            && create.busy
        {
            let [gauge, _] =
                Layout::vertical([Constraint::Length(3), Constraint::Fill(1)]).areas(bottom);
            frame.render_widget(
                Gauge::default()
                    .block(ui::field(message.clone()))
                    .gauge_style(Style::new().fg(ACCENT))
                    .percent(percent.clamp(0.0, 100.0) as u16),
                gauge,
            );
        }
    }
}
