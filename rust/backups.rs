mod archive;

use std::{
    collections::HashMap,
    io::{self, Read},
    path::Path,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::{App, runtime, util};
use archive::{BackupEntry, Kind};

/// Pause after a failed automatic backup, so a lasting problem doesn't archive the world nonstop.
const RETRY_DELAY: Duration = Duration::from_secs(10 * 60);
/// Used when the schedule is on but has no valid interval.
pub const DEFAULT_BACKUP_HOURS: f64 = 24.0;
const CLOSING: &str = "Catalyst is shutting down";

/// Whether automatic backups can run every `hours`: from 6 minutes to a year.
pub fn valid_backup_interval(hours: f64) -> bool {
    (0.1..=8760.0).contains(&hours)
}

#[derive(Default)]
pub struct Backups {
    activities: Mutex<Activities>,
    changed: Condvar,
    /// Held during a scheduler run; holds the time of each server's last failure.
    scheduler: Mutex<HashMap<String, Instant>>,
}

#[derive(Default)]
struct Activities {
    closing: bool,
    servers: HashMap<String, Activity>,
}

enum Activity {
    Starting,
    Deleting,
    Exporting,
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

    fn status_slot(&mut self) -> Option<&mut Option<Status>> {
        match self {
            Self::Backup(status) | Self::Restore(status) => Some(status),
            _ => None,
        }
    }

    fn stops_on_quit(&self) -> bool {
        matches!(self, Self::Backup(_) | Self::Restore(_) | Self::Exporting)
    }
}

impl Activities {
    fn slot(&mut self, id: &str) -> Result<&mut Option<Status>> {
        self.servers
            .get_mut(id)
            .and_then(Activity::status_slot)
            .context("The backup is no longer running")
    }

    /// The running backup of a server, unless someone cancelled it.
    fn running(&mut self, id: &str) -> Result<&mut Status> {
        let status = self
            .slot(id)?
            .as_mut()
            .context("The backup is no longer running")?;
        ensure!(!status.cancelled, Cancelled);
        Ok(status)
    }
}

#[derive(Debug)]
struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Backup cancelled")
    }
}

impl std::error::Error for Cancelled {}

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
        let ended = self
            .backups
            .activities
            .lock()
            .unwrap()
            .servers
            .remove(self.id);
        if ended.is_some_and(|activity| activity.stops_on_quit()) {
            self.backups.changed.notify_all();
        }
    }
}

impl Backups {
    /// Refuses new backups, restores and exports and cancels the running ones: an archive of a
    /// large world takes minutes, and nobody wants to wait that long to quit. A restore that
    /// already replaces the server's files can't be cancelled any more.
    pub fn close(&self) {
        let mut activities = self.activities.lock().unwrap();
        activities.closing = true;
        for status in activities.servers.values_mut() {
            if let Some(Some(status)) = status.status_slot() {
                status.cancelled = true;
            }
        }
    }

    /// Waits until everything that [`Self::close`] cancelled has cleaned up.
    pub fn wait_until_idle(&self) {
        drop(
            self.changed
                .wait_while(self.activities.lock().unwrap(), |active| {
                    active.servers.values().any(Activity::stops_on_quit)
                })
                .unwrap(),
        );
    }

