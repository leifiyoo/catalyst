use std::{sync::Arc, time::Duration};

use catalyst::App as Services;
use gpui_kit::{App, AppContext, Context, Entity, Global, Task, Window};
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct Activity {
    /// Running actions that change something. Closing waits for these, but not for a slow
    /// search, a chat reply or an open file dialog.
    pub writes: Vec<&'static str>,
    pub registry: u64,
    pub properties: u64,
}
impl Global for Activity {}

pub(super) fn activity(cx: &App) -> &Activity {
    cx.global::<Activity>()
}

/// Whether a plugin or mod is being installed, updated or removed. Only the open server can
/// do that, and it can't be switched meanwhile.
pub(super) fn installing(cx: &App) -> bool {
    changes_installs(&activity(cx).writes)
}

fn changes_installs(writes: &[&str]) -> bool {
    writes.iter().any(|action| action.contains("Modrinth"))
}

fn reads_only(action: &str) -> bool {
    [
        "get", "list", "search", "is", "pick", "open", "check", "sendAi",
    ]
    .iter()
    .any(|prefix| action.starts_with(prefix))
}

pub fn run<T: 'static>(
    app: Arc<Services>,
    action: &'static str,
    args: Value,
    window: &mut Window,
    cx: &mut Context<T>,
    done: impl FnOnce(&mut T, Result<Value, String>, &mut Window, &mut Context<T>) + 'static,
) {
    refresh(app, action, args, window, cx, |this, result, window, cx| {
        done(this, result, window, cx);
        true
    });
}

/// Like [`run`], but `done` says whether the view changed, so polling doesn't repaint the
/// window for an answer that is the same as before.
pub(super) fn refresh<T: 'static>(
    app: Arc<Services>,
    action: &'static str,
    args: Value,
    window: &mut Window,
    cx: &mut Context<T>,
    done: impl FnOnce(&mut T, Result<Value, String>, &mut Window, &mut Context<T>) -> bool + 'static,
) {
    let writes = !reads_only(action);
    if writes {
        cx.global_mut::<Activity>().writes.push(action);
    }
    let work = cx.background_spawn(async move { execute(&app, action, &args) });
    cx.spawn_in(window, async move |this, cx| {
        let result = work.await;
        let _ = cx.update(|window, cx| {
            {
                let a = cx.global_mut::<Activity>();
                if writes && let Some(index) = a.writes.iter().position(|name| *name == action) {
                    a.writes.swap_remove(index);
                }
                if result.is_ok()
                    && matches!(
                        action,
                        "createServer"
                            | "importServer"
                            | "deleteServer"
                            | "updateServerSettings"
                            | "setServerIcon"
                            | "clearServerIcon"
                            | "acceptEula"
                            | "startServer"
                            | "startServerWithSharing"
                            | "stopServer"
                            | "restartServer"
                            | "tickBackups"
                            | "saveServerProperties"
                            | "applyAiAssistantAction"
                            | "restoreBackup"
                    )
                {
                    a.registry = a.registry.wrapping_add(1);
                }
                if result.is_ok()
                    && matches!(
                        action,
                        "saveServerProperties"
                            | "writeServerFile"
                            | "applyAiAssistantAction"
                            | "restoreBackup"
                    )
                {
                    a.properties = a.properties.wrapping_add(1);
                }
            }
            let _ = this.update(cx, |this, cx| {
                if done(this, result, window, cx) {
                    cx.notify();
                }
            });
        });
    })
    .detach();
}

fn execute(app: &Arc<Services>, action: &str, args: &Value) -> Result<Value, String> {
    let result = app
        .call(action, args)
        .map_err(|error| format!("{error:#}"))?;
    if result["success"] == false {
        let error = result["error"]
            .as_str()
            .unwrap_or("The operation could not be completed.");
        if action == "openImportDialog" && error == "No file selected" {
            return Ok(Value::Null);
        }
        return Err(error.into());
    }
    Ok(result)
}

pub struct Registry {
    pub records: Vec<Value>,
    pub loading: bool,
    pub error: Option<String>,
    request: Option<Task<()>>,
    pub pending: bool,
}

impl Registry {
    pub(super) fn init(app: &Arc<Services>, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let mut registry = Self {
                records: Vec::new(),
                loading: true,
                error: None,
                request: None,
                pending: false,
            };
            registry.load(app, true, cx);
            registry
        })
    }

    pub(super) fn load(&mut self, app: &Arc<Services>, startup: bool, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.pending = true;
        let app = app.clone();
        let work = cx.background_spawn(async move {
            if startup {
                execute(&app, "refreshServerStatuses", &json!([]))?;
            }
            app.servers().map_err(|error| format!("{error:#}"))
        });
        self.request = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.pending = false;
                this.loading = false;
                match result {
                    Ok(records) => {
                        this.records = records;
                        this.error = None;
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        }));
    }
}

pub(super) const TICK: Duration = Duration::from_millis(450);

#[cfg(test)]
mod tests {
    use super::{changes_installs, reads_only};

    #[::core::prelude::v1::test]
    fn a_running_install_counts_as_a_file_change() {
        for action in [
            "installModrinthProject",
            "updateModrinthInstall",
            "removeModrinthInstall",
        ] {
            assert!(!reads_only(action), "{action}");
            assert!(changes_installs(&["sendCommand", action]), "{action}");
        }
        assert!(!changes_installs(&["createBackup"]));
    }

    #[::core::prelude::v1::test]
    fn closing_waits_for_changes_but_not_for_lookups() {
        for action in [
            "createServer",
            "importServer",
            "exportServer",
            "restoreBackup",
            "writeServerFile",
            "sendCommand",
            "saveServerProperties",
        ] {
            assert!(!reads_only(action), "{action}");
        }
        for action in [
            "searchModrinth",
            "sendAiAssistantMessage",
            "openImportDialog",
            "checkForUpdates",
        ] {
            assert!(reads_only(action), "{action}");
        }
    }
}
