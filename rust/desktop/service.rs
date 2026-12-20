use std::{sync::Arc, time::Duration};

use catalyst::App as Services;
use gpui_kit::{App, AppContext, Context, Entity, Global, Task, Window};
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct Activity {
    pub pending: usize,
    pub registry: u64,
    pub properties: u64,
}
impl Global for Activity {}

pub(super) fn activity(cx: &App) -> &Activity {
    cx.global::<Activity>()
}

pub fn run<T: 'static>(
    app: Arc<Services>,
    action: &'static str,
    args: Value,
    window: &mut Window,
    cx: &mut Context<T>,
    done: impl FnOnce(&mut T, Result<Value, String>, &mut Window, &mut Context<T>) + 'static,
) {
    cx.global_mut::<Activity>().pending += 1;
    let work = cx.background_spawn(async move { execute(&app, action, &args) });
    cx.spawn_in(window, async move |this, cx| {
        let result = work.await;
        let _ = cx.update(|window, cx| {
            {
                let a = cx.global_mut::<Activity>();
                a.pending -= 1;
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
                done(this, result, window, cx);
                cx.notify();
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
