mod archive;
mod files;
mod icon;

use crate::{App, util};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs::{self, File, Metadata},
    io::{self, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use tempfile::NamedTempFile;
use uuid::Uuid;

const REGISTRY: &str = "servers.json";
const LEGACY_BACKUP: &str = "servers.json.bak";
const DAMAGED: &str = "servers.json.damaged";
const BACKUP_COUNT: usize = 5;
/// Live fields that change with every player. They don't use up the registry snapshots.
const VOLATILE: [&str; 3] = ["status", "players", "ngrokUrl"];

fn backup_path(root: &Path, index: usize) -> PathBuf {
    root.join(format!("{LEGACY_BACKUP}.{index}"))
}

fn valid_record(record: &Value) -> bool {
    ["id", "name", "serverPath", "framework", "version"]
        .into_iter()
        .all(|key| record[key].is_string())
}

/// Invalid records stay in the list, so the next save doesn't erase them.
fn read_records(path: &Path) -> Result<Vec<Value>> {
    let contents = retry_shared(|| fs::read(path))?;
    let records: Vec<Value> = serde_json::from_slice(&contents)?;
    ensure!(
        records.is_empty() || records.iter().any(valid_record),
        "No valid server records"
    );
    Ok(records)
}

fn is_blocked(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied
        || cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

/// Keeps an unreadable registry for manual recovery before a save replaces it.
fn keep_damaged(root: &Path) -> Result<()> {
    let contents = match fs::read(root.join(REGISTRY)) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let kept = root.join(DAMAGED);
    if !contents.is_empty() && !fs::read(&kept).is_ok_and(|previous| previous == contents) {
        replace_bytes(&kept, &contents)?;
    }
    Ok(())
}

fn load(root: &Path) -> Result<Vec<Value>> {
    let read_error = match read_records(&root.join(REGISTRY)) {
        Ok(mut records) => {
            for record in records.iter_mut().filter(|record| valid_record(record)) {
                if !record["serverPath"]
                    .as_str()
                    .is_some_and(|path| Path::new(path).is_dir())
                {
                    record["status"] = json!("Offline");
                }
            }
            return Ok(records);
        }
        Err(error) => error,
    };
    // A blocked registry is still intact. Older snapshots would replace it on the next save.
    if read_error
        .downcast_ref::<io::Error>()
        .is_some_and(is_blocked)
    {
        return Err(read_error).context("Another program is blocking servers.json");
    }
    if let Err(error) = keep_damaged(root) {
        util::warn(&format!(
            "[REGISTRY] Could not keep the damaged servers.json: {error:#}"
        ));
    }
    for path in (0..BACKUP_COUNT)
        .map(|i| backup_path(root, i))
        .chain([root.join(LEGACY_BACKUP)])
    {
        if let Ok(records) = read_records(&path) {
            return Ok(records);
        }
    }
    if read_error
        .downcast_ref::<io::Error>()
        .is_some_and(|error| error.kind() != io::ErrorKind::NotFound)
    {
        return Err(read_error).context("Could not read servers.json");
    }

    let mut records = Vec::new();
    let directory = root.join("servers");
    match fs::symlink_metadata(&directory) {
        Ok(metadata) if metadata.is_dir() && !is_link(&metadata) => {
            for entry in fs::read_dir(&directory)? {
                let entry = entry?;
                let metadata = fs::symlink_metadata(entry.path())?;
                if !metadata.is_dir() || is_link(&metadata) {
                    continue;
                }
                let path = entry.path();
                let has_jar = fs::read_dir(&path).ok().is_some_and(|mut children| {
                    children.any(|entry| {
                        entry.ok().is_some_and(|child| {
                            child
                                .path()
                                .extension()
                                .is_some_and(|extension| extension == "jar")
                                && child.file_type().is_ok_and(|kind| kind.is_file())
                        })
                    })
                });
                if has_jar {
                    records.push(json!({
                        "id": Uuid::new_v4().to_string(),
                        "name": entry.file_name().to_string_lossy(),
                        "framework": "Unknown", "version": "Unknown", "ramMB": 2048,
                        "status": "Offline", "players": "0/0", "createdAt": util::now(),
                        "serverPath": path,
                    }));
                }
            }
        }
        Ok(_) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    save(root, &records)?;
    Ok(records)
}

fn save(root: &Path, records: &[Value]) -> Result<()> {
    write_registry(root, records)?;
    // Keep the committed state at .bak.0 while retaining four earlier snapshots.
    for index in (1..BACKUP_COUNT).rev() {
        let newer = backup_path(root, index - 1);
        if newer.is_file() {
            let _ = fs::rename(newer, backup_path(root, index));
        }
    }
    let primary = root.join(REGISTRY);
    let _ = replace_copy(&primary, &backup_path(root, 0));
    let _ = replace_copy(&primary, &root.join(LEGACY_BACKUP));
    Ok(())
}

fn write_registry(root: &Path, records: &[Value]) -> Result<()> {
    fs::create_dir_all(root)?;
    let primary = root.join(REGISTRY);
    let pending = root.join("servers.json.tmp");
    let staged = NamedTempFile::new_in(root)?;
    {
        let mut writer = BufWriter::new(staged.as_file());
        serde_json::to_writer_pretty(&mut writer, records)?;
        writer.flush()?;
    }
    staged.as_file().sync_all()?;
    let pending_file = staged.persist(&pending).map_err(|error| error.error)?;
    drop(pending_file);
    if let Err(error) = commit_registry(&pending, &primary) {
        let _ = fs::remove_file(pending);
        return Err(error).context("Could not replace servers.json");
    }
    Ok(())
}

fn commit_registry(pending: &Path, primary: &Path) -> io::Result<()> {
    retry_shared(|| fs::rename(pending, primary))
}

fn retry_shared<T>(mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    #[cfg(windows)]
    {
        use std::{
            thread,
            time::{Duration, Instant},
        };

        // Another Windows program can briefly deny sharing, which blocks reads and atomic renames.
        let deadline = Instant::now() + Duration::from_millis(600);
        loop {
            let result = attempt();
            if !result.as_ref().is_err_and(is_blocked) || Instant::now() >= deadline {
                return result;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(not(windows))]
    attempt()
}

/// `io::copy` with a larger buffer than its 8 KB default, for worlds and archives.
pub(crate) fn copy_buffered(source: impl Read, target: &mut impl Write) -> io::Result<u64> {
    io::copy(&mut BufReader::with_capacity(128 * 1024, source), target)
}

/// Files that are compressed already are stored as they are; deflating them only costs time.
pub(crate) fn precompressed(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["jar", "zip", "gz", "7z", "png", "jpg", "ogg", "mp3"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

pub(crate) fn replace_copy(source: &Path, target: &Path) -> Result<()> {
    let mut source = File::open(source)?;
    let metadata = source.metadata()?;
    let mut staged = NamedTempFile::new_in(target.parent().context("No destination folder")?)?;
    io::copy(&mut source, staged.as_file_mut())?;
    staged.as_file().sync_all()?;
    let copied = staged.persist(target).map_err(|error| error.error)?;
    copied.set_permissions(metadata.permissions())?;
    Ok(())
}

fn replace_bytes(target: &Path, contents: &[u8]) -> Result<()> {
    let mut staged = NamedTempFile::new_in(target.parent().context("No destination folder")?)?;
    staged.write_all(contents)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Temporary files are private; keep the mode of the replaced file, such as a start script.
        let permissions = fs::metadata(target).map_or_else(
            |_| fs::Permissions::from_mode(0o644),
            |metadata| metadata.permissions(),
        );
        staged.as_file().set_permissions(permissions)?;
    }
    staged.as_file().sync_all()?;
    staged.persist(target).map_err(|error| error.error)?;
    Ok(())
}

pub fn servers(app: &App) -> Result<Vec<Value>> {
    let _lock = app
        .store
        .lock()
        .map_err(|_| anyhow!("Server registry lock poisoned"))?;
    let mut records = load(&app.root)?;
    records.retain(valid_record);
    for record in &mut records {
        if record["eulaAccepted"].is_null() {
            let accepted = record["serverPath"]
                .as_str()
                .is_some_and(|path| files::eula_accepted(Path::new(path)));
            record["eulaAccepted"] = json!(accepted);
        }
    }
    Ok(records)
}

pub fn server(app: &App, id: &str) -> Result<Value> {
    servers(app)?
        .into_iter()
        .find(|record| record["id"] == id)
        .context("Server not found")
}

pub fn insert_server(app: &App, record: Value) -> Result<()> {
    ensure!(valid_record(&record), "Invalid server record");
    let _lock = app
        .store
        .lock()
        .map_err(|_| anyhow!("Server registry lock poisoned"))?;
    let mut records = load(&app.root)?;
    ensure!(
        records
            .iter()
            .all(|existing| existing["id"] != record["id"]),
        "Server ID already exists"
    );
    // A folder created just before initial registry recovery may already have an orphan record.
    records.retain(|existing| {
        existing["serverPath"] != record["serverPath"] || existing["framework"] != "Unknown"
    });
    records.push(record);
    save(&app.root, &records)
}

fn amend(app: &App, id: &str, change: impl FnOnce(&mut Value) -> Result<()>) -> Result<Value> {
    let _lock = app
        .store
        .lock()
        .map_err(|_| anyhow!("Server registry lock poisoned"))?;
    let mut records = load(&app.root)?;
    let record = records
        .iter_mut()
        .find(|record| record["id"] == id && valid_record(record))
        .context("Server not found")?;
    let before = record.clone();
    change(record)?;
    let updated = record.clone();
    if updated == before {
        return Ok(updated);
    }
    if without_volatile(&updated) == without_volatile(&before)
        && backup_path(&app.root, 0).is_file()
    {
        write_registry(&app.root, &records)?;
    } else {
        save(&app.root, &records)?;
    }
    Ok(updated)
}

fn without_volatile(record: &Value) -> Value {
    let mut record = record.clone();
    if let Some(fields) = record.as_object_mut() {
        fields.retain(|key, _| !VOLATILE.contains(&key.as_str()));
    }
    record
}

fn merge_json(target: &mut Value, patch: Value) {
    match (target, patch) {
        (Value::Object(target), Value::Object(patch)) => {
            for (key, value) in patch {
                merge_json(target.entry(key).or_insert(Value::Null), value);
            }
        }
        (target, patch) => *target = patch,
    }
}

pub fn patch_server(app: &App, id: &str, patch: Value) -> Result<Value> {
    let Value::Object(mut patch) = patch else {
        bail!("Invalid server patch")
    };
    amend(app, id, |record| {
        if patch.get("players").and_then(Value::as_str) == Some("0/20")
            && let Some((_, max)) = player_counts(record["players"].as_str().unwrap_or(""))
        {
            patch.insert("players".to_owned(), json!(format!("0/{max}")));
        }
        for (key, value) in patch {
            match key.as_str() {
                "id" | "serverPath" => {}
                "backupConfig" => merge_json(&mut record["backupConfig"], value),
                _ => record[key] = value,
            }
        }
        ensure!(valid_record(record), "Invalid server record");
        Ok(())
    })
}

pub(crate) fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Junctions and other reparse points also redirect traversal.
        if metadata.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    metadata.file_type().is_symlink()
}

pub(crate) fn managed_root(root: &Path) -> Result<PathBuf> {
    let directory = root.join("servers");
    fs::create_dir_all(&directory)?;
    let metadata = fs::symlink_metadata(&directory)?;
    ensure!(
        metadata.is_dir() && !is_link(&metadata),
        "Invalid managed servers directory"
    );
    Ok(directory)
}

fn managed_server_folder(root: &Path, path: &Path) -> Result<Option<PathBuf>> {
    let Some(parent) = path.parent().filter(|_| path.is_absolute()) else {
        return Ok(None);
    };
    let Some(name) = path.file_name() else {
        return Ok(None);
    };
    let directory = managed_root(root)?.canonicalize()?;
    let parent = match parent.canonicalize() {
        Ok(parent) => parent,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if parent != directory {
        return Ok(None);
    }
    let candidate = directory.join(name);
    match fs::symlink_metadata(&candidate) {
        Ok(metadata) if metadata.is_dir() && !is_link(&metadata) => Ok(Some(candidate)),
        Ok(_) => Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn delete_server(app: &Arc<App>, id: &str) -> Result<Value> {
    if app.runtime.is_running(id) {
        let result = app.call("stopServer", &json!([id]))?;
        if result["success"] != true {
            return Ok(result);
        }
    }
    let _runtime_guard = app.runtime.begin_delete(id)?;
    let _backup_guard = app.backups.begin_delete(id)?;
    let _lock = app
        .store
        .lock()
        .map_err(|_| anyhow!("Server registry lock poisoned"))?;
    let mut records = load(&app.root)?;
    let index = records
        .iter()
        .position(|record| record["id"] == id && valid_record(record))
        .context("Server not found")?;
    let record = records.remove(index);
    let path = Path::new(
        record["serverPath"]
            .as_str()
            .context("Invalid server path")?,
    );
    if let Some(folder) = managed_server_folder(&app.root, path)? {
        let shared = records.iter().any(|other| {
            other["serverPath"]
                .as_str()
                .and_then(|path| Path::new(path).canonicalize().ok())
                .is_some_and(|path| path.starts_with(&folder))
        });
        if !shared {
            let quarantine =
                tempfile::tempdir_in(folder.parent().context("Invalid server folder")?)?;
            let moved = quarantine.path().join("server");
            fs::rename(&folder, &moved)?;
            if let Err(save_error) = save(&app.root, &records) {
                if let Err(restore_error) = fs::rename(&moved, &folder) {
                    let saved = quarantine.keep();
                    bail!(
                        "{save_error:#}; unable to restore server directory ({restore_error}); files are at {}",
                        saved.join("server").display()
                    );
                }
                return Err(save_error);
            }
            // Remove disk contents after the registry commit, outside its lock.
            drop(_lock);
            crate::runtime::forget_logs(app, id);
            quarantine.close().context(
                "Server was removed from the registry, but its files could not be fully deleted",
            )?;
            return Ok(json!({"success": true}));
        }
    }
    save(&app.root, &records)?;
    crate::runtime::forget_logs(app, id);
    Ok(json!({"success": true}))
}

pub(crate) fn system_memory() -> (u64, u64) {
    let total = sysinfo::System::new().map_or(0, |mut system| {
        system.refresh_memory();
        system.total_memory() / (1024 * 1024)
    });
    (
        total,
        (total * 4 / 5).min(total.saturating_sub(1024)).max(512),
    )
}

pub(crate) fn java_args(ram_mb: u64, jar_file: &str) -> Vec<String> {
    let max = ram_mb.max(256);
    let initial = (max / 5 * 2 + max % 5 * 2 / 5).max(256);
    let mut args = vec![format!("-Xms{initial}M"), format!("-Xmx{max}M")];
    args.extend(
        [
            "-XX:+DisableExplicitGC",
            "-XX:+ParallelRefProcEnabled",
            "-XX:+PerfDisableSharedMem",
            "-XX:+UnlockExperimentalVMOptions",
            "-XX:+UseG1GC",
            "-XX:G1HeapRegionSize=8M",
            "-XX:G1HeapWastePercent=5",
            "-XX:G1MaxNewSizePercent=40",
            "-XX:G1MixedGCCountTarget=4",
            "-XX:G1MixedGCLiveThresholdPercent=90",
            "-XX:G1NewSizePercent=30",
            "-XX:G1RSetUpdatingPauseTimePercent=5",
            "-XX:G1ReservePercent=20",
            "-XX:InitiatingHeapOccupancyPercent=15",
            "-XX:MaxGCPauseMillis=200",
            "-XX:MaxTenuringThreshold=1",
            "-XX:SurvivorRatio=32",
            "-Dusing.aikars.flags=https://mcflags.emc.gs",
            "-Daikars.new.flags=true",
            "-jar",
            jar_file,
            "nogui",
        ]
        .into_iter()
        .map(str::to_owned),
    );
    args
}

pub(crate) fn start_bat(ram_mb: u64, jar_file: &str) -> Result<String> {
    ensure!(files::valid_name(jar_file), "Invalid server JAR filename");
    let mut args = java_args(ram_mb.min(65_536), jar_file);
    let jar = args.len() - 2;
    args[jar] = format!("\"{}\"", jar_file.replace('%', "%%"));
    Ok(format!("@echo off\r\njava {}\r\npause\r\n", args.join(" ")))
}

fn player_counts(players: &str) -> Option<(&str, &str)> {
    let (online, max) = players.split_once('/')?;
    let (online, max) = (online.trim_end(), max.trim_start());
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    (digits(online) && digits(max)).then_some((online, max))
}

pub(crate) fn update_player_capacity(current: &str, max: &str) -> String {
    let Ok(max) = max.trim().parse::<f64>() else {
        return if current.is_empty() { "0/20" } else { current }.to_owned();
    };
    if !max.is_finite() || max < 1.0 || max.fract() != 0.0 {
        return if current.is_empty() { "0/20" } else { current }.to_owned();
    }
    let online = player_counts(current)
        .and_then(|(online, _)| online.parse::<u64>().ok())
        .unwrap_or(0);
    format!("{online}/{max}")
}

fn update_settings(app: &App, id: &str, settings: &Value) -> Result<()> {
    let settings = settings.as_object().context("Invalid server settings")?;
    amend(app, id, |record| {
        for key in [
            "javaPath",
            "priority",
            "backupConfig",
            "useNgrok",
            "ngrokUrl",
            "name",
        ] {
            let Some(value) = settings.get(key).filter(|value| !value.is_null()) else {
                continue;
            };
            match key {
                "backupConfig" => {
                    ensure!(value.is_object(), "Invalid backup settings");
                    ensure!(
                        value.get("intervalHours").is_none_or(|hours| {
                            hours
                                .as_f64()
                                .is_some_and(crate::backups::valid_backup_interval)
                        }),
                        "Invalid backup interval"
                    );
                    merge_json(&mut record[key], value.clone());
                }
                "javaPath" if value.as_str() == Some("") => {
                    record
                        .as_object_mut()
                        .context("Invalid server record")?
                        .remove(key);
                }
                "useNgrok" => {
                    ensure!(value.is_boolean(), "Invalid ngrok setting");
                    record[key] = value.clone();
                }
                "priority" => {
                    ensure!(
                        matches!(value.as_str(), Some("Low" | "Normal" | "High")),
                        "Invalid process priority"
                    );
                    record[key] = value.clone();
                }
                _ => {
                    ensure!(value.is_string(), "Invalid server setting: {key}");
                    record[key] = value.clone();
                }
            }
        }
        let root = Path::new(
            record["serverPath"]
                .as_str()
                .context("Invalid server path")?,
        );
        let updated_ram = if let Some(ram) = settings.get("ramMB").filter(|value| !value.is_null())
        {
            let (_, max) = system_memory();
            let ram = ram
                .as_f64()
                .context("Invalid RAM allocation")?
                .clamp(512.0, max as f64) as u64;
            let jar = record["jarFile"]
                .as_str()
                .filter(|name| !name.is_empty())
                .unwrap_or("server.jar");
            replace_bytes(
                &files::target(root, "start.bat", false)?,
                start_bat(ram, jar)?.as_bytes(),
            )?;
            Some(ram)
        } else {
            None
        };
        if let Some(enabled) = settings
            .get("analyticsEnabled")
            .filter(|value| !value.is_null())
        {
            let enabled = enabled.as_bool().context("Invalid analytics setting")?;
            let root = files::target(root, "", true)?;
            if enabled {
                crate::extras::install_analytics(&root)?;
            } else {
                crate::extras::uninstall_analytics(&root)?;
            }
            record["analyticsEnabled"] = json!(enabled);
        }
        if let Some(ram) = updated_ram {
            record["ramMB"] = json!(ram);
        }
        Ok(())
    })?;
    Ok(())
}

pub fn call(app: &Arc<App>, action: &str, args: &Value) -> Result<Value> {
    match action {
        "getServers" => return Ok(Value::Array(app.servers()?)),
        "getServer" => {
            let id = util::arg(args, 0)?;
            return Ok(app
                .servers()?
                .into_iter()
                .find(|record| record["id"] == id)
                .unwrap_or(Value::Null));
        }
        "openImportDialog" => return archive::pick_archive(),
        "pickServerIcon" => return icon::pick(),
        "importServer" => {
            return archive::import(
                app,
                Path::new(util::arg(args, 0)?),
                args[1].as_str().unwrap_or(""),
            );
        }
        _ => {}
    }
    let id = util::arg(args, 0)?;
    match action {
        "deleteServer" => return delete_server(app, id),
        "setServerIcon" | "clearServerIcon" => {
            let _editing = app.file_edits.lock().unwrap();
            return if action == "setServerIcon" {
                icon::set(app, id, Path::new(util::arg(args, 1)?))
            } else {
                icon::clear(app, id)
            };
        }
        "updateServerSettings" => {
            let _editing = app.file_edits.lock().unwrap();
            update_settings(app, id, &args[1])?;
        }
        "acceptEula" => {
            let _editing = app.file_edits.lock().unwrap();
            amend(app, id, |record| {
                let path = Path::new(
                    record["serverPath"]
                        .as_str()
                        .context("Invalid server path")?,
                );
                replace_bytes(&files::target(path, "eula.txt", false)?, b"eula=true\r\n")?;
                record["eulaAccepted"] = json!(true);
                Ok(())
            })?;
        }
        "openServerFolder" => {
            let root = app.server_path(id)?;
            open::that_detached(files::target(&root, "", true)?)?;
            return Ok(Value::Null);
        }
        "getServerDiskUsage" => {
            return Ok(json!({"success": true, "bytes": files::disk_usage(&app.server_path(id)?)}));
        }
        "exportServer" => return archive::export(app, id, args[1].as_str().map(Path::new)),
        "getServerProperties" => {
            return Ok(Value::Array(files::properties(&app.server_path(id)?)?));
        }
        "saveServerProperties" => {
            // Always taken before the registry lock, as in the icon and restore actions.
            let _editing = app.file_edits.lock().unwrap();
            amend(app, id, |record| {
                let path = Path::new(
                    record["serverPath"]
                        .as_str()
                        .context("Invalid server path")?,
                );
                if let Some(max) = files::save_properties(path, &args[1])? {
                    record["players"] = json!(update_player_capacity(
                        record["players"].as_str().unwrap_or(""),
                        max
                    ));
                }
                Ok(())
            })?;
        }
        "getWhitelist" | "getBanlist" => {
            return Ok(Value::Array(files::players(
                &app.server_path(id)?,
                action == "getBanlist",
            )?));
        }
        "saveWhitelist" | "saveBanlist" => {
            let root = app.server_path(id)?;
            let banned = action == "saveBanlist";
            let uuids = files::player_uuids(&root, &args[1], banned, |name| {
                files::mojang_uuid(&app.http, name)
            })?;
            let _editing = app.file_edits.lock().unwrap();
            files::save_players(&root, &args[1], banned, &uuids)?;
        }
        "listServerFiles" => {
            return Ok(Value::Array(files::list(
                &app.server_path(id)?,
                args[1].as_str().unwrap_or(""),
            )?));
        }
        "readServerFile" | "createServerFile" | "writeServerFile" | "deleteServerFile"
        | "renameServerFile" | "copyServerFile" => {
            let _editing = app.file_edits.lock().unwrap();
            return files::edit(
                &app.server_path(id)?,
                action,
                util::arg(args, 1)?,
                &args[2],
                &args[3],
            );
        }
        _ => bail!("Unknown server registry action: {action}"),
    }
    Ok(json!({"success": true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(path: &Path, name: &str) -> Value {
        json!({
            "id": "legacy", "name": name, "serverPath": path, "framework": "Fabric",
            "version": "1.20.1", "status": "Online", "players": "4/56",
            "jarFile": "fabric.jar", "backupConfig": {"enabled": true, "intervalHours": 3},
            "additionalLegacyField": [true, 42],
        })
    }

    #[test]
    fn registry_rotates_and_recovers_legacy_fields() -> Result<()> {
        let root = tempfile::tempdir()?;
        let directory = root.path().join("servers/legacy");
        fs::create_dir_all(&directory)?;
        let first = record(&directory, "First");
        let second = record(&directory, "Second");
        save(root.path(), std::slice::from_ref(&first))?;
        save(root.path(), std::slice::from_ref(&second))?;
        fs::write(root.path().join(REGISTRY), b"not JSON")?;
        assert_eq!(load(root.path())?, std::slice::from_ref(&second));
        fs::write(backup_path(root.path(), 0), b"not JSON")?;
        assert_eq!(load(root.path())?, [first]);
        fs::remove_file(backup_path(root.path(), 1))?;
        assert_eq!(load(root.path())?, [second]);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn registry_commit_survives_a_reader_without_delete_sharing() -> Result<()> {
        use std::{
            os::windows::fs::OpenOptionsExt,
            thread,
            time::{Duration, Instant},
        };

        let root = tempfile::tempdir()?;
        let folder = root.path().join("servers/legacy");
        fs::create_dir_all(&folder)?;
        save(root.path(), &[record(&folder, "Before")])?;
        let reader = fs::OpenOptions::new()
            .read(true)
            .share_mode(0x1)
            .open(root.path().join(REGISTRY))?;
        thread::scope(|scope| -> Result<()> {
            let writer = scope.spawn(|| save(root.path(), &[record(&folder, "After")]));
            let deadline = Instant::now() + Duration::from_millis(250);
            while !root.path().join("servers.json.tmp").exists()
                && !writer.is_finished()
                && Instant::now() < deadline
            {
                thread::sleep(Duration::from_millis(2));
            }
            thread::sleep(Duration::from_millis(40));
            drop(reader);
            writer.join().expect("registry writer panicked")
        })?;
        assert_eq!(load(root.path())?[0]["name"], "After");
        Ok(())
    }

    #[test]
    fn empty_latest_backup_does_not_resurrect_deleted_records() -> Result<()> {
        let root = tempfile::tempdir()?;
        save(root.path(), &[record(root.path(), "Deleted")])?;
        save(root.path(), &[])?;
        fs::remove_file(root.path().join(REGISTRY))?;
        assert!(load(root.path())?.is_empty());
        Ok(())
    }

    #[test]
    fn recovery_finds_orphan_jars_and_keeps_missing_records_offline() -> Result<()> {
        let root = tempfile::tempdir()?;
        let directory = root.path().join("servers/Some server");
        fs::create_dir_all(&directory)?;
        fs::write(directory.join("fabric.jar"), b"jar")?;
        fs::create_dir_all(root.path().join("servers/Not a server"))?;
        let recovered = load(root.path())?;
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0]["name"], "Some server");
        assert_eq!(load(root.path())?, recovered);
        save(
            root.path(),
            &[record(&root.path().join("missing"), "Missing")],
        )?;
        let missing = load(root.path())?;
        assert_eq!(missing[0]["name"], "Missing");
        assert_eq!(missing[0]["status"], "Offline");
        Ok(())
    }

    #[test]
    fn deletion_only_claims_direct_managed_directories() -> Result<()> {
        let root = tempfile::tempdir()?;
        let managed = managed_root(root.path())?;
        let server = managed.join("server");
        fs::create_dir_all(server.join("world"))?;
        assert!(managed_server_folder(root.path(), &managed)?.is_none());
        assert!(managed_server_folder(root.path(), root.path())?.is_none());
        assert!(managed_server_folder(root.path(), &server.join("world"))?.is_none());
        assert_eq!(
            managed_server_folder(root.path(), &server)?,
            Some(server.canonicalize()?)
        );
        Ok(())
    }

    #[test]
    fn backup_timestamp_and_settings_updates_keep_each_others_fields() -> Result<()> {
        let root = tempfile::tempdir()?;
        let app = App::new(root.path())?;
        let server_path = managed_root(root.path())?.join("legacy");
        fs::create_dir(&server_path)?;
        app.insert_server(record(&server_path, "Legacy"))?;
        app.patch_server(
            "legacy",
            json!({"backupConfig": {"lastBackupAt": "2026-04-04T00:00:00.000Z"}}),
        )?;
        update_settings(&app, "legacy", &json!({"backupConfig": {"enabled": false}}))?;
        for hours in [Value::Null, json!(0), json!(-1), json!(1e9), json!("4")] {
            let settings = json!({"backupConfig": {"intervalHours": hours}});
            assert!(update_settings(&app, "legacy", &settings).is_err());
        }
        assert_eq!(
            app.server("legacy")?["backupConfig"],
            json!({
                "enabled": false, "intervalHours": 3, "lastBackupAt": "2026-04-04T00:00:00.000Z",
            })
        );
        Ok(())
    }

    #[test]
    fn legacy_eula_uses_the_server_file_without_overriding_explicit_choices() -> Result<()> {
        let root = tempfile::tempdir()?;
        let app = App::new(root.path())?;
        let folder = managed_root(root.path())?.join("legacy");
        fs::create_dir(&folder)?;
        app.insert_server(record(&folder, "Legacy"))?;
        assert_eq!(app.server("legacy")?["eulaAccepted"], false);
        fs::write(folder.join("eula.txt"), b"#Minecraft EULA\r\neula=true\r\n")?;
        assert_eq!(app.server("legacy")?["eulaAccepted"], true);
        app.patch_server("legacy", json!({"eulaAccepted": false}))?;
        assert_eq!(app.server("legacy")?["eulaAccepted"], false);
        Ok(())
    }

    #[test]
    fn deleting_unmanaged_record_leaves_its_files_intact() -> Result<()> {
        let root = tempfile::tempdir()?;
        let app = App::new(root.path().join("catalyst"))?;
        let external = root.path().join("standalone");
        fs::create_dir(&external)?;
        fs::write(external.join("server.jar"), b"keep")?;
        app.insert_server(record(&external, "Standalone"))?;
        assert_eq!(delete_server(&app, "legacy")?["success"], true);
        assert!(app.servers()?.is_empty());
        assert_eq!(fs::read(external.join("server.jar"))?.as_slice(), b"keep");
        Ok(())
    }

    #[test]
    fn player_counts_leave_the_registry_snapshots_alone() -> Result<()> {
        let root = tempfile::tempdir()?;
        let app = App::new(root.path())?;
        let read = |index| fs::read(backup_path(root.path(), index));
        app.insert_server(record(root.path(), "First"))?;
        // Without a snapshot even a live field creates one.
        fs::remove_file(backup_path(root.path(), 0))?;
        app.patch_server("legacy", json!({"players": "1/56"}))?;
        assert!(read(0).is_ok());
        app.patch_server("legacy", json!({"name": "Second"}))?;
        let snapshots = [read(0)?, read(1)?];
        for online in 0..20 {
            let players = format!("{online}/56");
            app.patch_server(
                "legacy",
                json!({"players": players, "status": "Online", "ngrokUrl": null}),
            )?;
            assert_eq!(app.server("legacy")?["players"], players);
        }
        assert_eq!([read(0)?, read(1)?], snapshots);
        assert!(!backup_path(root.path(), 2).exists());

        let registry = root.path().join(REGISTRY);
        let written = fs::metadata(&registry)?.modified()?;
        std::thread::sleep(std::time::Duration::from_millis(30));
        app.patch_server("legacy", json!({"players": "19/56"}))?;
        assert_eq!(fs::metadata(&registry)?.modified()?, written);

        app.patch_server("legacy", json!({"name": "Third"}))?;
        assert_eq!(read(1)?, snapshots[0]);
        assert_eq!(read(2)?, snapshots[1]);
        Ok(())
    }

    #[test]
    fn saves_keep_invalid_records_and_a_damaged_registry() -> Result<()> {
        let root = tempfile::tempdir()?;
        let app = App::new(root.path())?;
        let registry = root.path().join(REGISTRY);
        let invalid = json!({"id": "broken", "name": "No version", "serverPath": root.path()});
        util::write_json(
            &registry,
            &json!([invalid, null, record(root.path(), "Valid")]),
        )?;
        assert_eq!(app.servers()?.len(), 1);
        assert!(
            app.patch_server("broken", json!({"players": "0/1"}))
                .is_err()
        );
        app.patch_server("legacy", json!({"name": "Renamed"}))?;
        let saved = util::read_json(&registry)?;
        assert_eq!(saved[0], invalid);
        assert_eq!(saved[1], Value::Null);
        assert_eq!(saved[2]["name"], "Renamed");

        fs::write(&registry, b"[{\"id\": \"cut off")?;
        app.patch_server("legacy", json!({"name": "Recovered"}))?;
        assert_eq!(app.server("legacy")?["name"], "Recovered");
        assert_eq!(fs::read(root.path().join(DAMAGED))?, b"[{\"id\": \"cut off");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn a_blocked_registry_is_not_replaced_by_an_older_snapshot() -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;

        let root = tempfile::tempdir()?;
        save(root.path(), &[record(root.path(), "Old")])?;
        write_registry(root.path(), &[record(root.path(), "Current")])?;
        let blocker = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(root.path().join(REGISTRY))?;
        assert!(load(root.path()).is_err());
        drop(blocker);
        assert_eq!(load(root.path())?[0]["name"], "Current");
        Ok(())
    }
}
