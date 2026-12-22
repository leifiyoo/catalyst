mod assistant;

use crate::{App, util};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::{
    fs,
    io::{ErrorKind, Read, Write},
    path::Path,
    sync::Arc,
};

const PREFERENCES: &str = "preferences.json";
const ANALYTICS_JAR: &str = "plugins/CatalystAnalytics.jar";
const ANALYTICS_DATA: &str = "plugins/CatalystAnalytics/data/analytics.json";
/// The plugin writes a few MB even for busy servers. A longer file counts as unreadable.
const MAX_ANALYTICS_BYTES: u64 = 256 * 1024 * 1024;

pub fn call(app: &Arc<App>, action: &str, args: &Value) -> Result<Value> {
    match action {
        "getAppPreferences" => Ok(json!({ "askBeforeClose": ask_before_close(app) })),
        "updateAppPreferences" => {
            let _guard = app
                .store
                .lock()
                .map_err(|_| anyhow::anyhow!("Store lock poisoned"))?;
            let ask = args[0].get("askBeforeClose").map_or_else(
                || ask_before_close(app),
                |value| value.as_bool().unwrap_or(true),
            );
            let preferences = json!({ "askBeforeClose": ask });
            util::write_json(&app.root.join(PREFERENCES), &preferences)?;
            Ok(preferences)
        }
        "getAiAssistantSettings" => Ok(assistant::get_settings(app)),
        "updateAiAssistantSettings" => assistant::update_settings(app, &args[0]),
        "sendAiAssistantMessage" => Ok(assistant::chat(app, &args[0])),
        "applyAiAssistantAction" => Ok(assistant::apply(app, &args[0])),
        "getAnalyticsData" => Ok(analytics_data(app, util::arg(args, 0)?)),
        _ => bail!("Unknown extras action: {action}"),
    }
}

pub fn ask_before_close(app: &App) -> bool {
    util::read_json(&app.root.join(PREFERENCES))
        .ok()
        .and_then(|preferences| preferences["askBeforeClose"].as_bool())
        .unwrap_or(true)
}

pub fn install_analytics(server_path: &Path) -> Result<()> {
    let dest = util::safe_path(server_path, ANALYTICS_JAR)?;
    let dir = dest
        .parent()
        .expect("analytics JAR has a plugins directory");
    fs::create_dir_all(dir)?;
    let mut temporary = tempfile::NamedTempFile::new_in(dir)?;
    temporary.write_all(include_bytes!("../resources/plugins/CatalystAnalytics.jar"))?;
    temporary.persist(dest)?;
    Ok(())
}

pub fn uninstall_analytics(server_path: &Path) -> Result<()> {
    let jar = util::safe_path(server_path, ANALYTICS_JAR)?;
    match fs::remove_file(jar) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn analytics_data(app: &App, id: &str) -> Value {
    let Ok(root) = app.server_path(id) else {
        return failure("Server not found");
    };
    let Ok(path) = util::safe_path(&root, ANALYTICS_DATA) else {
        return failure("Failed to read analytics data");
    };
    let mut bytes = Vec::new();
    let read = fs::File::open(path)
        .and_then(|file| file.take(MAX_ANALYTICS_BYTES).read_to_end(&mut bytes));
    match read {
        Ok(_) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(data) => json!({ "success": true, "data": data }),
            Err(_) => failure("Failed to read analytics data"),
        },
        Err(error) if error.kind() == ErrorKind::NotFound => failure("no-data"),
        Err(_) => failure("Failed to read analytics data"),
    }
}

fn failure(error: impl AsRef<str>) -> Value {
    json!({ "success": false, "error": error.as_ref() })
}
