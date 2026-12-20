mod archive;

use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Condvar, Mutex, MutexGuard},
};

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::{App, runtime, util};
use archive::{BackupEntry, Kind};

#[derive(Default)]
pub struct Backups {
    activities: Mutex<HashMap<String, Activity>>,
    changed: Condvar,
    scheduler: Mutex<()>,
}

enum Activity {
    Starting,
    Deleting,
    Backup(Option<Status>),
    Restore(Option<Status>),
}

impl Activity {
    fn status(&self) -> Option<&Status> {
        match self {
            Self::Backup(status) | Self::Restore(status) => status.as_ref(),
            _ => None,
        }
    }

    fn status_slot(&mut self) -> &mut Option<Status> {
        match self {
            Self::Backup(status) | Self::Restore(status) => status,
            _ => unreachable!("backup requires a backup or restore guard"),
        }
    }
}

struct Status {
    percent: i32,
    stage: &'static str,
    files: Option<(usize, usize)>,
    cancelled: bool,
    notify: bool,
}

pub struct Operation<'a> {
    backups: &'a Backups,
    id: &'a str,
}

impl Drop for Operation<'_> {
    fn drop(&mut self) {
        let ended = self.backups.activities.lock().unwrap().remove(self.id);
        if matches!(ended, Some(Activity::Backup(_))) {
            self.backups.changed.notify_all();
        }
    }
}

impl Backups {
    pub fn begin_start<'a>(&'a self, id: &'a str) -> Result<Operation<'a>> {
        self.begin(id, Activity::Starting)
    }

    pub fn begin_start_after_backup<'a>(&'a self, id: &'a str) -> Result<Operation<'a>> {
        let activities = self
            .changed
            .wait_while(self.activities.lock().unwrap(), |active| {
                matches!(active.get(id), Some(Activity::Backup(_)))
            })
            .unwrap();
        self.reserve(id, Activity::Starting, activities)
    }

    pub fn begin_delete<'a>(&'a self, id: &'a str) -> Result<Operation<'a>> {
        self.begin(id, Activity::Deleting)
    }

    fn begin<'a>(&'a self, id: &'a str, activity: Activity) -> Result<Operation<'a>> {
        self.reserve(id, activity, self.activities.lock().unwrap())
    }

    fn reserve<'a>(
        &'a self,
        id: &'a str,
        activity: Activity,
        mut activities: MutexGuard<'_, HashMap<String, Activity>>,
    ) -> Result<Operation<'a>> {
        if let Some(active) = activities.get(id) {
            bail!(match active {
                Activity::Starting => "The server is starting",
                Activity::Deleting => "The server is being deleted",
                Activity::Backup(_) => "A backup is already in progress for this server",
                Activity::Restore(_) => "A backup is being restored for this server",
            });
        }
        activities.insert(id.to_owned(), activity);
        Ok(Operation { backups: self, id })
    }

    fn check_cancelled(&self, id: &str) -> Result<()> {
        let activities = self.activities.lock().unwrap();
        ensure!(
            !activities[id].status().unwrap().cancelled,
            "Backup cancelled"
        );
        Ok(())
    }
}

fn backup_progress(
    app: &App,
    id: &str,
    percent: i32,
    stage: &'static str,
    files: Option<(usize, usize)>,
) -> Result<()> {
    let mut activities = app.backups.activities.lock().unwrap();
    let status = activities
        .get_mut(id)
        .unwrap()
        .status_slot()
        .as_mut()
        .unwrap();
    ensure!(!status.cancelled, "Backup cancelled");
    status.percent = percent;
    status.stage = stage;
    status.files = files;
    if status.notify {
        let mut event = json!({"serverId": id, "percent": percent, "stage": stage});
        if let Some((processed, total)) = files {
            event["processedFiles"] = json!(processed);
            event["totalFiles"] = json!(total);
        }
        app.publish("backupProgress", event);
    }
    Ok(())
}

fn cancel_backup(app: &App, id: &str) -> bool {
    let mut activities = app.backups.activities.lock().unwrap();
    let Some(activity @ (Activity::Backup(_) | Activity::Restore(_))) = activities.get_mut(id)
    else {
        return false;
    };
    let Some(status) = activity.status_slot().as_mut() else {
        return false;
    };
    if !status.cancelled && status.notify {
        app.publish(
            "backupProgress",
            json!({"serverId": id, "percent": -1, "error": "Backup cancelled"}),
        );
    }
    status.cancelled = true;
    true
}

