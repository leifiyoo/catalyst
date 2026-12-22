mod browse;
mod changes;
mod installed;
mod view;

mod install;
mod project;

use std::{collections::HashMap, sync::Arc};

use catalyst::App as Backend;
use gpui_kit::{
    component::{
        Disableable, Icon, IconName, IndexPath, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
        select::{Select, SelectEvent, SelectState},
    },
    prelude::FluentBuilder as _,
    *,
};
use serde_json::{Value, json};

use super::{
    design::{
        Metrics, Palette, TypeRole, capsule, column, error, faded, row, scroll, soft_capsule, text,
        typography,
    },
    motion, run,
    segmented::segmented,
};
pub(super) use project::remote_image;
use project::{Details, Project, avatar};

const PAGE_SIZE: u64 = 20;
/// Project pages (with their readme) kept for going back and forth.
const MAX_PROJECTS: usize = 32;
const SORTS: [(&str, &str); 4] = [
    ("Relevance", "relevance"),
    ("Downloads", "downloads"),
    ("Recently Updated", "updated"),
    ("Newest", "newest"),
];
const FILTERS: [&str; 3] = [
    "This Server",
    "Any Minecraft Version",
    "All Loaders and Versions",
];
type Choice = Entity<SelectState<Vec<&'static str>>>;

#[derive(Clone)]
struct Server {
    id: String,
    kind: &'static str,
    loader: &'static str,
    framework: String,
    version: String,
}

impl Server {
    fn from_record(record: &Value) -> Option<Self> {
        let framework = text(record, "framework");
        let (kind, loader) = match framework {
            "Paper" | "Purpur" => ("plugin", "paper"),
            "Fabric" => ("mod", "fabric"),
            "Forge" => ("mod", "forge"),
            _ => return None,
        };
        Some(Self {
            id: text(record, "id").into(),
            kind,
            loader,
            framework: framework.into(),
            version: text(record, "version").into(),
        })
    }
}

#[derive(Clone)]
struct Search {
    query: String,
    page: u64,
    sort: &'static str,
    filter: &'static str,
}

#[derive(Clone, Copy)]
enum Change {
    Install,
    Update,
    Remove,
}

impl Change {
    fn action(self) -> &'static str {
        match self {
            Self::Install => "installModrinthProject",
            Self::Update => "updateModrinthInstall",
            Self::Remove => "removeModrinthInstall",
        }
    }

    fn verb(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Update => "update",
            Self::Remove => "remove",
        }
    }

    fn busy(self) -> &'static str {
        match self {
            Self::Install => "Installing…",
            Self::Update => "Updating…",
            Self::Remove => "Removing…",
        }
    }
}

pub struct Catalog {
    app: Arc<Backend>,
    server: Option<Server>,
    query: Entity<InputState>,
    sort: Choice,
    filter: Choice,
    search: Option<(Search, Value)>,
    search_error: Option<(Search, String)>,
    searching: bool,
    browse_scroll: ScrollHandle,
    installs: Option<Vec<Value>>,
    installed_error: Option<String>,
    checking_installs: bool,
    install_scroll: ScrollHandle,
    detail_scroll: ScrollHandle,
    show_installed: bool,
    projects: HashMap<String, Option<Result<Details, String>>>,
    active: Option<Project>,
    gallery: usize,
    changing: Option<(Change, String)>,
    feedback: Option<Result<String, String>>,
    selected_install: Option<String>,
}

impl Catalog {
    /// What the content page shows, for the assistant.
    pub(super) fn describe(&self) -> String {
        match &self.active {
            Some(project) => format!("the Modrinth page of \"{}\"", project.title),
            None if self.show_installed => "the list of installed plugins/mods".into(),
            None => "Explore, searching Modrinth for plugins/mods".into(),
        }
    }

    /// Leaves an open project page for the list; false when none was open.
    pub(super) fn close_detail(&mut self, cx: &mut Context<Self>) -> bool {
        if self.active.take().is_none() {
            return false;
        }
        cx.notify();
        true
    }
}

