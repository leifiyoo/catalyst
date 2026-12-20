mod actions;
mod view;

use gpui_kit::component::{
    Disableable, WindowExt,
    button::{Button, ButtonVariants},
    input::{InputEvent, InputState},
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::{Map, Value, json};

use super::{Admin, Feedback, cancel_dialog, muted, naked_input, timestamp};
use crate::desktop::design::{
    Metrics, capsule, column, danger_capsule, field, group, list_row, row, size, soft_capsule, text,
};

#[derive(Clone, PartialEq, Eq)]
struct Config {
    name: String,
    memory: String,
    java: String,
    analytics: bool,
}

impl Config {
    fn from_record(server: &Value) -> Self {
        Self {
            name: text(server, "name").into(),
            memory: server["ramMB"].as_u64().unwrap_or_default().to_string(),
            java: text(server, "javaPath").into(),
            analytics: server["analyticsEnabled"].as_bool() == Some(true),
        }
    }

    fn normalize(
        &mut self,
        baseline: &Self,
        maximum: Option<u64>,
    ) -> Result<Map<String, Value>, &'static str> {
        let mut patch = Map::new();
        self.name = self.name.trim().to_owned();
        if self.name != baseline.name {
            if self.name.is_empty() {
                return Err("Enter a server name.");
            }
            patch.insert("name".into(), json!(self.name));
        }
        if self.memory.trim() != baseline.memory {
            let memory = self
                .memory
                .trim()
                .parse::<u64>()
                .map_err(|_| "Enter memory as a whole number in MB.")?;
            if memory < 512 {
                return Err("Allocate at least 512 MB of memory.");
            }
            if maximum.is_none_or(|max| memory > max) {
                return Err(if maximum.is_none() {
                    "Check the system memory limit before changing the allocation."
                } else {
                    "Memory allocation exceeds the system limit."
                });
            }
            self.memory = memory.to_string();
            if self.memory != baseline.memory {
                patch.insert("ramMB".into(), json!(memory));
            }
        }
        self.java = self.java.trim().to_owned();
        if self.java != baseline.java {
            patch.insert("javaPath".into(), json!(self.java));
        }
        if self.analytics != baseline.analytics {
            patch.insert("analyticsEnabled".into(), json!(self.analytics));
        }
        Ok(patch)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FileOperation {
    ChooseExport,
    Export,
    Delete,
}

#[derive(Default)]
struct Readout {
    value: Option<u64>,
    requested: bool,
    loading: bool,
    feedback: Feedback,
}

pub(super) struct Settings {
    baseline: Config,
    observed: Config,
    name: Entity<InputState>,
    memory: Entity<InputState>,
    java: Entity<InputState>,
    analytics: bool,
    saving: bool,
    choosing_java: bool,
    choosing_icon: bool,
    opening_folder: bool,
    memory_limit: Readout,
    disk: Readout,
    disk_stale: bool,
    file_operation: Option<FileOperation>,
    exported_path: Option<String>,
    config_feedback: Feedback,
    detail_feedback: Feedback,
    delete_feedback: Feedback,
}

impl Settings {
    pub(super) fn new(server: &Value, window: &mut Window, cx: &mut Context<Admin>) -> Self {
        let baseline = Config::from_record(server);
        let [name, memory, java] =
            [&baseline.name, &baseline.memory, &baseline.java].map(|value| {
                let input = cx.new(|cx| InputState::new(window, cx).default_value(value.clone()));
                cx.subscribe_in(&input, window, |admin, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => admin.save_config(window, cx),
                    InputEvent::Change => {
                        admin.settings.config_feedback = Feedback::None;
                        cx.notify();
                    }
                    _ => {}
                })
                .detach();
                input
            });
        Self {
            observed: baseline.clone(),
            analytics: baseline.analytics,
            baseline,
            name,
            memory,
            java,
            saving: false,
            choosing_java: false,
            choosing_icon: false,
            opening_folder: false,
            memory_limit: Readout::default(),
            disk: Readout::default(),
            disk_stale: false,
            file_operation: None,
            exported_path: None,
            config_feedback: Feedback::None,
            detail_feedback: Feedback::None,
            delete_feedback: Feedback::None,
        }
    }

    fn draft(&self, cx: &gpui_kit::App) -> Config {
        Config {
            name: self.name.read(cx).value().to_string(),
            memory: self.memory.read(cx).value().to_string(),
            java: self.java.read(cx).value().to_string(),
            analytics: self.analytics,
        }
    }

    pub(super) fn dirty(&self, cx: &gpui_kit::App) -> bool {
        self.name.read(cx).value().as_str() != self.baseline.name.as_str()
            || self.memory.read(cx).value().as_str() != self.baseline.memory.as_str()
            || self.java.read(cx).value().as_str() != self.baseline.java.as_str()
            || self.analytics != self.baseline.analytics
    }

    pub(super) fn file_operation(&self) -> bool {
        self.file_operation.is_some()
    }
    pub(super) fn deleting(&self) -> bool {
        self.file_operation == Some(FileOperation::Delete)
    }
    pub(super) fn writing_files(&self) -> bool {
        self.saving || matches!(self.file_operation, Some(FileOperation::Delete))
    }
}

impl Admin {
    pub(super) fn observe_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = &mut self.settings;
        if settings.saving {
            return;
        }
        if settings.observed.name == text(&self.server, "name")
            && settings.observed.memory.parse::<u64>().ok() == self.server["ramMB"].as_u64()
            && settings.observed.java == text(&self.server, "javaPath")
            && settings.observed.analytics
                == (self.server["analyticsEnabled"].as_bool() == Some(true))
        {
            return;
        }
        let next = Config::from_record(&self.server);
        if settings.observed == next {
            return;
        }
        for (input, old, updated) in [
            (&settings.name, &settings.baseline.name, &next.name),
            (&settings.memory, &settings.baseline.memory, &next.memory),
            (&settings.java, &settings.baseline.java, &next.java),
        ] {
            if old != updated && input.read(cx).value().as_ref() == old.as_str() {
                input.update(cx, |input, cx| input.set_value(updated.clone(), window, cx));
            }
        }
        if settings.analytics == settings.baseline.analytics {
            settings.analytics = next.analytics;
        }
        settings.observed = next.clone();
        settings.baseline = next;
    }

    fn save_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.saving
            || self.settings.choosing_java
            || self.mutating()
            || !self.settings.dirty(cx)
        {
            return;
        }
        let mut draft = self.settings.draft(cx);
        let patch = match draft.normalize(&self.settings.baseline, self.settings.memory_limit.value)
        {
            Ok(patch) => patch,
            Err(message) => {
                self.settings.config_feedback = Feedback::Error(message.into());
                cx.notify();
                return;
            }
        };
        if patch.is_empty() {
            self.remember_config(draft, window, cx);
            self.settings.config_feedback = Feedback::None;
            cx.notify();
            return;
        }
        let restart_required = patch.contains_key("ramMB") || patch.contains_key("javaPath");
        self.settings.saving = true;
        self.settings.config_feedback = Feedback::None;
        self.request(
            "updateServerSettings",
            json!([self.id(), patch]),
            window,
            cx,
            move |this, result, window, cx| {
                this.settings.saving = false;
                this.settings.config_feedback = match result {
                    Ok(_) => {
                        this.remember_config(draft, window, cx);
                        Feedback::Saved(match (restart_required, this.stopped()) {
                            (true, false) => {
                                "Settings saved. Java and memory changes apply after a restart."
                            }
                            (true, true) => {
                                "Settings saved. Java and memory changes apply on the next start."
                            }
                            _ => "Server settings saved.",
                        })
                    }
                    Err(message) => Feedback::fail("save server settings", message),
                };
            },
        );
    }

    fn remember_config(&mut self, draft: Config, window: &mut Window, cx: &mut Context<Self>) {
        for (input, saved) in [
            (&self.settings.name, &draft.name),
            (&self.settings.memory, &draft.memory),
            (&self.settings.java, &draft.java),
        ] {
            if input.read(cx).value().as_ref() != saved.as_str() {
                input.update(cx, |input, cx| input.set_value(saved.clone(), window, cx));
            }
        }
        self.settings.baseline = draft;
    }

    fn check_memory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let readout = &mut self.settings.memory_limit;
        if readout.loading {
            return;
        }
        readout.requested = true;
        readout.loading = true;
        readout.feedback = Feedback::None;
        self.request(
            "getSystemInfo",
            json!([]),
            window,
            cx,
            |this, result, _, _| {
                let target = &mut this.settings.memory_limit;
                target.loading = false;
                match result.and_then(|data| {
                    data["maxRamMB"]
                        .as_u64()
                        .ok_or_else(|| "No memory limit was returned.".into())
                }) {
                    Ok(limit) => target.value = Some(limit),
                    Err(message) => {
                        target.feedback = Feedback::fail("check system memory", message)
                    }
                }
            },
        );
    }

    pub(super) fn refresh_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let disk = &mut self.settings.disk;
        if disk.loading {
            self.settings.disk_stale = true;
            return;
        }
        disk.requested = true;
        disk.loading = true;
        disk.feedback = Feedback::None;
        self.settings.disk_stale = false;
        self.request(
            "getServerDiskUsage",
            json!([self.id()]),
            window,
            cx,
            |this, result, window, cx| {
                let disk = &mut this.settings.disk;
                disk.loading = false;
                match result.and_then(|data| {
                    data["bytes"]
                        .as_u64()
                        .ok_or_else(|| "No disk usage was returned.".into())
                }) {
                    Ok(bytes) => disk.value = Some(bytes),
                    Err(message) => disk.feedback = Feedback::fail("calculate disk usage", message),
                }
                if this.settings.disk_stale && !this.mutating() {
                    this.refresh_disk(window, cx);
                }
            },
        );
    }

    fn choose_java(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.choosing_java || self.settings.saving {
            return;
        }
        self.settings.choosing_java = true;
        self.request(
            "pickJavaPath",
            json!([]),
            window,
            cx,
            |this, result, window, cx| {
                this.settings.choosing_java = false;
                match result {
                    Ok(Value::String(path)) => {
                        this.settings
                            .java
                            .update(cx, |input, cx| input.set_value(path, window, cx));
                        this.settings.config_feedback = Feedback::None;
                    }
                    Ok(_) => {}
                    Err(message) => {
                        this.settings.config_feedback =
                            Feedback::fail("open the Java file dialog", message)
                    }
                }
            },
        );
    }
}
