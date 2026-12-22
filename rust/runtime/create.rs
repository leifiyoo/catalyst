use super::{catalog::Framework, java};
use crate::{App, extras, store, util};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;

pub(super) fn call(app: &Arc<App>, input: &Value) -> Result<Value> {
    match create(app, input) {
        Ok(server) => {
            progress(app, "done", "Server created successfully!", 100.0, None);
            Ok(json!({"success": true, "server": server}))
        }
        Err(error) => {
            let message = format!("{error:#}");
            progress(app, "error", &message, 0.0, None);
            Ok(json!({"success": false, "error": message}))
        }
    }
}

fn create(app: &Arc<App>, input: &Value) -> Result<Value> {
    let name = input["name"]
        .as_str()
        .context("A server name is required")?
        .trim();
    ensure!(!name.is_empty(), "A server name is required");
    let framework_name = input["framework"]
        .as_str()
        .context("A Minecraft framework is required")?;
    let framework = Framework::parse(framework_name)?;
    let version = input["version"]
        .as_str()
        .context("A Minecraft version is required")?;
    let ram = input["ramMB"]
        .as_f64()
        .context("A memory allocation in MB is required")?;
    let (_, max_ram) = store::system_memory();
    let ram = ram.clamp(512.0, max_ram as f64) as u64;
    let plugin_server = framework.supports_plugins();
    let analytics = input["enableAnalytics"].as_bool() == Some(true) && plugin_server;
    app.servers()?;
    let servers = store::managed_root(&app.root)?;
    progress(
        app,
        "creating-folder",
        "Creating server folder...",
        5.0,
        None,
    );
    let directory = create_folder(&servers, &folder_name(name))?;
    let result = (|| {
        progress(
            app,
            "downloading",
            &format!("Resolving {framework_name} {version} download..."),
            8.0,
            None,
        );
        let asset = framework.resolve(app, version)?;
        let java_version = java::required(version, plugin_server);
        progress(
            app,
            "setup-java",
            "Checking required Java version...",
            12.0,
            None,
        );
        let mut last_update = Instant::now();
        if let Err(error) = java::install(app, java_version, |stage, percent, downloaded, total| {
            let (message, overall) = match stage {
                java::Stage::Discovering if percent == 100.0 => {
                    (format!("Java {java_version} is available"), 20.0)
                }
                java::Stage::Extracting => (
                    format!("Extracting Java {java_version}..."),
                    19.0 + percent / 100.0,
                ),
                java::Stage::Downloading => {
                    if downloaded != Some(0)
                        && percent != 100.0
                        && last_update.elapsed() < Duration::from_millis(100)
                    {
                        return;
                    }
                    last_update = Instant::now();
                    (
                        format!("Downloading Java {java_version}... {percent:.0}%"),
                        12.0 + 0.07 * percent,
                    )
                }
                java::Stage::Discovering => return,
            };
            progress(
                app,
                "setup-java",
                &message,
                overall,
                downloaded.map(|bytes| (bytes, total.unwrap_or(0))),
            );
        }) {
            util::warn(&format!(
                "Could not prepare Java for {name}; will try again when the server starts: {error:#}"
            ));
        }

        let download_message = format!("Downloading {framework_name} {version}...");
        progress(app, "downloading", &download_message, 20.0, None);
        let staging = directory.join(".server-download");
        let mut last_update = Instant::now();
        asset.fetch(app, &staging, |bytes, total| {
            if total != Some(bytes) && last_update.elapsed() < Duration::from_millis(100) {
                return;
            }
            last_update = Instant::now();
            let downloaded_mb = bytes as f64 / (1024.0 * 1024.0);
            let (percent, detail) = match total.filter(|&total| total != 0) {
                Some(total) => {
                    let percent = (100.0 * bytes as f64 / total as f64).min(100.0);
                    let total_mb = total as f64 / (1024.0 * 1024.0);
                    (
                        percent,
                        format!("{percent:.0}% ({downloaded_mb:.1} / {total_mb:.1} MB)"),
                    )
                }
                None => (
                    (downloaded_mb * 2.0).min(99.0),
                    format!("{downloaded_mb:.1} MB"),
                ),
            };
            progress(
                app,
                "downloading",
                &format!("{download_message} {detail}"),
                (20.0 + 0.7 * percent).round(),
                Some((bytes, total.unwrap_or(0))),
            );
        })?;

        progress(app, "writing-files", "Creating start.bat...", 90.0, None);
        fs::write(
            directory.join("start.bat"),
            store::start_bat(ram, &asset.jar_file)?,
        )?;
        // Newer Minecraft versions turn the whitelist on by default, which locks
        // friends out of a fresh server. Minecraft fills in every other key.
        fs::write(directory.join("server.properties"), "white-list=false\n")?;
        let id = Uuid::new_v4().to_string();
        if analytics {
            progress(
                app,
                "writing-files",
                "Installing CatalystAnalytics plugin...",
                92.0,
                None,
            );
            if let Err(error) = extras::install_analytics(&directory) {
                super::log(
                    app,
                    &id,
                    &format!("Could not install CatalystAnalytics: {error:#}"),
                    "stderr",
                );
            }
        }
        let server = json!({
            "id": id, "name": name, "framework": framework_name, "version": version,
            "ramMB": ram, "status": "Offline", "players": "0/20", "createdAt": util::now(),
            "serverPath": directory, "eulaAccepted": false, "jarFile": asset.jar_file,
            "analyticsEnabled": analytics,
        });
        progress(
            app,
            "writing-files",
            "Saving server configuration...",
            95.0,
            None,
        );
        fs::rename(staging, directory.join(&asset.jar_file))?;
        app.insert_server(server.clone())?;
        Ok(server)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(directory);
    }
    result
}

fn create_folder(root: &Path, name: &str) -> Result<PathBuf> {
    for suffix in 0u32.. {
        let candidate = root.join(if suffix == 0 {
            name.to_owned()
        } else {
            format!("{name}-{suffix}")
        });
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error).context("Could not create the server folder"),
        }
    }
    unreachable!()
}

fn folder_name(name: &str) -> String {
    let sanitize = |c: char| c <= '\u{001f}' || "<>:\"/\\|?*".contains(c);
    let cleaned: String = name.chars().filter(|&c| !sanitize(c)).collect();
    let mut name = cleaned
        .trim_matches(|c: char| c == '.' || c.is_whitespace())
        .chars()
        .take(64)
        .collect::<String>();
    name.truncate(
        name.trim_end_matches(|c: char| c == '.' || c.is_whitespace())
            .len(),
    );
    if name.is_empty() {
        return "server".into();
    }
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].into_iter().any(|prefix| {
        base.strip_prefix(prefix).is_some_and(|number| {
            matches!(
                number,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    }) {
        name.insert(0, '_');
    }
    name
}

fn progress(app: &App, stage: &str, message: &str, percent: f64, bytes: Option<(u64, u64)>) {
    let mut event = json!({"stage": stage, "message": message, "percent": percent});
    if let Some((downloaded, total)) = bytes {
        event["bytesDownloaded"] = json!(downloaded);
        event["bytesTotal"] = json!(total);
    }
    app.publish("serverCreationProgress", event);
}
