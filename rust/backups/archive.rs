use std::{
    cmp::Reverse,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Datelike, Local, SecondsFormat, TimeZone, Timelike, Utc};
use serde::Serialize;
use tempfile::TempDir;
use walkdir::WalkDir;
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::util;

const DIRECTORY: &str = "backups";

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Kind {
    Manual,
    Auto,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BackupEntry {
    name: String,
    filename: String,
    pub path: PathBuf,
    size: u64,
    created_at: String,
    #[serde(rename = "type")]
    kind: Kind,
}

impl BackupEntry {
    pub fn new(
        name: String,
        filename: String,
        path: PathBuf,
        file: &File,
        kind: Kind,
    ) -> Result<Self> {
        Ok(Self {
            name,
            filename,
            path,
            size: file.metadata()?.len(),
            created_at: util::now(),
            kind,
        })
    }
}

fn backup_component(name: &str) -> bool {
    if cfg!(windows) {
        name.eq_ignore_ascii_case(DIRECTORY)
    } else {
        name == DIRECTORY
    }
}

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Reparse points include junctions, which can redirect an otherwise ordinary directory.
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

pub(super) fn backup_dir(root: &Path) -> Result<PathBuf> {
    ensure!(root.is_dir(), "Server path is invalid or missing");
    let path = root.join(DIRECTORY);
    match fs::symlink_metadata(&path) {
        Ok(metadata) => ensure!(
            metadata.is_dir() && !is_link(&metadata),
            "Invalid backups directory"
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(path)
}

pub(super) fn backup_name(name: Option<&str>, kind: Kind, now: &str) -> (String, String) {
    let (label, suffix) = match kind {
        Kind::Manual => ("Manual Backup", "manual"),
        Kind::Auto => ("Automatic Backup", "auto"),
    };
    let (label, suffix) = name.filter(|s| !s.trim().is_empty()).map_or_else(
        || (label.to_owned(), suffix.to_owned()),
        |name| {
            let safe = name.encode_utf16().map(|unit| match unit {
                45 | 48..=57 | 65..=90 | 95 | 97..=122 => (unit as u8) as char,
                _ => '_',
            });
            (name.trim().to_owned(), safe.collect())
        },
    );
    let timestamp = now.replace([':', '.'], "-");
    (format!("backup-{timestamp}-{suffix}.zip"), label)
}

fn archived_label(filename: &str) -> (String, Kind) {
    if filename.contains("-auto.zip") {
        return ("Automatic Backup".to_owned(), Kind::Auto);
    }
    let name = match filename.strip_prefix("backup-") {
        Some(rest) => {
            let name = rest
                .char_indices()
                .skip(20)
                .find(|&(_, ch)| ch == '-')
                .map_or(rest, |(idx, _)| &rest[idx + 1..]);
            name.replacen(".zip", "", 1).replace('_', " ")
        }
        None => filename.replace('_', " "),
    };
    (name, Kind::Manual)
}

pub(super) fn list(root: &Path) -> Result<Vec<BackupEntry>> {
    if !root.is_dir() {
        return Ok(Vec::new());
    }
    let dir = backup_dir(root)?;
    let children = match fs::read_dir(dir) {
        Ok(children) => children,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut entries = Vec::new();
    for child in children {
        let child = child?;
        let Ok(filename) = child.file_name().into_string() else {
            continue;
        };
        if !filename.ends_with(".zip") {
            continue;
        }
        let Ok(metadata) = child.metadata() else {
            continue;
        };
        if !metadata.is_file() || is_link(&metadata) {
            continue;
        }
        let created = metadata
            .created()
            .or_else(|_| metadata.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let (name, kind) = archived_label(&filename);
        entries.push((
            created,
            BackupEntry {
                name,
                filename,
                path: child.path(),
                size: metadata.len(),
                created_at: DateTime::<Utc>::from(created)
                    .to_rfc3339_opts(SecondsFormat::Millis, true),
                kind,
            },
        ));
    }
    entries.sort_unstable_by_key(|(created, _)| Reverse(*created));
    Ok(entries.into_iter().map(|(_, entry)| entry).collect())
}

fn safe_component(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['\0', '/', '\\'])
        && (!cfg!(windows) || util::file_name_is_safe(name))
}

pub(super) fn existing_archive(root: &Path, filename: &str, missing: &str) -> Result<PathBuf> {
    let filename = filename.trim();
    ensure!(
        safe_component(filename)
            && util::file_name_is_safe(filename)
            && filename.ends_with(".zip")
            && filename.encode_utf16().count() <= 255,
        "Invalid filename"
    );
    let dir = backup_dir(root)?;
    let path = dir.join(filename);
    match fs::symlink_metadata(&path) {
        Ok(metadata) => ensure!(metadata.is_file() && !is_link(&metadata), "Access denied"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => bail!("{missing}"),
        Err(error) => return Err(error.into()),
    }
    Ok(path)
}

fn entry_options(file: &File, size: u64) -> Result<SimpleFileOptions> {
    let metadata = file.metadata()?;
    let mut options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(1))
        .large_file(size >= (u32::MAX as u64) / 2);
    if let Ok(modified) = metadata.modified() {
        let time = DateTime::<Local>::from(modified);
        if let Ok(timestamp) = zip::DateTime::from_date_and_time(
            time.year() as u16,
            time.month() as u8,
            time.day() as u8,
            time.hour() as u8,
            time.minute() as u8,
            time.second() as u8,
        ) {
            options = options.last_modified_time(timestamp);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        options = options.unix_permissions(metadata.permissions().mode());
    }
    Ok(options)
}

fn transient_session_lock(path: &Path, error: &io::Error) -> bool {
    // Minecraft holds this temporary lock exclusively on Windows while a world is open.
    cfg!(windows)
        && matches!(error.raw_os_error(), Some(32 | 33))
        && path.file_name().is_some_and(|name| name == "session.lock")
}

pub(super) fn write_zip(
    root: &Path,
    destination: &mut File,
    mut check: impl FnMut() -> Result<()>,
    mut report: impl FnMut(i32, usize, usize) -> Result<()>,
) -> Result<()> {
    let mut selected = Vec::new();
    let mut total_bytes = 0u64;
    let walker = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            if entry.depth() == 1 && backup_component(&entry.file_name().to_string_lossy()) {
                return false;
            }
            #[cfg(windows)]
            if entry.file_type().is_dir()
                && fs::symlink_metadata(entry.path()).is_ok_and(|metadata| is_link(&metadata))
            {
                return false;
            }
            true
        });
    for entry in walker {
        check()?;
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) if error.depth() == 0 => return Err(error.into()),
            Err(_) => continue,
        };
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if !metadata.is_file() || is_link(&metadata) {
            continue;
        }
        total_bytes += metadata.len();
        selected.push((entry.into_path(), metadata.len()));
    }

    let total_files = selected.len();
    let mut archive = ZipWriter::new(destination);
    let mut processed_bytes = 0u64;
    let mut processed_files = 0;
    let mut last_percent = 5;
    report(last_percent, processed_files, total_files)?;
    let mut buffer = [0u8; 64 * 1024];
    'files: for (path, size) in selected {
        check()?;
        let name = path.strip_prefix(root)?;
        let name = name
            .to_str()
            .context("Backup contains a non-Unicode filename")?;
        let name = if cfg!(windows) {
            std::borrow::Cow::Owned(name.replace('\\', "/"))
        } else {
            std::borrow::Cow::Borrowed(name)
        };
        ensure!(
            cfg!(windows) || !name.contains('\\'),
            "Filename cannot be represented in a backup: {name}"
        );
        let _ = archive_components(&name)?;
        let mut file = match File::open(&path) {
            Ok(file) => file,
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    || transient_session_lock(&path, &error) =>
            {
                continue;
            }
            Err(error) => {
                return Err(error).with_context(|| format!("Could not read {}", path.display()));
            }
        };
        archive.start_file(name.as_ref(), entry_options(&file, size)?)?;
        loop {
            check()?;
            let len = match file.read(&mut buffer) {
                Ok(0) => break,
                Ok(len) => len,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if transient_session_lock(&path, &error) => {
                    archive.abort_file()?;
                    continue 'files;
                }
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("Could not read {}", path.display()));
                }
            };
            archive.write_all(&buffer[..len])?;
            processed_bytes += len as u64;
            if total_bytes != 0 {
                let percent = ((u128::from(processed_bytes) * 95 + u128::from(total_bytes / 2))
                    / u128::from(total_bytes))
                .min(94) as i32;
                if percent >= last_percent + 2 {
                    last_percent = percent;
                    report(percent, processed_files, total_files)?;
                }
            }
        }
        processed_files += 1;
    }
    check()?;
    report(95, processed_files, total_files)?;
    archive.finish()?;
    Ok(())
}

