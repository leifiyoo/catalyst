use crate::{
    app::{Tui, View},
    home::truncate,
    server::Tab,
    ui::{self, ACCENT, Input, Modal, dim, list},
};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::{Constraint, Layout, Rect},
    prelude::*,
    widgets::{Paragraph, Tabs},
};
use serde_json::{Value, json};
use std::sync::Arc;

const PAGE: u64 = 25;

#[derive(Default)]
pub struct Content {
    installed_mode: bool,
    query: Input,
    searching: bool,
    results: Vec<Value>,
    total: u64,
    page: u64,
    selected: usize,
    installed: Vec<Value>,
    installed_selected: usize,
    loading: bool,
    error: Option<String>,
    lookup: Option<Arc<()>>,
    request: u64,
}

impl Content {
    pub fn typing(&self) -> bool {
        self.searching
    }

    pub fn leave(&mut self) {
        self.lookup = None;
    }
}

struct Target {
    id: String,
    kind: &'static str,
    loader: &'static str,
    version: String,
}

impl Tui {
    fn content_target(&self) -> Option<Target> {
        let id = self.sid();
        let record = self.record(&id)?;
        let (kind, loader) = match ui::text(record, "framework").as_str() {
            "Paper" | "Purpur" => ("plugin", "paper"),
            "Fabric" => ("mod", "fabric"),
            "Forge" => ("mod", "forge"),
            _ => return None,
        };
        Some(Target {
            id,
            kind,
            loader,
            version: ui::text(record, "version"),
        })
    }

    pub fn content_enter(&mut self) {
        self.content_installed();
        self.content_search(0);
    }

    fn content_installed(&mut self) {
        let Some(target) = self.content_target() else {
            return;
        };
        let id = target.id.clone();
        self.load(
            "listModrinthInstalls",
            json!([target.id, target.kind]),
            move |t, r| {
                if let (Ok(Value::Array(items)), Some(s)) =
                    (r, t.server.as_mut().filter(|s| s.id == id))
                {
                    s.content.installed = items;
                    s.content.installed_selected = s
                        .content
                        .installed_selected
                        .min(s.content.installed.len().saturating_sub(1));
                }
            },
        );
    }

    fn content_search(&mut self, page: u64) {
        let Some(target) = self.content_target() else {
            return;
        };
        let Some(server) = self.server.as_mut() else {
            return;
        };
        let content = &mut server.content;
        content.loading = true;
        content.error = None;
        content.page = page;
        content.request += 1;
        let request = content.request;
        let query = content.query.text.trim().to_owned();
        let id = target.id.clone();
        let args = json!([{
            "query": query, "projectType": target.kind, "loader": target.loader,
            "gameVersion": target.version, "limit": PAGE, "offset": page * PAGE, "sort": "relevance",
        }]);
        self.run("searchModrinth", args, move |t, r| {
            if let Some(s) = t
                .server
                .as_mut()
                .filter(|s| s.id == id && s.content.request == request)
            {
                s.content.loading = false;
                match r {
                    Ok(value) => {
                        s.content.results = value["hits"].as_array().cloned().unwrap_or_default();
                        s.content.total = value["totalHits"].as_u64().unwrap_or(0);
                        s.content.selected = 0;
                    }
                    Err(error) => s.content.error = Some(error),
                }
            }
        });
    }

    fn content_install(&mut self, target: Target, hit: Value, version: Option<String>) {
        let mut request = json!({
            "projectId": ui::text(&hit, "projectId"), "projectType": target.kind, "loader": target.loader,
            "gameVersion": target.version, "title": ui::text(&hit, "title"), "slug": ui::text(&hit, "slug"),
            "iconUrl": hit["iconUrl"],
        });
        if let Some(version) = version {
            request["versionId"] = json!(version);
        }
        self.notify(format!("Installing {}…", ui::text(&hit, "title")));
        self.run(
            "installModrinthProject",
            json!([target.id, request]),
            move |t, r| {
                t.report(r, "Installed");
                if t.sid() == target.id {
                    t.content_installed();
                }
            },
        );
    }