    /// What someone asked for and quitting would cancel. Automatic backups are left out,
    /// because they run again after the next start.
    pub fn lost_on_quit(&self) -> Option<&'static str> {
        let activities = self.activities.lock().unwrap();
        activities
            .servers
            .values()
            .find_map(|activity| match activity {
                Activity::Backup(Some(status)) if status.notify => Some("backup"),
                Activity::Restore(_) => Some("restore"),
                Activity::Exporting => Some("export"),
                _ => None,
            })
    }

    /// A reader that fails as soon as Catalyst closes, for copies without a progress display.
    pub fn until_closing<'a>(&'a self, source: impl Read + 'a) -> impl Read + 'a {
        struct UntilClosing<'a, R>(&'a Backups, R);
        impl<R: Read> Read for UntilClosing<'_, R> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if self.0.activities.lock().unwrap().closing {
                    return Err(io::Error::other(CLOSING));
                }
                self.1.read(buffer)
            }
        }
        UntilClosing(self, source)
    }

    pub fn begin_start<'a>(&'a self, id: &'a str) -> Result<Operation<'a>> {
        self.begin(id, Activity::Starting)
    }

    pub fn begin_start_after_backup<'a>(&'a self, id: &'a str) -> Result<Operation<'a>> {
        let activities = self
            .changed
            .wait_while(self.activities.lock().unwrap(), |active| {
                matches!(active.servers.get(id), Some(Activity::Backup(_)))
            })
            .unwrap();
        self.reserve(id, Activity::Starting, activities)
    }

    pub fn begin_delete<'a>(&'a self, id: &'a str) -> Result<Operation<'a>> {
        self.begin(id, Activity::Deleting)
    }

    pub fn begin_export<'a>(&'a self, id: &'a str) -> Result<Operation<'a>> {
        self.begin(id, Activity::Exporting)
    }

    fn begin<'a>(&'a self, id: &'a str, activity: Activity) -> Result<Operation<'a>> {
        self.reserve(id, activity, self.activities.lock().unwrap())
    }

    fn reserve<'a>(
        &'a self,
        id: &'a str,
        activity: Activity,
        mut activities: MutexGuard<'_, Activities>,
    ) -> Result<Operation<'a>> {
        ensure!(!activities.closing || !activity.stops_on_quit(), CLOSING);
        if let Some(active) = activities.servers.get(id) {
            bail!(match active {
                Activity::Starting => "The server is starting",
                Activity::Deleting => "The server is being deleted",
                Activity::Exporting => "The server is being exported",
                Activity::Backup(_) => "A backup is already in progress for this server",
                Activity::Restore(_) => "A backup is being restored for this server",
            });
        }
        activities.servers.insert(id.to_owned(), activity);
        Ok(Operation { backups: self, id })
    }

    fn check_cancelled(&self, id: &str) -> Result<()> {
        self.activities.lock().unwrap().running(id).map(|_| ())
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
    let status = activities.running(id)?;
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
    let Ok(Some(status)) = activities.slot(id) else {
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
    let Some(status) = activities.servers.get(id).and_then(Activity::status) else {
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
        let cancelled = activities.closing;
        *activities.slot(id)? = Some(Status {
            percent: 0,
            stage: "calculating",
            files: None,
            cancelled,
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
        let mut temporary = archive::temporary_archive(&directory)?;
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
            runtime::log(
                app,
                id,
                &format!("Could not finalize the live backup: {error:#}"),
                "stderr",
            );
        }
        written?;
        resumed?;
        // A restore relies on this file, so it must survive a power loss once it is listed.
        temporary.as_file().sync_all()?;
        let entry = BackupEntry::new(name, filename, path, temporary.as_file(), kind)?;
        Ok((temporary, entry))
    })();

    // Serialize the final rename against cancellation so a cancelled archive is never published.
    let mut activities = app.backups.activities.lock().unwrap();
    let status = activities
        .slot(id)?
        .take()
        .context("The backup is no longer running")?;
    ensure!(!status.cancelled, Cancelled);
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
            activities.servers.get(id),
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
    let staged = archive::stage_restore(&root, &archive_path, &app.backups)?;
    let name = format!("Before restore {}", Utc::now().format("%Y-%m-%d %H:%M"));
    backup(app, id, &root, Some(&name), Kind::Manual, false).map_err(|error| {
        if error.is::<Cancelled>() {
            anyhow::anyhow!("Restore cancelled")
        } else {
            error.context("Could not create the pre-restore safety backup")
        }
    })?;
    // Saves from the editor or the settings must not land between the old and the new files.
    let editing = app.file_edits.lock().unwrap();
    let registry = app.store.lock().unwrap();
    let previous = archive::restore(staged, &root)?;
    drop((editing, registry));
    drop(previous);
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
                activities
                    .servers
                    .get(id)
                    .and_then(Activity::status)
                    .is_some()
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
    let hours = config["intervalHours"]
        .as_f64()
        .unwrap_or(DEFAULT_BACKUP_HOURS);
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
    // A date in the future comes from a wrong clock and would hold back every backup until then.
    last > now || now.signed_duration_since(last).num_milliseconds() as f64 > hours * 3_600_000.0
}

pub fn tick(app: &Arc<App>) {
    let Ok(mut failures) = app.backups.scheduler.try_lock() else {
        return;
    };
    let servers = match app.servers() {
        Ok(servers) => servers,
        Err(error) => {
            util::warn(&format!("[AUTO_BACKUP] Could not list servers: {error:#}"));
            return;
        }
    };
    failures.retain(|id, _| servers.iter().any(|server| server["id"] == id.as_str()));
    for server in servers {
        // Closing Catalyst must not wait for the backups of all remaining servers.
        if app.backups.activities.lock().unwrap().closing {
            break;
        }
        let Some(id) = server["id"].as_str() else {
            continue;
        };
        if !is_due(&server, Utc::now()) {
            continue;
        }
        if failures
            .get(id)
            .is_some_and(|failed| failed.elapsed() < RETRY_DELAY)
        {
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
        failures.remove(id);
        if let Err(error) = result {
            failures.insert(id.to_owned(), Instant::now());
            // The server's console is the one place where people see it.
            runtime::log(
                app,
                id,
                &format!("Automatic backup failed: {error:#}"),
                "stderr",
            );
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
        server["backupConfig"]["lastBackupAt"] = json!("2031-01-01T00:00:00Z");
        assert!(is_due(&server, now), "a wrong clock stopped the schedule");
        server["backupConfig"]["lastBackupAt"] = json!("not a date");
        assert!(!is_due(&server, now));
        // Older versions of the terminal app stored "NaN" as null.
        server["backupConfig"]["intervalHours"] = Value::Null;
        server["backupConfig"]["lastBackupAt"] = json!("2026-04-03T09:00:00Z");
        assert!(
            is_due(&server, now),
            "a missing interval stopped the schedule"
        );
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

    #[test]
    fn shutdown_waits_for_backups_and_restores_and_refuses_new_ones() -> Result<()> {
        use std::{
            fs,
            sync::mpsc,
            thread,
            time::{Duration, Instant},
        };

        let temp = tempfile::tempdir()?;
        let app = App::new(temp.path())?;
        let backup = app.backups.begin("two", Activity::Backup(None))?;
        let operation = app.backups.begin("one", Activity::Restore(None))?;
        let live = temp.path().join("live.dat");
        let previous = temp.path().join("previous.dat");
        fs::write(&live, b"before")?;
        fs::rename(&live, &previous)?;
        let (done, finished) = mpsc::channel();
        let closing = Arc::clone(&app);
        let shutdown = thread::spawn(move || {
            closing.shutdown();
            let _ = done.send(());
        });
        let until = Instant::now() + Duration::from_secs(5);
        while !app.backups.activities.lock().unwrap().closing {
            ensure!(Instant::now() < until, "Shutdown did not start.");
            thread::yield_now();
        }
        let refused = app.call("restoreBackup", &json!(["another", "backup.zip"]))?;
        assert_eq!(refused["error"], "Catalyst is shutting down");
        assert!(
            app.backups
                .begin("another", Activity::Backup(None))
                .is_err()
        );
        assert!(matches!(
            finished.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        fs::rename(previous, &live)?;
        drop(operation);
        assert!(
            finished.recv_timeout(Duration::from_millis(100)).is_err(),
            "shutdown did not wait for the backup"
        );
        drop(backup);
        finished.recv_timeout(Duration::from_secs(5))?;
        shutdown.join().unwrap();
        assert_eq!(fs::read(live)?, b"before");
        Ok(())
    }

    #[test]
    fn quitting_cancels_backups_and_stops_copies() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let app = App::new(temp.path())?;
        let status = |notify| {
            Activity::Backup(Some(Status {
                percent: 5,
                stage: "archiving",
                files: None,
                cancelled: false,
                notify,
            }))
        };
        let automatic = app.backups.begin("one", status(false))?;
        assert_eq!(app.lost_on_quit(), None);
        let manual = app.backups.begin("two", status(true))?;
        assert_eq!(app.lost_on_quit(), Some("backup"));
        let mut copied = app.backups.until_closing(&b"world"[..]);
        assert_eq!(copied.read(&mut [0; 2])?, 2);

        app.backups.close();
        assert!(app.backups.check_cancelled("one").is_err());
        assert!(app.backups.check_cancelled("two").is_err());
        assert!(copied.read(&mut [0; 2]).is_err());
        assert!(app.backups.begin_export("three").is_err());
        drop((automatic, manual));
        app.backups.wait_until_idle();
        Ok(())
    }

    #[test]
    fn a_cancelled_restore_says_so_and_changes_nothing() -> Result<()> {
        use std::{fs, thread};

        let temp = tempfile::tempdir()?;
        let app = App::new(temp.path())?;
        let root = temp.path().join("server");
        fs::create_dir(&root)?;
        app.insert_server(json!({"id": "test", "name": "Test", "serverPath": root, "framework": "Vanilla", "version": "1.21"}))?;
        assert!(backup(&app, "test", &root, None, Kind::Manual, false).is_err());
        for index in 0..300 {
            fs::write(root.join(format!("{index}.dat")), b"old")?;
        }
        let entry = manual(&app, "test", None)?;
        fs::write(root.join("0.dat"), b"new")?;
        let error = thread::scope(|scope| {
            let restoring = scope
                .spawn(|| restore(&app, "test", entry["backup"]["filename"].as_str().unwrap()));
            while !cancel_backup(&app, "test") && !restoring.is_finished() {
                thread::yield_now();
            }
            restoring.join().unwrap().unwrap_err()
        });
        assert_eq!(error.to_string(), "Restore cancelled");
        assert_eq!(fs::read(root.join("0.dat"))?, b"new");
        assert_eq!(archive::list(&root)?.len(), 1);
        Ok(())
    }

    #[test]
    fn restore_keeps_backup_history_and_respects_the_volumes_case_rules() -> Result<()> {
        use std::fs;

        let temp = tempfile::tempdir()?;
        let app = App::new(temp.path())?;
        let root = temp.path().join("server");
        let capitalized = root.join("Backups");
        fs::create_dir_all(&capitalized)?;
        let lowercase = root.join("backups");
        let distinct = !lowercase.is_dir();
        fs::create_dir_all(&lowercase)?;
        fs::write(lowercase.join("older.zip"), b"old archive")?;
        if distinct {
            fs::write(capitalized.join("world.dat"), b"ordinary server data")?;
        }
        app.insert_server(json!({"id": "test", "name": "Test", "serverPath": root, "framework": "Vanilla", "version": "1.21"}))?;
        let result = manual(&app, "test", Some("Source"))?;
        let filename = result["backup"]["filename"].as_str().unwrap();
        let source = fs::read(lowercase.join(filename))?;
        let zip = zip::ZipArchive::new(std::io::Cursor::new(&source))?;
        assert_eq!(zip.len(), usize::from(distinct));
        if distinct {
            fs::write(capitalized.join("world.dat"), b"changed")?;
        }
        restore(&app, "test", filename)?;
        assert_eq!(fs::read(lowercase.join(filename))?, source);
        assert_eq!(fs::read(lowercase.join("older.zip"))?, b"old archive");
        assert_eq!(archive::list(&root)?.len(), 3);
        if distinct {
            assert_eq!(
                fs::read(capitalized.join("world.dat"))?,
                b"ordinary server data"
            );
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_directory_prevents_a_backup_and_restore() -> Result<()> {
        use std::{fs, os::unix::fs::PermissionsExt};

        let temp = tempfile::tempdir()?;
        let app = App::new(temp.path())?;
        let root = temp.path().join("server");
        fs::create_dir(&root)?;
        app.insert_server(json!({"id": "test", "name": "Test", "serverPath": root, "framework": "Vanilla", "version": "1.21"}))?;
        fs::write(root.join("level.dat"), b"old world")?;
        let original = manual(&app, "test", Some("Source"))?;
        let filename = original["backup"]["filename"].as_str().unwrap();
        fs::write(root.join("level.dat"), b"current world")?;
        let blocked = root.join("unreadable");
        fs::create_dir(&blocked)?;
        fs::write(blocked.join("secret.dat"), b"keep")?;
        fs::set_permissions(&blocked, fs::Permissions::from_mode(0o000))?;
        let (backup, restored) = if fs::read_dir(&blocked).is_err() {
            (manual(&app, "test", None), restore(&app, "test", filename))
        } else {
            fs::set_permissions(&blocked, fs::Permissions::from_mode(0o700))?;
            return Ok(());
        };
        fs::set_permissions(&blocked, fs::Permissions::from_mode(0o700))?;
        assert!(backup.is_err());
        assert!(
            restored
                .unwrap_err()
                .to_string()
                .contains("pre-restore safety backup")
        );
        assert_eq!(archive::list(&root)?.len(), 1);
        assert_eq!(fs::read(root.join("level.dat"))?, b"current world");
        assert_eq!(fs::read(blocked.join("secret.dat"))?, b"keep");
        Ok(())
    }

    #[test]
    fn a_failed_automatic_backup_waits_before_the_next_attempt() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let app = App::new(temp.path())?;
        let root = temp.path().join("server");
        app.insert_server(json!({"id": "test", "name": "Test", "serverPath": root, "framework": "Vanilla", "version": "1.21", "backupConfig": {"enabled": true, "intervalHours": 1}}))?;
        tick(&app);
        std::fs::create_dir(&root)?;
        tick(&app);
        assert!(archive::list(&root)?.is_empty());
        let logs = app.call("getServerLogs", &json!(["test"]))?;
        assert!(
            logs[0]["text"]
                .as_str()
                .unwrap()
                .contains("Automatic backup failed")
        );
        app.backups.scheduler.lock().unwrap().clear();
        tick(&app);
        assert_eq!(archive::list(&root)?.len(), 1);
        tick(&app);
        assert_eq!(archive::list(&root)?.len(), 1);
        app.backups
            .scheduler
            .lock()
            .unwrap()
            .insert("deleted".into(), Instant::now());
        app.call("deleteServer", &json!(["test"]))?;
        assert_eq!(app.call("getServerLogs", &json!(["test"]))?, json!([]));
        tick(&app);
        assert!(app.backups.scheduler.lock().unwrap().is_empty());
        Ok(())
    }
}