fn archive_components(name: &str) -> Result<impl Iterator<Item = &str>> {
    ensure!(
        !name.starts_with(['/', '\\']),
        "Invalid backup entry: {name}"
    );
    let components = name.trim_end_matches(['/', '\\']).split(['/', '\\']);
    for (index, component) in components.clone().enumerate() {
        ensure!(
            safe_component(component)
                && (index != 0
                    || (!backup_component(component)
                        && component.as_bytes().get(1) != Some(&b':'))),
            "Invalid backup entry: {name}"
        );
    }
    Ok(components)
}

fn restore_relative(name: &str) -> Result<PathBuf> {
    Ok(archive_components(name)?.collect())
}

pub(super) fn stage_restore(root: &Path, path: &Path) -> Result<TempDir> {
    let parent = root.parent().context("Cannot restore a filesystem root")?;
    let staged = TempDir::with_prefix_in(".catalyst-restore-", parent)?;
    let incoming = staged.path().join("incoming");
    fs::create_dir(&incoming)?;
    let mut archive = ZipArchive::new(File::open(path)?)?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry.name().context("Invalid filename in backup")?;
        let output = incoming.join(restore_relative(&name)?);
        ensure!(!entry.is_symlink(), "Symbolic link in backup: {name}");
        if entry.is_dir() {
            fs::create_dir_all(output)?;
        } else {
            fs::create_dir_all(output.parent().unwrap())?;
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&output)?;
            io::copy(&mut entry, &mut file)?;
            if let Some(time) = entry.last_modified().and_then(|time| {
                Local
                    .with_ymd_and_hms(
                        time.year().into(),
                        time.month().into(),
                        time.day().into(),
                        time.hour().into(),
                        time.minute().into(),
                        time.second().into(),
                    )
                    .earliest()
            }) {
                file.set_modified(time.into())?;
            }
            #[cfg(unix)]
            if let Some(mode) = entry.unix_mode() {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(fs::Permissions::from_mode(mode & 0o777))?;
            }
        }
    }
    Ok(staged)
}

