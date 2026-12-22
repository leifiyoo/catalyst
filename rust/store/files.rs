use super::{is_link, replace_bytes};
use crate::util;
use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};
use walkdir::{DirEntry, WalkDir};

const MAX_EDITOR_BYTES: usize = 2 * 1024 * 1024;

pub(super) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.encode_utf16().count() <= 255
        && !name.contains(['/', '\\'])
        && util::file_name_is_safe(name)
}

pub(super) fn target(root: &Path, relative: &str, allow_root: bool) -> Result<PathBuf> {
    ensure!(root.is_absolute(), "Invalid server folder");
    let metadata = fs::symlink_metadata(root).context("Server folder not found")?;
    ensure!(
        metadata.is_dir() && !is_link(&metadata),
        "Invalid server folder"
    );
    let path = util::safe_path(root, relative).context("Access denied")?;
    ensure!(allow_root || path != root, "Access denied");
    Ok(path)
}

pub(super) fn walk(root: &Path) -> walkdir::IntoIter {
    WalkDir::new(root)
        .min_depth(1)
        .follow_links(false)
        .into_iter()
}

pub(super) fn traversable(entry: &DirEntry) -> bool {
    #[cfg(windows)]
    let reparse_point = fs::symlink_metadata(entry.path()).is_ok_and(|metadata| is_link(&metadata));
    #[cfg(not(windows))]
    let reparse_point = false;
    !entry.file_type().is_symlink() && !reparse_point
}

pub(super) fn disk_usage(root: &Path) -> u64 {
    if target(root, "", true).is_err() {
        return 0;
    }
    walk(root)
        .filter_entry(traversable)
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().is_file())
        .filter_map(|entry| entry.metadata().ok().map(|metadata| metadata.len()))
        .sum()
}

pub(super) fn eula_accepted(root: &Path) -> bool {
    let Ok(path) = target(root, "eula.txt", false) else {
        return false;
    };
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut text = String::new();
    file.take(4096).read_to_string(&mut text).is_ok()
        && text
            .lines()
            .rev()
            .filter_map(|line| line.split_once('='))
            .find(|(key, _)| key.trim() == "eula")
            .is_some_and(|(_, value)| value.trim().eq_ignore_ascii_case("true"))
}

/// Missing files are empty; unreadable ones are errors, so a later save can't replace them.
fn read_existing(root: &Path, name: &str) -> Result<Option<Vec<u8>>> {
    match fs::read(target(root, name, false)?) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("Could not read {name}")),
    }
}

pub(super) fn properties(root: &Path) -> Result<Vec<Value>> {
    let contents = read_existing(root, "server.properties")?.unwrap_or_default();
    Ok(String::from_utf8_lossy(&contents)
        .lines()
        .filter_map(|line| {
            let line = line.trim_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}');
            if line.starts_with('#') {
                return Some(json!({"key": "", "value": "", "comment": line}));
            }
            line.split_once('=')
                .map(|(key, value)| json!({"key": key, "value": value}))
        })
        .collect())
}

pub(super) fn save_properties<'a>(root: &Path, properties: &'a Value) -> Result<Option<&'a str>> {
    let mut contents = String::new();
    let mut max = None;
    for property in properties.as_array().context("Invalid server properties")? {
        if let Some(comment) = property["comment"]
            .as_str()
            .filter(|comment| !comment.is_empty())
        {
            contents.push_str(comment);
        } else {
            let key = property["key"].as_str().context("Invalid property name")?;
            let value = property["value"]
                .as_str()
                .context("Invalid property value")?;
            contents.push_str(key);
            contents.push('=');
            contents.push_str(value);
            if key == "max-players" && max.is_none() {
                max = Some(value);
            }
        }
        contents.push('\n');
    }
    if contents.is_empty() {
        contents.push('\n');
    }
    replace_bytes(
        &target(root, "server.properties", false)?,
        contents.as_bytes(),
    )?;
    Ok(max)
}

fn player_file(banned: bool) -> &'static str {
    if banned {
        "banned-players.json"
    } else {
        "whitelist.json"
    }
}

fn player_records(root: &Path, name: &str) -> Result<Vec<Value>> {
    let Some(contents) = read_existing(root, name)? else {
        return Ok(Vec::new());
    };
    let contents = contents.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&contents);
    if contents.trim_ascii().is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_slice(contents).with_context(|| format!("{name} is not a valid player list"))
}