fn backup_status(app: &App, id: &str) -> Value {
    let activities = app.backups.activities.lock().unwrap();
    let Some(status) = activities.get(id).and_then(Activity::status) else {
        return Value::Null;
    };
    let mut payload = json!({
        "serverId": id,
        "inProgress": true,
        "percent": status.percent,
        "stage": status.stage,
    });
    if let Some((processed, total)) = status.files {
        payload["processedFiles"] = json!(processed);
        payload["totalFiles"] = json!(total);
    }
    payload
}

fn backup(
    app: &Arc<App>,
    id: &str,
    root: &Path,
    name: Option<&str>,
    kind: Kind,
    notify: bool,
) -> Result<Value> {
    {
        let mut activities = app.backups.activities.lock().unwrap();
        *activities.get_mut(id).unwrap().status_slot() = Some(Status {
            percent: 0,
            stage: "calculating",
            files: None,
            cancelled: false,
            notify,
        });
        if notify {
            app.publish(
                "backupProgress",
                json!({"serverId": id, "percent": 0, "stage": "calculating"}),
            );
        }
    }

    let staged = (|| {
        let directory = archive::backup_dir(root)?;
        std::fs::create_dir_all(&directory)?;
        let (filename, name) = archive::backup_name(name, kind, &util::now());
        let path = directory.join(&filename);
        let mut temporary = tempfile::NamedTempFile::new_in(&directory)?;
        app.backups.check_cancelled(id)?;
        let live = app.runtime.is_running(id);
        let written = (|| {
            if live {
                runtime::flush_for_backup(app, id)?;
            }
            archive::write_zip(
                root,
                temporary.as_file_mut(),
                || app.backups.check_cancelled(id),
                |percent, processed, total| {
                    backup_progress(app, id, percent, "archiving", Some((processed, total)))
                },
            )
        })();
        let resumed = if live {
            runtime::finish_backup(app, id)
        } else {
            Ok(())
        };
        if let Err(error) = &resumed {
            eprintln!("[BACKUP] Could not finalize live backup for {id}: {error:#}");
        }
        written?;
        resumed?;
        let entry = BackupEntry::new(name, filename, path, temporary.as_file(), kind)?;
        Ok((temporary, entry))
    })();

    // Serialize the final rename against cancellation so a cancelled archive is never published.
    let mut activities = app.backups.activities.lock().unwrap();
    let status = activities
        .get_mut(id)
        .unwrap()
        .status_slot()
        .take()
        .unwrap();
    if status.cancelled {
        return Err(anyhow::anyhow!("Backup cancelled"));
    }
    let result: Result<Value> = staged.and_then(|(temporary, entry)| {
        temporary.persist_noclobber(&entry.path)?;
        Ok(serde_json::to_value(entry)?)
    });
    if status.notify {
        match &result {
            Ok(entry) => {
                app.publish(
                    "backupProgress",
                    json!({"serverId": id, "percent": 100, "stage": "complete"}),
                );
                app.publish("backupCompleted", json!({"serverId": id, "backup": entry}));
            }
            Err(error) => app.publish(
                "backupProgress",
                json!({"serverId": id, "percent": -1, "error": error.to_string()}),
            ),
        }
    }
    result
}

fn manual(app: &Arc<App>, id: &str, name: Option<&str>) -> Result<Value> {
    let _operation = app.backups.begin(id, Activity::Backup(None))?;
    let root = app.server_path(id)?;
    let entry = backup(app, id, &root, name, Kind::Manual, true)?;
    Ok(json!({"success": true, "started": true, "backup": entry}))
}

fn delete(app: &App, id: &str, filename: &str) -> Result<Value> {
    let root = app.server_path(id)?;
    let activities = app.backups.activities.lock().unwrap();
    ensure!(
        !matches!(
            activities.get(id),
            Some(Activity::Restore(_) | Activity::Deleting)
        ),
        "A backup or server deletion is in progress"
    );
    let path = archive::existing_archive(&root, filename, "File not found")?;
    std::fs::remove_file(path)?;
    Ok(json!({"success": true}))
}

fn restore(app: &Arc<App>, id: &str, filename: &str) -> Result<Value> {
    let _operation = app.backups.begin(id, Activity::Restore(None))?;
    ensure!(
        !app.runtime.is_running(id),
        "Stop the server before restoring a backup"
    );
    let root = app.server_path(id)?.canonicalize()?;
    let archive_path = archive::existing_archive(&root, filename, "Backup file not found")?;
    let staged = archive::stage_restore(&root, &archive_path)?;
    let name = format!("Before restore {}", Utc::now().format("%Y-%m-%d %H:%M"));
    backup(app, id, &root, Some(&name), Kind::Manual, false)
        .context("Could not create the pre-restore safety backup")?;
    archive::restore(staged, &root)?;
    Ok(json!({"success": true}))
}