    pub fn content_key(&mut self, key: &KeyEvent) -> bool {
        let Some(target) = self.content_target() else {
            return false;
        };
        let Some(server) = self.server.as_mut() else {
            return false;
        };
        let content = &mut server.content;
        if content.searching {
            match key.code {
                KeyCode::Esc => content.searching = false,
                KeyCode::Enter => {
                    content.searching = false;
                    self.content_search(0);
                }
                KeyCode::Tab | KeyCode::BackTab => return false,
                _ => {
                    content.query.handle(key);
                }
            }
            return true;
        }
        match key.code {
            KeyCode::Char('m') => {
                content.installed_mode = !content.installed_mode;
                return true;
            }
            KeyCode::Char('r') => {
                self.content_enter();
                return true;
            }
            _ => {}
        }
        if content.installed_mode {
            let len = content.installed.len();
            if ui::mv(&mut content.installed_selected, len, key) {
                return true;
            }
            let Some(entry) = content.installed.get(content.installed_selected).cloned() else {
                return false;
            };
            let project = ui::text(&entry, "projectId");
            match key.code {
                KeyCode::Char('u') => {
                    self.notify("Checking…");
                    self.run(
                        "updateModrinthInstall",
                        json!([target.id, {"projectId": project, "loader": target.loader, "gameVersion": target.version}]),
                        |t, r| match r {
                            Ok(v) if v["updated"].as_bool() == Some(true) => {
                                t.notify("Updated");
                                t.content_installed();
                            }
                            Ok(_) => t.notify("Up to date"),
                            Err(error) => t.fail(error),
                        },
                    );
                }
                KeyCode::Char('d') | KeyCode::Delete => {
                    let title = ui::text(&entry, "title");
                    self.modal = Some(Modal::confirm(
                        "Remove",
                        format!("Remove {title}?"),
                        move |t| {
                            t.run(
                                "removeModrinthInstall",
                                json!([target.id, project]),
                                |t, r| {
                                    t.report(r, "Removed");
                                    t.content_installed();
                                },
                            );
                        },
                    ));
                }
                _ => return false,
            }
            return true;
        }
        let len = content.results.len();
        if ui::mv(&mut content.selected, len, key) {
            return true;
        }
        let hit = content.results.get(content.selected).cloned();
        match key.code {
            KeyCode::Char('/') | KeyCode::Char('s') => content.searching = true,
            KeyCode::Char(']') if (content.page + 1) * PAGE < content.total => {
                let page = content.page + 1;
                self.content_search(page);
            }
            KeyCode::Char('[') if content.page > 0 => {
                let page = content.page - 1;
                self.content_search(page);
            }
            KeyCode::Enter => {
                let Some(hit) = hit else { return true };
                let project = ui::text(&hit, "projectId");
                let lookup = Arc::new(());
                content.lookup = Some(lookup.clone());
                self.notify("Loading…");
                self.run(
                    "listModrinthVersions",
                    json!([project, target.loader, target.version]),
                    move |t, r| {
                        let Some(s) = t.server.as_mut().filter(|s| {
                            t.view == View::Server
                                && s.tab == Tab::Content
                                && s.id == target.id
                                && s.content
                                    .lookup
                                    .as_ref()
                                    .is_some_and(|id| Arc::ptr_eq(id, &lookup))
                        }) else {
                            return;
                        };
                        s.content.leave();
                        if t.modal.is_some() {
                            return;
                        }
                        match r {
                            Ok(Value::Array(versions)) if !versions.is_empty() => {
                                let mut labels = vec!["Latest compatible version".to_owned()];
                                labels.extend(versions.iter().map(|v| {
                                    format!(
                                        "{}  [{}]  {}",
                                        ui::text(v, "versionNumber"),
                                        ui::text(v, "versionType"),
                                        ui::text(v, "fileName")
                                    )
                                }));
                                t.modal = Some(Modal::select(
                                    format!("Install {}", ui::text(&hit, "title")),
                                    labels,
                                    move |t, index| {
                                        let version = index
                                            .checked_sub(1)
                                            .map(|i| ui::text(&versions[i], "id"));
                                        t.content_install(target, hit, version);
                                    },
                                ));
                            }
                            Ok(_) => t.fail("No compatible version"),
                            Err(error) => t.fail(error),
                        }
                    },
                );
            }
            _ => return false,
        }
        true
    }

    pub fn content_draw(&mut self, frame: &mut Frame, area: Rect) {
        let Some(server) = self.server.as_ref() else {
            return;
        };
        let content = &server.content;
        let [tabs, search, body] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(if content.installed_mode { 0 } else { 3 }),
            Constraint::Fill(1),
        ])
        .areas(area);
        frame.render_widget(
            Tabs::new(vec![
                "Browse Modrinth".to_owned(),
                format!("Installed ({})", content.installed.len()),
            ])
            .select(usize::from(content.installed_mode))
            .highlight_style(
                Style::new()
                    .fg(ACCENT)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            )
            .style(dim()),
            tabs,
        );
        if content.installed_mode {
            if content.installed.is_empty() {
                ui::notice(
                    frame,
                    "Installed",
                    "Nothing installed yet. Switch to Browse (m) and press Enter on an entry.",
                    body,
                );
                return;
            }
            let rows = content
                .installed
                .iter()
                .map(|entry| {
                    Line::from(vec![
                        Span::styled(
                            format!("{:<34}", truncate(&ui::text(entry, "title"), 33)),
                            ui::bold(),
                        ),
                        Span::styled(
                            {
                                let version = ui::text(entry, "versionNumber");
                                if version.is_empty() {
                                    ui::text(entry, "fileName")
                                } else {
                                    version
                                }
                            },
                            dim(),
                        ),
                    ])
                })
                .collect();
            list(frame, body, "Installed", rows, content.installed_selected);
            return;
        }
        let line = if content.searching || !content.query.text.is_empty() {
            content.query.line(content.searching)
        } else {
            Line::styled("press / to search", dim())
        };
        frame.render_widget(Paragraph::new(line).block(ui::field("Search")), search);
        if content.loading {
            ui::notice(frame, "Results", "Searching…", body);
        } else if let Some(error) = &content.error {
            ui::notice(frame, "Results", error, body);
        } else if content.results.is_empty() {
            ui::notice(frame, "Results", "No results.", body);
        } else {
            let rows = content
                .results
                .iter()
                .map(|hit| {
                    Line::from(vec![
                        Span::styled(
                            format!("{:<28}", truncate(&ui::text(hit, "title"), 27)),
                            ui::bold(),
                        ),
                        Span::styled(
                            format!(
                                "{:>11} downloads  ",
                                download_count(hit["downloads"].as_u64().unwrap_or(0))
                            ),
                            Style::new().fg(ACCENT),
                        ),
                        Span::styled(truncate(&ui::text(hit, "description"), 70), dim()),
                    ])
                })
                .collect();
            list(
                frame,
                body,
                &format!(
                    "Results · page {} of {} ([ ] to page)",
                    content.page + 1,
                    content.total.div_ceil(PAGE).max(1)
                ),
                rows,
                content.selected,
            );
        }
    }
}

fn download_count(value: u64) -> String {
    let digits = value.to_string();
    let mut count = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.bytes().enumerate() {
        if index != 0 && (digits.len() - index).is_multiple_of(3) {
            count.push(',');
        }
        count.push(char::from(digit));
    }
    count
}