pub(super) fn players(root: &Path, banned: bool) -> Result<Vec<Value>> {
    Ok(player_records(root, player_file(banned))?
        .into_iter()
        .filter_map(|mut entry| {
            entry
                .get_mut("name")
                .filter(|name| name.is_string())
                .map(Value::take)
        })
        .collect())
}

pub(super) fn save_players(root: &Path, players: &Value, banned: bool) -> Result<()> {
    let path = target(root, player_file(banned), false)?;
    let mut existing = player_records(root, player_file(banned))?
        .into_iter()
        .filter_map(|record| {
            let key = record["name"].as_str()?.to_ascii_lowercase();
            Some((key, record))
        })
        .collect::<HashMap<_, _>>();
    let cache = player_records(root, "usercache.json")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|record| {
            let name = record["name"].as_str()?.to_ascii_lowercase();
            let uuid = record["uuid"].as_str()?;
            uuid::Uuid::parse_str(uuid)
                .ok()
                .map(|valid| (name, valid.to_string()))
        })
        .collect::<HashMap<_, _>>();
    let timestamp = banned.then(util::now);
    let entries = players.as_array().context("Invalid player list")?.iter().map(|name| {
        let name = name.as_str().context("Invalid player name")?;
        let key = name.to_ascii_lowercase();
        let uuid = cache.get(&key).map(String::as_str).unwrap_or("");
        if let Some(mut record) = existing.remove(&key) {
            record["name"] = json!(name);
            if !uuid.is_empty() && record["uuid"].as_str().is_none_or(str::is_empty) {
                record["uuid"] = json!(uuid);
            }
            return Ok(record);
        }
        Ok(if let Some(timestamp) = &timestamp {
            json!({"uuid": uuid, "name": name, "created": timestamp, "source": "Catalyst", "expires": "forever", "reason": "Banned by operator"})
        } else {
            json!({"uuid": uuid, "name": name})
        })
    }).collect::<Result<Vec<_>>>()?;
    util::write_json(&path, &Value::Array(entries))
}

pub(super) fn list(root: &Path, relative: &str) -> Vec<Value> {
    let Ok(path) = target(root, relative, true) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(path) else {
        return Vec::new();
    };
    let mut rows = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().into_string().ok()?;
            let metadata = fs::symlink_metadata(entry.path()).ok()?;
            if is_link(&metadata) || !valid_name(&name) {
                return None;
            }
            let directory = metadata.is_dir();
            if !directory && !metadata.is_file() {
                return None;
            }
            let modified = DateTime::<Utc>::from(metadata.modified().ok()?)
                .to_rfc3339_opts(SecondsFormat::Millis, true);
            let key = (!directory, name.to_lowercase());
            Some((
                key,
                json!({
                    "name": name, "isDirectory": directory,
                    "size": if directory { 0 } else { metadata.len() }, "modifiedAt": modified,
                }),
            ))
        })
        .collect::<Vec<_>>();
    rows.sort_unstable_by(|(left_key, left), (right_key, right)| {
        left_key
            .cmp(right_key)
            .then_with(|| left["name"].as_str().cmp(&right["name"].as_str()))
    });
    rows.into_iter().map(|(_, row)| row).collect()
}

fn copy_tree(source: &Path, root: &Path, destination: &Path) -> Result<()> {
    for entry in walk(source).filter_entry(traversable) {
        let entry = entry?;
        let path = destination.join(entry.path().strip_prefix(source)?);
        let relative = path
            .strip_prefix(root)?
            .to_str()
            .context("Invalid filename")?;
        let path = target(root, relative, false)?;
        if entry.file_type().is_dir() {
            fs::create_dir(path)?;
        } else if entry.file_type().is_file() {
            copy_new_file(entry.path(), &path)?;
        }
    }
    Ok(())
}

fn copy_new_file(source: &Path, destination: &Path) -> Result<()> {
    let mut source = File::open(source)?;
    let metadata = source.metadata()?;
    let parent = destination.parent().context("No destination folder")?;
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    io::copy(&mut source, &mut staged)?;
    staged
        .persist_noclobber(destination)
        .map_err(|error| error.error)?
        .set_permissions(metadata.permissions())?;
    Ok(())
}