pub(super) fn restore(staged: TempDir, root: &Path) -> Result<()> {
    let incoming = staged.path().join("incoming");
    let previous = staged.path().join("previous");
    let before = fs::read_dir(root)?.collect::<io::Result<Vec<_>>>()?;
    let after = fs::read_dir(&incoming)?.collect::<io::Result<Vec<_>>>()?;
    fs::create_dir(&previous)?;
    let mut moved_out = Vec::new();
    let mut moved_in = Vec::new();
    let result = (|| -> Result<()> {
        for entry in before {
            let name = entry.file_name();
            if !backup_component(&name.to_string_lossy()) {
                fs::rename(entry.path(), previous.join(&name))?;
                moved_out.push(name);
            }
        }
        for entry in after {
            let name = entry.file_name();
            fs::rename(entry.path(), root.join(&name))?;
            moved_in.push(name);
        }
        Ok(())
    })();
    if let Err(error) = result {
        let mut rollback_error = None;
        for name in moved_in {
            if let Err(error) = fs::rename(root.join(&name), incoming.join(&name)) {
                rollback_error.get_or_insert(error);
            }
        }
        for name in moved_out {
            let target = root.join(&name);
            if let Err(error) = fs::symlink_metadata(&target) {
                if error.kind() == io::ErrorKind::NotFound {
                    if let Err(error) = fs::rename(previous.join(&name), target) {
                        rollback_error.get_or_insert(error);
                    }
                } else {
                    rollback_error.get_or_insert(error);
                }
            } else {
                rollback_error.get_or_insert_with(|| {
                    io::Error::other(format!("{} already exists", target.display()))
                });
            }
        }
        if let Some(rollback) = rollback_error {
            let recovery = staged.keep();
            bail!(
                "Restore failed: {error:#}. Rollback failed: {rollback}. Recover previous files from {}",
                recovery.join("previous").display()
            );
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_round_trip_replaces_state_but_preserves_backups() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("server");
        fs::create_dir_all(root.join("world/backups"))?;
        fs::create_dir_all(root.join("world/empty"))?;
        fs::create_dir_all(root.join(DIRECTORY))?;
        fs::write(root.join("server.properties"), b"level-name=world")?;
        fs::write(root.join("world/backups/chunk.dat"), [0, 17, 255])?;
        fs::write(root.join("backups/older.zip"), b"previous archive")?;
        let (filename, _) = backup_name(Some("My world"), Kind::Manual, "2026-04-04T10:00:00.001Z");
        let path = root.join(DIRECTORY).join(&filename);
        write_zip(
            &root,
            &mut File::create(&path)?,
            || Ok(()),
            |_, _, _| Ok(()),
        )?;

        assert_eq!(archived_label(&filename).0, "My world");
        assert!(
            list(&root)?
                .iter()
                .any(|entry| entry.filename == filename && entry.name == "My world")
        );
        let staging = stage_restore(&root, &path)?;
        fs::write(root.join("server.properties"), b"level-name=changed")?;
        fs::write(root.join("obsolete.txt"), b"remove on restore")?;
        restore(staging, &root)?;

        assert_eq!(
            fs::read(root.join("server.properties"))?,
            b"level-name=world"
        );
        assert_eq!(
            fs::read(root.join("world/backups/chunk.dat"))?,
            [0, 17, 255]
        );
        assert_eq!(
            fs::read(root.join("backups/older.zip"))?,
            b"previous archive"
        );
        assert!(path.is_file());
        assert!(!root.join("obsolete.txt").exists());
        assert!(!root.join("world/empty").exists());
        Ok(())
    }

    #[test]
    fn empty_archives_can_be_restored() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("server");
        fs::create_dir_all(root.join(DIRECTORY))?;
        let path = root.join("backups/empty.zip");
        write_zip(
            &root,
            &mut File::create(&path)?,
            || Ok(()),
            |_, _, _| Ok(()),
        )?;
        fs::write(root.join("server.properties"), b"later")?;
        restore(stage_restore(&root, &path)?, &root)?;
        assert!(!root.join("server.properties").exists());
        assert_eq!(list(&root)?.len(), 1);
        Ok(())
    }

    #[test]
    fn invalid_paths_cannot_select_or_overwrite_archives() -> Result<()> {
        let temp = tempfile::tempdir()?;
        fs::create_dir(temp.path().join(DIRECTORY))?;
        for invalid in [
            "sub/entry.zip",
            "sub\\entry.zip",
            "../item.zip",
            "C:outside.zip",
            "server.properties",
        ] {
            let error = existing_archive(temp.path(), invalid, "not found").unwrap_err();
            assert_eq!(error.to_string(), "Invalid filename");
        }
        for invalid in [
            "..",
            "/world/level.dat",
            "C:\\world\\level.dat",
            "world/../level.dat",
            "backups/entry.zip",
        ] {
            assert!(restore_relative(invalid).is_err(), "{invalid}");
        }
        assert_eq!(
            restore_relative("world\\level.dat")?,
            Path::new("world").join("level.dat")
        );
        Ok(())
    }

    #[test]
    fn restore_keeps_original_files_if_staged_data_cannot_be_installed() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("server");
        fs::create_dir_all(root.join(DIRECTORY))?;
        fs::write(root.join("level.dat"), b"original")?;
        fs::write(root.join("backups/keep.zip"), b"original archive")?;
        let stage = TempDir::new_in(temp.path())?;
        // A nonempty destination directory forces the install rename to fail after moving live files.
        fs::create_dir_all(stage.path().join("incoming/backups"))?;
        fs::write(
            stage.path().join("incoming/backups/keep.zip"),
            b"replacement",
        )?;
        assert!(restore(stage, &root).is_err());
        assert_eq!(fs::read(root.join("level.dat"))?, b"original");
        assert_eq!(
            fs::read(root.join("backups/keep.zip"))?,
            b"original archive"
        );
        Ok(())
    }

    #[test]
    fn restores_streamed_archives_with_data_descriptors() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("server");
        fs::create_dir_all(root.join(DIRECTORY))?;
        let path = root.join("backups/backup-2026-04-04T10-00-00-000Z-auto.zip");
        let mut archive = ZipWriter::new_stream(File::create(&path)?);
        archive.start_file(
            "world/level.dat",
            SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
        )?;
        archive.write_all(b"old world bytes")?;
        drop(archive.finish()?);

        restore(stage_restore(&root, &path)?, &root)?;
        assert_eq!(fs::read(root.join("world/level.dat"))?, b"old world bytes");
        let entry = list(&root)?.pop().unwrap();
        assert!(matches!(entry.kind, Kind::Auto));
        assert_eq!(entry.name, "Automatic Backup");
        Ok(())
    }

    #[test]
    fn cancellation_interrupts_a_large_file_in_progress() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("server");
        fs::create_dir(&root)?;
        File::create(root.join("region.mca"))?.set_len(512 * 1024)?;
        let cancelled = std::cell::Cell::new(false);
        let result = write_zip(
            &root,
            &mut File::create(temp.path().join("partial"))?,
            || {
                ensure!(!cancelled.get(), "Backup cancelled");
                Ok(())
            },
            |percent, processed, _| {
                if percent > 5 {
                    ensure!(
                        processed == 0,
                        "Cancellation was not observed within the file"
                    );
                    cancelled.set(true);
                }
                Ok(())
            },
        );
        assert_eq!(result.unwrap_err().to_string(), "Backup cancelled");
        Ok(())
    }
}