pub fn call(app: &Arc<App>, action: &str, args: &Value) -> Result<Value> {
    let id = util::arg(args, 0)?;
    let result = match action {
        "createBackup" => manual(app, id, args[1].as_str()),
        "getBackups" => {
            let Ok(root) = app.server_path(id) else {
                return Ok(json!([]));
            };
            return Ok(serde_json::to_value(archive::list(&root)?)?);
        }
        "getBackupStatus" => return Ok(backup_status(app, id)),
        "cancelBackup" => return Ok(json!({"success": cancel_backup(app, id)})),
        "isBackupInProgress" => {
            let activities = app.backups.activities.lock().unwrap();
            return Ok(json!(
                activities.get(id).and_then(Activity::status).is_some()
            ));
        }
        "deleteBackup" => delete(app, id, util::arg(args, 1)?),
        "restoreBackup" => restore(app, id, util::arg(args, 1)?),
        _ => bail!("Unknown backup action: {action}"),
    };
    Ok(result.unwrap_or_else(|error| json!({"success": false, "error": format!("{error:#}")})))
}

fn is_due(server: &Value, now: DateTime<Utc>) -> bool {
    let config = &server["backupConfig"];
    let Some(hours) = config["intervalHours"].as_f64() else {
        return false;
    };
    if config["enabled"] != true {
        return false;
    }
    let last = match config["lastBackupAt"].as_str().filter(|s| !s.is_empty()) {
        Some(stamp) => {
            let Ok(date) = DateTime::parse_from_rfc3339(stamp) else {
                return false;
            };
            date.with_timezone(&Utc)
        }
        None => DateTime::UNIX_EPOCH,
    };
    now.signed_duration_since(last).num_milliseconds() as f64 > hours * 3_600_000.0
}

pub fn tick(app: &Arc<App>) {
    let Ok(_running) = app.backups.scheduler.try_lock() else {
        return;
    };
    let servers = match app.servers() {
        Ok(servers) => servers,
        Err(error) => {
            eprintln!("[AUTO_BACKUP] Could not list servers: {error:#}");
            return;
        }
    };
    for server in servers {
        let Some(id) = server["id"].as_str() else {
            continue;
        };
        if !is_due(&server, Utc::now()) {
            continue;
        }
        let Ok(_operation) = app.backups.begin(id, Activity::Backup(None)) else {
            continue;
        };
        let result = (|| -> Result<()> {
            if is_due(&app.server(id)?, Utc::now()) {
                let root = app.server_path(id)?;
                backup(app, id, &root, None, Kind::Auto, false)?;
                app.patch_server(id, json!({"backupConfig": {"lastBackupAt": util::now()}}))?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            eprintln!("[AUTO_BACKUP] Backup failed for {id}: {error:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_backup_obeys_the_configured_interval() {
        let now = DateTime::parse_from_rfc3339("2026-04-04T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let mut server = json!({"backupConfig": {"enabled": true, "intervalHours": 4}});
        assert!(is_due(&server, now));
        server["backupConfig"]["lastBackupAt"] = json!("2026-04-04T06:00:00Z");
        assert!(!is_due(&server, now));
        server["backupConfig"]["lastBackupAt"] = json!("2026-04-04T05:59:59.999Z");
        assert!(is_due(&server, now));
        server["backupConfig"]["lastBackupAt"] = json!("not a date");
        assert!(!is_due(&server, now));
        server["backupConfig"]["lastBackupAt"] = Value::Null;
        server["backupConfig"]["enabled"] = json!(false);
        assert!(!is_due(&server, now));
    }

    #[test]
    fn restore_excludes_start_backup_and_delete_of_the_same_server() {
        let backups = Backups::default();
        let restore = backups.begin("one", Activity::Restore(None)).unwrap();
        assert!(backups.begin_start("one").is_err());
        assert!(backups.begin_delete("one").is_err());
        assert!(backups.begin("one", Activity::Backup(None)).is_err());
        let _other = backups.begin_start("two").unwrap();
        drop(restore);
        let _start = backups.begin_start("one").unwrap();
        assert!(backups.begin("one", Activity::Restore(None)).is_err());
    }
}