#[cfg(windows)]
fn rename_new(source: &Path, destination: &Path, _directory: bool) -> io::Result<()> {
    use std::{iter::once, os::windows::ffi::OsStrExt};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileW(source: *const u16, destination: *const u16) -> i32;
    }

    let from: Vec<_> = source
        .parent()
        .unwrap()
        .canonicalize()?
        .join(source.file_name().unwrap())
        .as_os_str()
        .encode_wide()
        .chain(once(0))
        .collect();
    let to: Vec<_> = destination
        .parent()
        .unwrap()
        .canonicalize()?
        .join(destination.file_name().unwrap())
        .as_os_str()
        .encode_wide()
        .chain(once(0))
        .collect();
    // Both paths are null-terminated and remain allocated throughout the call.
    if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn rename_new(source: &Path, destination: &Path, directory: bool) -> io::Result<()> {
    // Reserve the name exclusively before replacing the empty reservation.
    if directory {
        fs::create_dir(destination)?;
    } else {
        File::create_new(destination)?;
    }
    let renamed = fs::rename(source, destination);
    if renamed.is_err() {
        let _ = if directory {
            fs::remove_dir(destination)
        } else {
            fs::remove_file(destination)
        };
    }
    renamed
}

fn destination_error(error: io::Error) -> anyhow::Error {
    if error.kind() == io::ErrorKind::AlreadyExists {
        anyhow::anyhow!("A file or folder already exists at the destination.")
    } else {
        error.into()
    }
}

fn require_new_destination(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => bail!("A file or folder already exists at the destination."),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn read_contents(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(!metadata.is_dir(), "Cannot read a directory");
    ensure!(
        metadata.is_file() && !is_link(&metadata),
        "Cannot read this file"
    );
    ensure!(
        metadata.len() <= limit as u64,
        "The file exceeds the read limit."
    );
    let mut contents = Vec::with_capacity(metadata.len() as usize);
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut contents)?;
    ensure!(contents.len() <= limit, "The file exceeds the read limit.");
    Ok(contents)
}

