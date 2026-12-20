use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

mod backups;
mod extras;
mod modrinth;
mod ngrok;
mod runtime;
mod store;
mod updates;
pub mod util;

pub struct App {
    root: PathBuf,
    http: reqwest::blocking::Client,
    runtime: runtime::Runtime,
    backups: backups::Backups,
    ngrok: ngrok::Ngrok,
    store: Mutex<()>,
    events: Mutex<HashMap<String, (u64, Value)>>,
    updates: updates::Updates,
}

impl App {
    pub fn new(root: impl Into<PathBuf>) -> Result<Arc<Self>> {
        let root = std::path::absolute(root.into())?;
        fs::create_dir_all(&root).context("Couldn't open the Catalyst data directory")?;
        let http = reqwest::blocking::Client::builder()
            .user_agent(concat!("Catalyst/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(75))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                let from = attempt.previous().last().map(reqwest::Url::scheme);
                let to = attempt.url().scheme();
                if attempt.previous().len() >= 10 {
                    attempt.error("Too many redirects")
                } else if !matches!(to, "http" | "https")
                    || (from == Some("https") && to != "https")
                {
                    attempt.error("Unsafe download redirect")
                } else {
                    attempt.follow()
                }
            }))
            .build()?;
        Ok(Arc::new(Self {
            root,
            http,
            runtime: Default::default(),
            backups: Default::default(),
            ngrok: Default::default(),
            store: Default::default(),
            events: Default::default(),
            updates: Default::default(),
        }))
    }

    /// Keep Electron's OS-specific user data folder, including its Windows spelling.
    pub fn default_root() -> Result<PathBuf> {
        #[cfg(target_os = "linux")]
        let folder = "catalyst";
        #[cfg(not(target_os = "linux"))]
        let folder = "Catalyst";
        Ok(dirs::config_dir()
            .context("Couldn't find your application's data directory")?
            .join(folder))
    }

    pub fn root(&self) -> &std::path::Path {
        &self.root
    }

    pub fn data_root(&self) -> &std::path::Path {
        &self.root
    }

    pub fn servers(&self) -> Result<Vec<Value>> {
        store::servers(self)
    }

    pub fn server(&self, id: &str) -> Result<Value> {
        store::server(self, id)
    }

    pub fn server_path(&self, id: &str) -> Result<PathBuf> {
        let record = self.server(id)?;
        let path = record["serverPath"]
            .as_str()
            .context("This server has no folder")?;
        Ok(PathBuf::from(path))
    }

    pub fn patch_server(&self, id: &str, patch: Value) -> Result<Value> {
        store::patch_server(self, id, patch)
    }

    pub fn insert_server(&self, record: Value) -> Result<()> {
        store::insert_server(self, record)
    }

    pub fn publish(&self, topic: &str, value: Value) {
        let mut events = self.events.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((revision, latest)) = events.get_mut(topic) {
            *revision = revision.wrapping_add(1);
            *latest = value;
        } else {
            events.insert(topic.into(), (1, value));
        }
    }

    pub fn event(&self, topic: &str, revision: u64) -> Option<(u64, Value)> {
        let events = self.events.lock().unwrap_or_else(|e| e.into_inner());
        events
            .get(topic)
            .filter(|(current, _)| *current != revision)
            .cloned()
    }

    pub fn event_revision(&self, topic: &str) -> u64 {
        let events = self.events.lock().unwrap_or_else(|e| e.into_inner());
        events.get(topic).map_or(0, |(revision, _)| *revision)
    }

    fn start_with_sharing(self: &Arc<Self>, args: &Value) -> Result<Value> {
        let id = util::arg(args, 0)?;
        let mut started = runtime::call(self, "startServer", args)?;
        if started["success"].as_bool() != Some(true) {
            return Ok(started);
        }
        let sharing = || -> Result<()> {
            if ngrok::call(self, "isNgrokEnabled", &Value::Null)?.as_bool() != Some(true)
                || ngrok::call(self, "isNgrokAuthtokenConfigured", &Value::Null)?.as_bool()
                    != Some(true)
            {
                return Ok(());
            }
            let properties = store::call(self, "getServerProperties", args)?;
            let port = properties
                .as_array()
                .and_then(|values| {
                    values
                        .iter()
                        .find(|value| value["key"].as_str() == Some("server-port"))
                })
                .and_then(|property| property["value"].as_str()?.parse::<u16>().ok())
                .unwrap_or(25565);
            let result = ngrok::call(self, "startNgrok", &json!([id, port]))?;
            if result["success"].as_bool() == Some(false) {
                bail!(
                    "{}",
                    result["error"]
                        .as_str()
                        .unwrap_or("Couldn't start the public tunnel")
                );
            }
            Ok(())
        };
        if let Err(error) = sharing() {
            started["tunnelWarning"] =
                json!(format!("The server started, but sharing failed: {error:#}"));
        }
        Ok(started)
    }

    pub fn tick(self: &Arc<Self>) {
        backups::tick(self);
    }

    pub fn running_count(&self) -> usize {
        self.runtime.running_count()
    }

    pub fn shutdown(self: &Arc<Self>) {
        ngrok::shutdown(self);
        runtime::shutdown(self);
    }

    /// Hands a manually queued update to Bach after the desktop has shut down.
    pub fn apply_queued_update(&self) -> Result<()> {
        self.updates.apply_queued()
    }

    pub fn call(self: &Arc<Self>, action: &str, args: &Value) -> Result<Value> {
        match action {
            "startServerWithSharing" => self.start_with_sharing(args),
            "saveDesktopPreferences" => {
                util::write_json(&self.root.join("desktop.json"), &args[0])?;
                Ok(Value::Null)
            }
            "tickBackups" => {
                self.tick();
                Ok(Value::Null)
            }
            "shutdown" => {
                self.shutdown();
                Ok(Value::Null)
            }
            "getServers"
            | "getServer"
            | "deleteServer"
            | "getServerProperties"
            | "saveServerProperties"
            | "getWhitelist"
            | "saveWhitelist"
            | "getBanlist"
            | "saveBanlist"
            | "updateServerSettings"
            | "acceptEula"
            | "openServerFolder"
            | "listServerFiles"
            | "readServerFile"
            | "writeServerFile"
            | "deleteServerFile"
            | "renameServerFile"
            | "copyServerFile"
            | "getServerDiskUsage"
            | "exportServer"
            | "importServer"
            | "openImportDialog"
            | "pickServerIcon"
            | "setServerIcon"
            | "clearServerIcon" => store::call(self, action, args),
            "createServer"
            | "startServer"
            | "stopServer"
            | "restartServer"
            | "sendCommand"
            | "getServerLogs"
            | "getServerStats"
            | "listMinecraftVersions"
            | "discoverJava"
            | "getSystemInfo"
            | "refreshServerStatuses" => runtime::call(self, action, args),
            "createBackup" | "getBackupStatus" | "cancelBackup" | "isBackupInProgress"
            | "getBackups" | "deleteBackup" | "restoreBackup" => backups::call(self, action, args),
            "searchModrinth"
            | "getModrinthProject"
            | "listModrinthVersions"
            | "listModrinthInstalls"
            | "installModrinthProject"
            | "updateModrinthInstall"
            | "removeModrinthInstall" => modrinth::call(self, action, args),
            "installNgrok"
            | "startNgrok"
            | "stopNgrok"
            | "getNgrokStatus"
            | "getLocalIp"
            | "configureNgrokAuthtoken"
            | "isNgrokAuthtokenConfigured"
            | "validateNgrokAuthtoken"
            | "getNgrokAuthtokenCensored"
            | "isNgrokEnabled"
            | "setNgrokEnabled"
            | "removeNgrokAuthtoken" => ngrok::call(self, action, args),
            "getAppPreferences"
            | "updateAppPreferences"
            | "getAiAssistantSettings"
            | "updateAiAssistantSettings"
            | "sendAiAssistantMessage"
            | "applyAiAssistantAction"
            | "getAnalyticsData" => extras::call(self, action, args),
            "checkForUpdates" => self.updates.check(&self.http),
            "queueAppUpdate" => self.updates.queue(),
            "openExternal" => {
                let url = reqwest::Url::parse(util::arg(args, 0)?)?;
                anyhow::ensure!(
                    matches!(url.scheme(), "http" | "https"),
                    "Only web links can be opened"
                );
                open::that_detached(url.as_str())?;
                Ok(json!({"success": true}))
            }
            "pickExportPath" => {
                let name = util::arg(args, 0)?;
                let name = name.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "-");
                let path = rfd::FileDialog::new()
                    .add_filter("ZIP archive", &["zip"])
                    .set_file_name(format!("{name}-export.zip"))
                    .save_file();
                Ok(json!(path))
            }
            "pickJavaPath" => {
                let dialog = rfd::FileDialog::new().set_title("Choose the Java executable");
                #[cfg(windows)]
                let dialog = dialog.add_filter("Programs", &["exe"]);
                Ok(json!(dialog.pick_file()))
            }
            _ => bail!("Unknown Catalyst operation: {action}"),
        }
    }
}
