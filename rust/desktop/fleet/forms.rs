mod view;

use crate::desktop::tray::TrayExt;

use std::{
    cell::Cell,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use catalyst::App;
use gpui_kit::component::{
    Disableable, Icon, IconName, WindowExt,
    button::{Button, ButtonVariants},
    checkbox::Checkbox,
    dialog::DialogId,
    input::{Input, InputEvent, InputState},
    progress::Progress,
};
use gpui_kit::{prelude::*, *};
use serde_json::{Value, json};

use super::super::{
    design::{Metrics, Palette, TypeRole, capsule, column, row, scroll, text, typography},
    run,
};

const SOFTWARE: [&str; 5] = ["Paper", "Purpur", "Fabric", "Forge", "Vanilla"];

pub(super) enum Operation {
    Create,
    Import(String),
    Rename(String, String),
    Delete(String, String),
}

impl Operation {
    fn title(&self) -> &'static str {
        match self {
            Self::Create => "Create Server",
            Self::Import(_) => "Import Server",
            Self::Rename(..) => "Rename Server",
            Self::Delete(..) => "Delete Server?",
        }
    }

    fn action_label(&self) -> &'static str {
        match self {
            Self::Delete(..) => "Delete Server",
            Self::Rename(..) => "Save Name",
            _ => self.title(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Software,
    Version,
    Setup,
}

impl Step {
    const ALL: [Self; 3] = [Self::Software, Self::Version, Self::Setup];

    fn previous(self) -> Option<Self> {
        match self {
            Self::Software => None,
            Self::Version => Some(Self::Software),
            Self::Setup => Some(Self::Version),
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Software => "Choose Software",
            Self::Version => "Minecraft Version",
            Self::Setup => "Name and Memory",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Name,
    Version,
    Memory,
}

enum Load<T> {
    Loading,
    Ready(T),
    Failed(String),
}

type Done = Box<dyn FnOnce(String, &mut gpui_kit::App)>;

pub(super) struct Editor {
    app: Arc<App>,
    operation: Operation,
    name: Option<Entity<InputState>>,
    create: Option<Create>,
    busy: bool,
    invalid: Option<Field>,
    problem: Option<String>,
    done: Option<Done>,
    dialog: Option<DialogId>,
}

struct Create {
    step: Step,
    label_changed_at: Option<Instant>,
    software: &'static str,
    software_focus: FocusHandle,
    version: Entity<InputState>,
    query: Entity<InputState>,
    ram: Entity<InputState>,
    catalog: Load<Vec<String>>,
    catalog_request: u64,
    limit: Load<u64>,
    analytics: bool,
    eula: bool,
    progress: Option<Value>,
    progress_task: Option<Task<()>>,
}

impl Editor {
    pub(super) fn open(
        app: Arc<App>,
        operation: Operation,
        window: &mut Window,
        cx: &mut gpui_kit::App,
        done: impl FnOnce(String, &mut gpui_kit::App) + 'static,
    ) {
        let title = operation.title();
        let creating = matches!(operation, Operation::Create);
        let view = cx.new(|cx| {
            let initial = match &operation {
                Operation::Create => Some(""),
                Operation::Import(path) => Some(
                    Path::new(path)
                        .file_stem()
                        .and_then(|name| name.to_str())
                        .unwrap_or("Imported server"),
                ),
                Operation::Rename(_, name) => Some(name.as_str()),
                Operation::Delete(..) => None,
            };
            let name = initial.map(|value| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder("My Minecraft Server")
                        .default_value(value.to_owned())
                })
            });
            if let Some(name) = &name {
                Self::watch(name, Field::Name, window, cx);
            }
            let create = creating.then(|| {
                let version = cx.new(|cx| InputState::new(window, cx).placeholder("1.21.11"));
                let query =
                    cx.new(|cx| InputState::new(window, cx).placeholder("Filter Versions…"));
                let ram = cx.new(|cx| InputState::new(window, cx).default_value("4096"));
                Self::watch(&version, Field::Version, window, cx);
                Self::watch(&ram, Field::Memory, window, cx);
                cx.subscribe(&query, |_, _, event, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                })
                .detach();
                Create {
                    step: Step::Software,
                    label_changed_at: None,
                    software: "Paper",
                    software_focus: cx.focus_handle(),
                    version,
                    query,
                    ram,
                    catalog: Load::Loading,
                    catalog_request: 0,
                    limit: Load::Loading,
                    analytics: true,
                    eula: false,
                    progress: None,
                    progress_task: None,
                }
            });
            Self {
                app,
                operation,
                name,
                create,
                busy: false,
                invalid: None,
                problem: None,
                done: Some(Box::new(done)),
                dialog: None,
            }
        });
        if creating {
            view.update(cx, |this, cx| {
                this.load_versions(window, cx);
                this.load_memory(window, cx);
            });
        }
        let initial_focus = Cell::new(true);
        let editor = view.clone();
        let dialog = window.open_tray(cx, move |dialog, window, cx| {
            if initial_focus.replace(false) {
                let editor = view.read(cx);
                let focus = editor
                    .create
                    .as_ref()
                    .map(|create| create.software_focus.clone())
                    .or_else(|| editor.name.as_ref().map(|input| input.focus_handle(cx)));
                if let Some(focus) = focus {
                    focus.focus(window, cx);
                }
            }
            dialog
                .when(!creating, |dialog| dialog.title(title))
                .width(px(if creating { 540. } else { 448. }))
                .overlay_closable(false)
                .close_button(false)
                .keyboard(false)
                .child(view.clone())
        });
        editor.update(cx, |this, _| this.dialog = Some(dialog));
    }

    fn watch(
        input: &Entity<InputState>,
        field: Field,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe_in(
            input,
            window,
            move |this, _, event, window, cx| match event {
                InputEvent::Change => {
                    if !this.busy {
                        this.problem = None;
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } if field == Field::Name && this.create.is_some() => {
                    this.focus_field(Field::Memory, window, cx);
                }
                InputEvent::PressEnter { .. } => this.primary(window, cx),
                _ => {}
            },
        )
        .detach();
    }

    fn focus_field(&self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        let input = match field {
            Field::Name => self.name.as_ref(),
            Field::Version => self.create.as_ref().map(|create| &create.version),
            Field::Memory => self
                .create
                .as_ref()
                .and_then(|create| matches!(create.limit, Load::Ready(_)).then_some(&create.ram)),
        };
        if let Some(input) = input {
            input.focus_handle(cx).focus(window, cx);
        }
    }

    fn move_to(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        let create = self
            .create
            .as_mut()
            .expect("create editor has create fields");
        if (create.step == Step::Setup) != (step == Step::Setup) {
            create.label_changed_at = Some(Instant::now());
        }
        create.step = step;
        self.invalid = None;
        self.problem = None;
        match step {
            Step::Software => create.software_focus.focus(window, cx),
            Step::Version => self.focus_field(Field::Version, window, cx),
            Step::Setup => self.focus_field(Field::Name, window, cx),
        }
        cx.notify();
    }

    fn leading(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        match self
            .create
            .as_ref()
            .and_then(|create| create.step.previous())
        {
            Some(step) => self.move_to(step, window, cx),
            None => self.close(window, cx),
        }
    }

    /// Closes this editor and nothing else: the prompt to quit Catalyst can be open above it.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = self.dialog.take() {
            window.close_dialog_by_id(dialog, cx);
        }
    }

    fn primary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        match self.create.as_ref().map(|create| create.step) {
            Some(Step::Software) => self.move_to(Step::Version, window, cx),
            Some(Step::Version) => {
                if self.version(cx).is_ok() {
                    self.move_to(Step::Setup, window, cx);
                } else {
                    self.show_invalid(Field::Version, window, cx);
                }
            }
            Some(Step::Setup) | None => self.submit(window, cx),
        }
    }

    fn show_invalid(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        self.invalid = Some(field);
        self.problem = None;
        self.focus_field(field, window, cx);
        cx.notify();
    }

    fn software(&mut self, software: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(create) = &mut self.create else {
            return;
        };
        if self.busy || software == "Forge" || create.software == software {
            return;
        }
        create.software = software;
        create
            .query
            .update(cx, |state, cx| state.set_value("", window, cx));
        create
            .version
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.problem = None;
        self.load_versions(window, cx);
    }

    fn load_versions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(create) = &mut self.create else {
            return;
        };
        create.catalog_request = create.catalog_request.wrapping_add(1);
        let request = create.catalog_request;
        create.catalog = Load::Loading;
        cx.notify();
        run(
            self.app.clone(),
            "listMinecraftVersions",
            json!([create.software]),
            window,
            cx,
            move |this, result, window, cx| {
                let Some(create) = &mut this.create else {
                    return;
                };
                if request != create.catalog_request {
                    return;
                }
                create.catalog = match result.and_then(|data| {
                    serde_json::from_value::<Vec<String>>(data)
                        .map_err(|_| "Couldn't read the version list.".to_owned())
                }) {
                    Ok(versions) if versions.is_empty() => {
                        Load::Failed("No versions were returned.".to_owned())
                    }
                    Ok(versions) => {
                        if create.version.read(cx).value().trim().is_empty() && !this.busy {
                            create.version.update(cx, |state, cx| {
                                state.set_value(versions[0].as_str(), window, cx)
                            });
                        }
                        Load::Ready(versions)
                    }
                    Err(problem) => Load::Failed(problem),
                };
                cx.notify();
            },
        );
    }

    fn load_memory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(create) = &mut self.create else {
            return;
        };
        create.limit = Load::Loading;
        cx.notify();
        run(
            self.app.clone(),
            "getSystemInfo",
            json!([]),
            window,
            cx,
            |this, result, window, cx| {
                let Some(create) = &mut this.create else {
                    return;
                };
                create.limit = match result.and_then(|data| {
                    data["maxRamMB"]
                        .as_u64()
                        .filter(|max| *max >= 512)
                        .ok_or_else(|| "Couldn't read the system memory limit.".to_owned())
                }) {
                    Ok(max) => {
                        if create.ram.read(cx).value().trim() == "4096" && max < 4096 {
                            create.ram.update(cx, |state, cx| {
                                state.set_value(max.to_string(), window, cx)
                            });
                        }
                        Load::Ready(max)
                    }
                    Err(problem) => Load::Failed(problem),
                };
                cx.notify();
            },
        );
    }

    fn name(&self, cx: &gpui_kit::App) -> Result<SharedString, &'static str> {
        let name = self
            .name
            .as_ref()
            .expect("named server editor")
            .read(cx)
            .value();
        if name.trim().is_empty() {
            Err("Enter a server name.")
        } else {
            Ok(name)
        }
    }

    fn version(&self, cx: &gpui_kit::App) -> Result<SharedString, &'static str> {
        let create = self
            .create
            .as_ref()
            .expect("create editor has create fields");
        let version = create.version.read(cx).value();
        if version.trim().is_empty() {
            Err("Enter a Minecraft version or choose one from the list.")
        } else {
            Ok(version)
        }
    }

    fn heap(&self, cx: &gpui_kit::App) -> Result<u64, String> {
        let create = self
            .create
            .as_ref()
            .expect("create editor has create fields");
        let Load::Ready(max) = create.limit else {
            return Err("Check available memory before creating a server.".to_owned());
        };
        create
            .ram
            .read(cx)
            .value()
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|ram| (512..=max).contains(ram))
            .ok_or_else(|| format!("Enter a whole number from 512 to {max} MB for the Java heap."))
    }

    fn request(&self, cx: &gpui_kit::App) -> Result<(&'static str, Value, String), Field> {
        if let Operation::Delete(id, name) = &self.operation {
            return Ok(("deleteServer", json!([id]), format!("Deleted {name}.")));
        }
        let name = self.name(cx).map_err(|_| Field::Name)?;
        let name = name.trim();
        Ok(match &self.operation {
            Operation::Create => {
                let create = self
                    .create
                    .as_ref()
                    .expect("create editor has create fields");
                let version = self.version(cx).map_err(|_| Field::Version)?;
                let ram = self.heap(cx).map_err(|_| Field::Memory)?;
                (
                    "createServer",
                    json!([{
                        "name": name, "framework": create.software, "version": version.trim(),
                        "ramMB": ram, "enableAnalytics": create.analytics && matches!(create.software, "Paper" | "Purpur")
                    }]),
                    format!("Created {name}."),
                )
            }
            Operation::Import(path) => (
                "importServer",
                json!([path, name]),
                format!("Imported {name}."),
            ),
            Operation::Rename(id, _) => (
                "updateServerSettings",
                json!([id, {"name": name}]),
                format!("Renamed server to {name}."),
            ),
            Operation::Delete(..) => unreachable!("handled above"),
        })
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let (action, args, message) = match self.request(cx) {
            Ok(request) => request,
            Err(field) => {
                self.show_invalid(field, window, cx);
                return;
            }
        };
        self.invalid = None;
        self.problem = None;
        self.busy = true;
        if let Some(create) = &mut self.create {
            let app = self.app.clone();
            let mut revision = app.event_revision("serverCreationProgress");
            let executor = cx.background_executor().clone();
            create.progress = None;
            create.progress_task = Some(cx.spawn(async move |view, cx| {
                loop {
                    executor.timer(Duration::from_millis(120)).await;
                    if let Some((next_revision, progress)) =
                        app.event("serverCreationProgress", revision)
                    {
                        revision = next_revision;
                        if view
                            .update(cx, |this, cx| {
                                if let Some(create) = &mut this.create {
                                    create.progress = Some(progress);
                                    cx.notify();
                                }
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            }));
        }
        cx.notify();
        run(
            self.app.clone(),
            action,
            args,
            window,
            cx,
            move |this, result, window, cx| {
                this.busy = false;
                if let Some(create) = &mut this.create {
                    create.progress_task = None;
                }
                match result {
                    Ok(data) => {
                        let message = if action == "createServer" {
                            data["server"]["name"]
                                .as_str()
                                .map_or(message, |actual| format!("Created {actual}."))
                        } else {
                            message
                        };
                        let accept = this
                            .create
                            .as_ref()
                            .is_some_and(|create| create.eula)
                            .then(|| data["server"]["id"].as_str().map(str::to_owned))
                            .flatten();
                        if let Some(id) = accept {
                            // Accept the EULA before reporting back, so the first start
                            // doesn't ask again from a stale registry record.
                            this.busy = true;
                            run(
                                this.app.clone(),
                                "acceptEula",
                                json!([id]),
                                window,
                                cx,
                                move |this, _, window, cx| {
                                    this.busy = false;
                                    this.close(window, cx);
                                    if let Some(done) = this.done.take() {
                                        done(message, cx);
                                    }
                                },
                            );
                            return;
                        }
                        this.close(window, cx);
                        if let Some(done) = this.done.take() {
                            done(message, cx);
                        }
                    }
                    Err(problem) => {
                        this.problem = Some(problem);
                        cx.notify();
                    }
                }
            },
        );
    }
}