pub(super) fn edit(
    root: &Path,
    action: &str,
    relative: &str,
    argument: &Value,
    expected: &Value,
) -> Result<Value> {
    let path = target(root, relative, false)?;
    match action {
        "readServerFile" => {
            let contents = read_contents(&path, MAX_EDITOR_BYTES)?;
            return Ok(json!({"success": true, "content": String::from_utf8_lossy(&contents)}));
        }
        "createServerFile" => {
            require_new_destination(&path)?;
            File::create_new(&path).map_err(destination_error)?;
        }
        "writeServerFile" => {
            let contents = argument.as_str().context("Invalid file content")?;
            ensure!(
                contents.len() <= MAX_EDITOR_BYTES,
                "File too large to edit (> 2 MB)"
            );
            if !expected.is_null() {
                let expected = expected.as_str().context("Invalid expected file content")?;
                let disk = read_contents(&path, expected.len())
                    .context("The file changed on disk or could not be read.")?;
                ensure!(
                    String::from_utf8_lossy(&disk) == expected,
                    "The file changed on disk."
                );
            }
            replace_bytes(&path, contents.as_bytes())?;
        }
        "deleteServerFile" => {
            let result = match fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.is_dir() && !is_link(&metadata) => {
                    fs::remove_dir_all(path)
                }
                Ok(_) => fs::remove_file(path),
                Err(error) => Err(error),
            };
            match result {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        "renameServerFile" | "copyServerFile" => {
            let name = argument.as_str().context("Invalid file name")?.trim();
            ensure!(valid_name(name), "Invalid file name");
            let relative = path
                .parent()
                .context("Invalid server path")?
                .strip_prefix(root)?
                .join(name);
            let destination = target(root, relative.to_str().context("Invalid filename")?, false)?;
            // Changing only the case finds the source itself on Windows and macOS.
            let recased = path != destination
                && name.to_lowercase()
                    == path
                        .file_name()
                        .context("Invalid file name")?
                        .to_string_lossy()
                        .to_lowercase()
                && destination.canonicalize().is_ok_and(|destination| {
                    path.canonicalize().is_ok_and(|path| path == destination)
                });
            if action == "renameServerFile" && recased {
                fs::rename(&path, &destination)?;
                return Ok(json!({"success": true}));
            }
            require_new_destination(&destination)?;
            let metadata = fs::symlink_metadata(&path)?;
            if action == "renameServerFile" {
                rename_new(&path, &destination, metadata.is_dir()).map_err(destination_error)?;
            } else {
                ensure!(!is_link(&metadata), "Access denied");
                if metadata.is_dir() {
                    let parent = destination.parent().context("No destination folder")?;
                    let staged = tempfile::tempdir_in(parent)?;
                    let copied = staged.path().join("data");
                    fs::create_dir(&copied)?;
                    copy_tree(&path, root, &copied)?;
                    rename_new(&copied, &destination, true).map_err(destination_error)?;
                } else {
                    ensure!(metadata.is_file(), "Cannot copy this file");
                    copy_new_file(&path, &destination)?;
                }
            }
        }
        _ => bail!("Unknown server file action: {action}"),
    }
    Ok(json!({"success": true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_preserve_property_comments_and_minecraft_lists() -> Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(
            dir.path().join("server.properties"),
            "\u{feff}# Server settings\r\n\r\nmax-players=40\r\nmotd=One=Two\r\n",
        )?;
        let mut contents = properties(dir.path())?;
        assert_eq!(
            contents[0],
            json!({"key": "", "value": "", "comment": "# Server settings"})
        );
        assert_eq!(contents[2], json!({"key": "motd", "value": "One=Two"}));
        contents[1]["value"] = json!("80");
        assert_eq!(
            save_properties(dir.path(), &Value::Array(contents))?,
            Some("80")
        );
        fs::write(
            dir.path().join("usercache.json"),
            br#"[{"name":"Alice","uuid":"f84c6a79-0a4e-45e0-bd5a-8d43ad6b9911"}]"#,
        )?;
        fs::write(dir.path().join("banned-players.json"), br#"[{"name":"Bob","uuid":"3dc7d837-dd25-4edf-a9a8-a694aad924df","expires":"forever","reason":"Existing reason"}]"#)?;
        assert_eq!(
            fs::read_to_string(dir.path().join("server.properties"))?,
            "# Server settings\nmax-players=80\nmotd=One=Two\n"
        );
        save_players(dir.path(), &json!(["Alice"]), false)?;
        save_players(dir.path(), &json!(["Bob"]), true)?;
        assert_eq!(players(dir.path(), false)?, [json!("Alice")]);
        assert_eq!(players(dir.path(), true)?, [json!("Bob")]);
        assert_eq!(
            util::read_json(&dir.path().join("banned-players.json"))?[0]["expires"],
            "forever"
        );
        assert_eq!(
            util::read_json(&dir.path().join("banned-players.json"))?[0]["reason"],
            "Existing reason"
        );
        assert_eq!(
            util::read_json(&dir.path().join("whitelist.json"))?[0]["uuid"],
            "f84c6a79-0a4e-45e0-bd5a-8d43ad6b9911"
        );
        Ok(())
    }

    #[test]
    fn file_editor_limits_bytes_and_refuses_the_server_root() -> Result<()> {
        let dir = tempfile::tempdir()?;
        assert!(
            edit(
                dir.path(),
                "deleteServerFile",
                "",
                &Value::Null,
                &Value::Null
            )
            .is_err()
        );
        assert!(
            edit(
                dir.path(),
                "writeServerFile",
                "config.txt",
                &json!("é".repeat(MAX_EDITOR_BYTES / 2 + 1)),
                &Value::Null
            )
            .is_err()
        );
        assert!(!dir.path().join("config.txt").exists());
        fs::write(dir.path().join("config.txt"), b"initial")?;
        assert!(
            edit(
                dir.path(),
                "copyServerFile",
                "config.txt",
                &json!("config.txt"),
                &Value::Null
            )
            .is_err()
        );
        assert_eq!(
            fs::read(dir.path().join("config.txt"))?.as_slice(),
            b"initial"
        );
        Ok(())
    }

    #[test]
    fn edits_do_not_write_through_hard_links() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("server");
        let outside = dir.path().join("outside.txt");
        fs::create_dir(&root)?;
        fs::write(&outside, b"original")?;
        fs::hard_link(&outside, root.join("config.txt"))?;
        edit(
            &root,
            "writeServerFile",
            "config.txt",
            &json!("edited"),
            &Value::Null,
        )?;
        assert_eq!(fs::read(&outside)?.as_slice(), b"original");
        assert_eq!(fs::read(root.join("config.txt"))?.as_slice(), b"edited");
        Ok(())
    }

    #[test]
    fn create_copy_and_rename_never_replace_an_existing_destination() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let app = crate::App::new(root)?;
        app.insert_server(json!({"id": "test", "name": "Test", "serverPath": root, "framework": "Vanilla", "version": "1.21"}))?;
        app.call("createServerFile", &json!(["test", "new.txt"]))?;
        assert_eq!(fs::read(root.join("new.txt"))?, b"");
        fs::write(root.join("source.txt"), b"source")?;
        fs::write(root.join("destination.txt"), b"destination")?;
        assert!(
            app.call("createServerFile", &json!(["test", "destination.txt"]))
                .is_err()
        );
        fs::create_dir(root.join("source"))?;
        fs::create_dir(root.join("destination"))?;
        fs::write(root.join("source/world.dat"), b"source")?;
        fs::write(root.join("destination/world.dat"), b"destination")?;
        for action in ["copyServerFile", "renameServerFile"] {
            assert!(
                app.call(action, &json!(["test", "source.txt", "destination.txt"]))
                    .is_err()
            );
            assert!(
                app.call(action, &json!(["test", "source", "destination"]))
                    .is_err()
            );
        }
        assert_eq!(fs::read(root.join("source.txt"))?, b"source");
        assert_eq!(fs::read(root.join("destination.txt"))?, b"destination");
        assert_eq!(fs::read(root.join("source/world.dat"))?, b"source");
        assert_eq!(
            fs::read(root.join("destination/world.dat"))?,
            b"destination"
        );
        app.call("copyServerFile", &json!(["test", "source", "copy"]))?;
        app.call("renameServerFile", &json!(["test", "copy", "renamed"]))?;
        assert_eq!(fs::read(root.join("renamed/world.dat"))?, b"source");
        assert!(!root.join("copy").exists());
        Ok(())
    }

    #[test]
    fn a_rename_may_change_only_the_case() -> Result<()> {
        let temp = tempfile::tempdir()?;
        for (from, to) in [("config.txt", "Config.txt"), ("world", "World")] {
            if from == "world" {
                fs::create_dir(temp.path().join(from))?;
            } else {
                fs::write(temp.path().join(from), b"kept")?;
            }
            edit(
                temp.path(),
                "renameServerFile",
                from,
                &json!(to),
                &Value::Null,
            )?;
            let names = fs::read_dir(temp.path())?
                .map(|entry| Ok(entry?.file_name()))
                .collect::<io::Result<Vec<_>>>()?;
            assert!(names.iter().any(|name| name == to), "{names:?}");
            assert!(!names.iter().any(|name| name == from), "{names:?}");
        }
        assert_eq!(fs::read(temp.path().join("Config.txt"))?, b"kept");
        Ok(())
    }

    #[test]
    fn unreadable_settings_are_errors_and_never_look_empty() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        assert!(properties(root)?.is_empty());
        assert!(players(root, true)?.is_empty());
        fs::create_dir(root.join("server.properties"))?;
        assert!(properties(root).is_err());
        let bans = root.join("banned-players.json");
        fs::write(&bans, b"")?;
        assert!(players(root, true)?.is_empty());
        fs::write(&bans, b"[{\"name\": \"Steve\"")?;
        assert!(players(root, true).is_err());
        assert!(save_players(root, &json!(["Alex"]), true).is_err());
        assert_eq!(fs::read(bans)?, b"[{\"name\": \"Steve\"");
        Ok(())
    }

    #[test]
    fn guarded_editor_write_uses_the_same_lossy_text_as_the_reader() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let app = crate::App::new(temp.path())?;
        app.insert_server(json!({"id": "test", "name": "Test", "serverPath": temp.path(), "framework": "Vanilla", "version": "1.21"}))?;
        let path = temp.path().join("config.txt");
        fs::write(&path, [b'a', 0xff])?;
        let read = app.call("readServerFile", &json!(["test", "config.txt"]))?;
        assert_eq!(read["content"], "a\u{fffd}");
        let error = app
            .call(
                "writeServerFile",
                &json!(["test", "config.txt", "edited", "stale"]),
            )
            .unwrap_err();
        assert!(error.to_string().contains("changed on disk"));
        assert_eq!(fs::read(&path)?, [b'a', 0xff]);
        app.call(
            "writeServerFile",
            &json!(["test", "config.txt", "edited", read["content"]]),
        )?;
        assert_eq!(fs::read(&path)?, b"edited");
        fs::remove_file(&path)?;
        let error = app
            .call(
                "writeServerFile",
                &json!(["test", "config.txt", "new", "edited"]),
            )
            .unwrap_err();
        assert!(error.to_string().contains("changed on disk"));
        assert!(!path.exists());
        app.call("writeServerFile", &json!(["test", "config.txt", "new"]))?;
        assert_eq!(fs::read(&path)?, b"new");
        Ok(())
    }
}