impl Catalog {
    pub fn new(
        app: Arc<Backend>,
        server: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search…"));
        let sort = cx.new(|cx| {
            SelectState::new(
                SORTS.map(|(label, _)| label).to_vec(),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let filter =
            cx.new(|cx| SelectState::new(FILTERS.to_vec(), Some(IndexPath::new(0)), window, cx));
        cx.subscribe_in(&query, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit_search(window, cx);
            }
        })
        .detach();
        for choice in [&sort, &filter] {
            cx.subscribe_in(choice, window, |this, _, event, window, cx| {
                if matches!(event, SelectEvent::Confirm(Some(_))) {
                    this.submit_search(window, cx);
                }
            })
            .detach();
        }
        let mut this = Self {
            app,
            server: Server::from_record(server),
            query,
            sort,
            filter,
            search: None,
            search_error: None,
            searching: false,
            browse_scroll: ScrollHandle::new(),
            installs: None,
            installed_error: None,
            checking_installs: false,
            install_scroll: ScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
            show_installed: false,
            projects: HashMap::new(),
            active: None,
            gallery: 0,
            changing: None,
            feedback: None,
            selected_install: None,
        };
        if this.server.is_some() {
            this.submit_search(window, cx);
            this.refresh_installs(window, cx);
        }
        this
    }

    fn submit_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let label = self
            .sort
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or(SORTS[0].0);
        let sort = SORTS
            .iter()
            .find(|item| item.0 == label)
            .map_or(SORTS[0].1, |item| item.1);
        let query = self.query.read(cx).value().trim().to_owned();
        let filter = self
            .filter
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or(FILTERS[0]);
        self.search(
            Search {
                query,
                page: 0,
                sort,
                filter,
            },
            window,
            cx,
        );
    }

    fn search(&mut self, request: Search, window: &mut Window, cx: &mut Context<Self>) {
        if self.searching {
            return;
        }
        let Some(server) = &self.server else { return };
        let args = json!([{
            "query": request.query, "projectType": server.kind,
            "loader": (request.filter != FILTERS[2]).then_some(server.loader),
            "gameVersion": (request.filter == FILTERS[0]).then_some(&server.version),
            "limit": PAGE_SIZE, "offset": request.page * PAGE_SIZE, "sort": request.sort,
        }]);
        self.searching = true;
        self.search_error = None;
        run(
            self.app.clone(),
            "searchModrinth",
            args,
            window,
            cx,
            move |this, data, _, cx| {
                this.searching = false;
                match data {
                    Ok(data) => {
                        this.search = Some((request, data));
                        this.browse_scroll.set_offset(point(px(0.), px(0.)));
                    }
                    Err(error) => this.search_error = Some((request, error)),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn refresh_installs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.checking_installs || self.changing.is_some() {
            return;
        }
        let Some(server) = &self.server else { return };
        let args = json!([server.id, server.kind]);
        self.checking_installs = true;
        self.installed_error = None;
        run(
            self.app.clone(),
            "listModrinthInstalls",
            args,
            window,
            cx,
            |this, result, _, cx| {
                this.checking_installs = false;
                match result {
                    Ok(Value::Array(entries)) => this.installs = Some(entries),
                    Ok(_) => {
                        this.installed_error =
                            Some("Modrinth returned an invalid installed list.".into())
                    }
                    Err(error) => this.installed_error = Some(error),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn show_project(&mut self, project: Project, window: &mut Window, cx: &mut Context<Self>) {
        let id = project.id.clone();
        self.active = Some(project);
        self.gallery = 0;
        self.detail_scroll.set_offset(point(px(0.), px(0.)));
        // Opening a project again retries details that failed to load.
        if matches!(self.projects.get(&id), None | Some(Some(Err(_)))) {
            if self.projects.len() >= MAX_PROJECTS {
                self.projects.retain(|_, details| details.is_none());
            }
            self.load_details(id, window, cx);
        }
        cx.notify();
    }

    fn load_details(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.projects.insert(id.clone(), None);
        run(
            self.app.clone(),
            "getModrinthProject",
            json!([id]),
            window,
            cx,
            move |this, result, _, cx| {
                this.projects.insert(id, Some(result.map(Details::new)));
                cx.notify();
            },
        );
        cx.notify();
    }

    fn installed(&self, id: &str) -> bool {
        self.entries()
            .iter()
            .any(|entry| text(entry, "projectId") == id)
    }

    fn entries(&self) -> &[Value] {
        self.installs.as_deref().unwrap_or_default()
    }

    /// A quick re-check of a known list stays silent so the page doesn't jump.
    fn installs_notice(&self) -> bool {
        self.installed_error.is_some() || (self.checking_installs && self.installs.is_none())
    }

    fn can_change(&self) -> bool {
        self.installs.is_some()
            && self.installed_error.is_none()
            && !self.checking_installs
            && self.changing.is_none()
    }
}

fn rows(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn date(value: &str) -> &str {
    value.split_once('T').map_or(value, |(date, _)| date)
}
