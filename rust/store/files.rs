use super::{copy_buffered, is_link, replace_bytes};
use crate::util;
use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    time::Duration,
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

/// Shows the escapes Minecraft writes for non-ASCII text (`\u00A7`) as the characters they mean.
/// Every other escape stays as it is in the file.
fn unescape_unicode(text: &str) -> Cow<'_, str> {
    if !text.contains("\\u") {
        return Cow::Borrowed(text);
    }
    let unit = |text: &str| {
        let digits = text.strip_prefix("\\u")?.get(..4)?;
        digits
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
            .then(|| u16::from_str_radix(digits, 16).ok())?
    };
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('\\') {
        output.push_str(&rest[..start]);
        rest = &rest[start..];
        let decoded = unit(rest).and_then(|first| {
            let pair = [first, unit(&rest[6..]).unwrap_or_default()];
            let ch = char::decode_utf16(pair).next()?.ok()?;
            (!ch.is_ascii()).then_some((ch, ch.len_utf16() * 6))
        });
        let consumed = if let Some((ch, consumed)) = decoded {
            output.push(ch);
            consumed
        } else {
            // Skip an escaped backslash together with its escape, so `\\u` stays text.
            let consumed = 1 + rest[1..].chars().next().map_or(0, char::len_utf8);
            output.push_str(&rest[..consumed]);
            consumed
        };
        rest = &rest[consumed..];
    }
    output.push_str(rest);
    Cow::Owned(output)
}

/// Older Minecraft versions read the file as Latin-1 and newer ones as UTF-8; both understand
/// escapes.
fn push_escaped(contents: &mut String, text: &str) {
    let mut escaping = false;
    for ch in text.chars() {
        if ch.is_ascii() {
            escaping = ch == '\\' && !escaping;
            contents.push(ch);
        } else {
            if std::mem::take(&mut escaping) {
                // The backslash was redundant here and would now cancel the escape after it.
                contents.pop();
            }
            for unit in ch.encode_utf16(&mut [0; 2]) {
                contents.push_str(&format!("\\u{unit:04X}"));
            }
        }
    }
}

pub(super) fn properties(root: &Path) -> Result<Vec<Value>> {
    let contents = read_existing(root, "server.properties")?.unwrap_or_default();
    // Minecraft falls back to Latin-1 too; a lossy decode would destroy those characters on save.
    let contents = String::from_utf8(contents)
        .unwrap_or_else(|error| error.as_bytes().iter().copied().map(char::from).collect());
    Ok(contents
        .lines()
        .map(|line| line.trim_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}'))
        .filter(|line| !line.is_empty())
        .map(|line| match line.split_once('=') {
            Some((key, value)) if !line.starts_with('#') => {
                json!({"key": unescape_unicode(key), "value": unescape_unicode(value)})
            }
            // Lines in another notation are passed through like comments, so a save keeps them.
            _ => json!({"key": "", "value": "", "comment": line}),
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
            ensure!(
                !comment.contains(['\r', '\n']),
                "A property comment must be a single line"
            );
            contents.push_str(comment);
        } else {
            let key = property["key"].as_str().context("Invalid property name")?;
            let value = property["value"]
                .as_str()
                .context("Invalid property value")?;
            // A line break would add further properties behind the user's back.
            ensure!(
                !key.contains(['\r', '\n']) && !value.contains(['\r', '\n']),
                "A property must be a single line"
            );
            push_escaped(&mut contents, key);
            contents.push('=');
            push_escaped(&mut contents, value);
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

/// The UUIDs for players that have none in the file yet. Minecraft drops entries without one.
/// Call this without holding a lock: `lookup` asks Mojang.
pub(super) fn player_uuids(
    root: &Path,
    players: &Value,
    banned: bool,
    lookup: impl Fn(&str) -> Result<String>,
) -> Result<HashMap<String, String>> {
    let existing = player_records(root, player_file(banned))?
        .into_iter()
        .filter_map(|record| {
            let has_uuid = record["uuid"].as_str().is_some_and(|uuid| !uuid.is_empty());
            Some((record["name"].as_str()?.to_ascii_lowercase(), has_uuid))
        })
        .collect::<HashMap<_, _>>();
    let offline = properties(root)?.iter().any(|property| {
        property["key"] == "online-mode"
            && property["value"]
                .as_str()
                .is_some_and(|value| value.trim().eq_ignore_ascii_case("false"))
    });
    let cache = player_records(root, "usercache.json")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|record| {
            let uuid = uuid::Uuid::parse_str(record["uuid"].as_str()?).ok()?;
            // Version 3 belongs to offline mode, so it is a leftover on an online server.
            (offline || uuid.get_version_num() != 3).then_some(())?;
            Some((
                record["name"].as_str()?.to_ascii_lowercase(),
                uuid.to_string(),
            ))
        })
        .collect::<HashMap<_, _>>();
    let mut uuids = HashMap::new();
    let mut reachable = true;
    for name in players.as_array().context("Invalid player list")? {
        let name = name.as_str().context("Invalid player name")?;
        let key = name.to_ascii_lowercase();
        if existing.get(&key) == Some(&true) || uuids.contains_key(&key) {
            continue;
        }
        let uuid = if let Some(uuid) = cache.get(&key) {
            Ok(uuid.clone())
        } else if offline {
            offline_uuid(name)
        } else if existing.contains_key(&key) && !reachable {
            continue;
        } else {
            lookup(name)
        };
        match uuid {
            Ok(uuid) => {
                uuids.insert(key, uuid);
            }
            // An old entry without a UUID must not block changes to the other players.
            Err(_) if existing.contains_key(&key) => reachable = false,
            Err(error) => return Err(error),
        }
    }
    Ok(uuids)
}

/// Java's `UUID.nameUUIDFromBytes("OfflinePlayer:<name>")`. It hashes no namespace, so the first
/// 16 bytes of the text take that place.
fn offline_uuid(name: &str) -> Result<String> {
    let text = format!("OfflinePlayer:{name}");
    let (start, rest) = text
        .as_bytes()
        .split_first_chunk::<16>()
        .with_context(|| format!("\"{name}\" is not a valid player name"))?;
    Ok(uuid::Uuid::new_v3(&uuid::Uuid::from_bytes(*start), rest).to_string())
}

pub(super) fn mojang_uuid(http: &reqwest::blocking::Client, name: &str) -> Result<String> {
    ensure!(
        (1..=16).contains(&name.len())
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'),
        "\"{name}\" is not a valid Minecraft player name"
    );
    let response = http
        .get(format!(
            "https://api.mojang.com/users/profiles/minecraft/{name}"
        ))
        .timeout(Duration::from_secs(10))
        .send()
        .context("Could not reach Mojang to look up the player. Check your internet connection")?;
    ensure!(
        !matches!(response.status().as_u16(), 204 | 404),
        "There is no Minecraft account named \"{name}\""
    );
    let profile: Value = response
        .error_for_status()
        .and_then(|response| response.json())
        .context("Mojang could not look up the player. Try again later")?;
    profile["id"]
        .as_str()
        .and_then(|id| uuid::Uuid::parse_str(id).ok())
        .map(|uuid| uuid.to_string())
        .with_context(|| format!("Mojang returned no UUID for \"{name}\""))
}

pub(super) fn save_players(
    root: &Path,
    players: &Value,
    banned: bool,
    uuids: &HashMap<String, String>,
) -> Result<()> {
    let path = target(root, player_file(banned), false)?;
    let mut existing = player_records(root, player_file(banned))?
        .into_iter()
        .map(|record| {
            let key = record["name"].as_str().map(str::to_ascii_lowercase);
            (key, record)
        })
        .collect::<Vec<_>>();
    let timestamp = banned.then(util::now);
    let mut seen = HashSet::new();
    let mut entries = players.as_array().context("Invalid player list")?.iter().filter_map(|name| (|| {
        let name = name.as_str().context("Invalid player name")?;
        let key = name.to_ascii_lowercase();
        let uuid = uuids.get(&key);
        let known = existing.iter().position(|(existing, _)| existing.as_ref() == Some(&key));
        let new = seen.insert(key);
        if let Some(index) = known {
            let (_, mut record) = existing.remove(index);
            record["name"] = json!(name);
            if let Some(uuid) = uuid
                && record["uuid"].as_str().is_none_or(str::is_empty)
            {
                record["uuid"] = json!(uuid);
            }
            return Ok(Some(record));
        }
        if !new {
            return Ok(None);
        }
        let uuid = uuid.with_context(|| format!("The list changed on disk. Add {name} again"))?;
        Ok(Some(if let Some(timestamp) = &timestamp {
            json!({"uuid": uuid, "name": name, "created": timestamp, "source": "Catalyst", "expires": "forever", "reason": "Banned by operator"})
        } else {
            json!({"uuid": uuid, "name": name})
        }))
    })().transpose()).collect::<Result<Vec<_>>>()?;
    // The list can't show entries without a name, so nobody chose to remove them.
    entries.extend(
        existing
            .into_iter()
            .filter(|(key, _)| key.is_none())
            .map(|(_, record)| record),
    );
    util::write_json(&path, &Value::Array(entries))
}

pub(super) fn list(root: &Path, relative: &str) -> Result<Vec<Value>> {
    let path = target(root, relative, true)?;
    let entries = fs::read_dir(path)
        .and_then(Iterator::collect::<io::Result<Vec<_>>>)
        .context("The folder could not be read")?;
    let mut rows = entries
        .into_iter()
        .filter_map(|entry| {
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
    Ok(rows.into_iter().map(|(_, row)| row).collect())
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
    let source = File::open(source)?;
    let metadata = source.metadata()?;
    let parent = destination.parent().context("No destination folder")?;
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    copy_buffered(source, &mut staged)?;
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
            let content = String::from_utf8_lossy(&contents);
            // A text file may contain U+FFFD itself, so only the bytes tell whether any were lost.
            let lossy = matches!(content, Cow::Owned(_));
            return Ok(json!({"success": true, "content": content, "lossy": lossy}));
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
            ensure!(
                !contents.contains('\u{fffd}')
                    || !fs::read(&path).is_ok_and(|disk| std::str::from_utf8(&disk).is_err()),
                "This file isn't UTF-8 text, so saving it here would damage it."
            );
            replace_bytes(&path, contents.as_bytes())?;
        }
        "deleteServerFile" => match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() && !is_link(&metadata) => {
                // Windows refuses to move a folder with open files, so a world in use stays whole
                // instead of losing the files that happen to be deleted first.
                let trash = tempfile::tempdir_in(path.parent().context("Invalid server path")?)?;
                fs::rename(&path, trash.path().join("data"))
                    .context("The folder could not be deleted. A program may be using it")?;
                trash
                    .close()
                    .context("The folder was removed, but some of its files are left")?;
            }
            Ok(_) => fs::remove_file(path)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        },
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
        let save = |names: Value, banned| {
            let uuids = player_uuids(dir.path(), &names, banned, |_| bail!("not cached"))?;
            save_players(dir.path(), &names, banned, &uuids)
        };
        save(json!(["Alice"]), false)?;
        save(json!(["Bob"]), true)?;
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
        assert!(save_players(root, &json!(["Alex"]), true, &HashMap::new()).is_err());
        assert!(list(root, "server.properties/missing").is_err());
        assert!(list(root, "banned-players.json").is_err());
        assert_eq!(list(root, "")?.len(), 2);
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
        assert_eq!(read["lossy"], true);
        fs::write(&path, "a\u{fffd}")?;
        let text = app.call("readServerFile", &json!(["test", "config.txt"]))?;
        assert_eq!(text["content"], read["content"]);
        assert_eq!(text["lossy"], false);
        fs::write(&path, [b'a', 0xff])?;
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

    #[test]
    fn property_text_survives_every_encoding_minecraft_uses() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("server.properties");
        // Latin-1, as saved by an older Minecraft version or a text editor.
        fs::write(&path, b"motd=\xa7aHello\nold notation\nurl=https\\://x\n")?;
        let lines = properties(dir.path())?;
        assert_eq!(lines[0]["value"], "§aHello");
        assert_eq!(lines[1]["comment"], "old notation");
        save_properties(dir.path(), &Value::Array(lines))?;
        assert_eq!(
            fs::read_to_string(&path)?,
            "motd=\\u00A7aHello\nold notation\nurl=https\\://x\n"
        );
        for text in [
            "§a 🎮 ü",
            r"C\:\\u00e4",
            r"\u0041 \n \",
            r"\uD83D",
            "\\u12é4",
        ] {
            save_properties(dir.path(), &json!([{"key": "motd", "value": text}]))?;
            assert!(fs::read(&path)?.is_ascii());
            assert_eq!(properties(dir.path())?[0]["value"], text);
        }
        save_properties(dir.path(), &json!([{"key": "motd", "value": r"\§"}]))?;
        assert_eq!(fs::read_to_string(&path)?, "motd=\\u00A7\n");
        let injected = json!([{"key": "motd", "value": "hi\nenable-rcon=true"}]);
        assert!(save_properties(dir.path(), &injected).is_err());
        assert_eq!(fs::read_to_string(&path)?, "motd=\\u00A7\n");
        Ok(())
    }

    #[test]
    fn saving_players_keeps_bans_without_a_name() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("banned-players.json");
        fs::write(
            &path,
            br#"[{"uuid":"3dc7d837-dd25-4edf-a9a8-a694aad924df","reason":"No name"},{"name":"Bob","reason":"Old"},{"name":"Eve"}]"#,
        )?;
        let names = json!(["Bob", "bob", "Zoe"]);
        let uuids = HashMap::from([("zoe".to_owned(), "zoe-uuid".to_owned())]);
        save_players(dir.path(), &names, true, &uuids)?;
        assert!(save_players(dir.path(), &json!(["Bob", "New"]), true, &uuids).is_err());
        let saved = util::read_json(&path)?;
        assert_eq!(saved.as_array().unwrap().len(), 3);
        assert_eq!(saved[0]["reason"], "Old");
        assert_eq!(saved[1]["name"], "Zoe");
        assert_eq!(saved[1]["uuid"], "zoe-uuid");
        assert_eq!(saved[2]["reason"], "No name");
        Ok(())
    }

    #[test]
    fn the_editor_does_not_damage_text_in_another_encoding() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config.yml");
        fs::write(&path, b"name: \xe4\nlimit: 1\n")?;
        let read = edit(
            dir.path(),
            "readServerFile",
            "config.yml",
            &Value::Null,
            &Value::Null,
        )?;
        let changed = read["content"].as_str().unwrap().replace('1', "2");
        let saved = edit(
            dir.path(),
            "writeServerFile",
            "config.yml",
            &json!(changed),
            &read["content"],
        );
        assert!(saved.is_err());
        assert_eq!(fs::read(path)?, b"name: \xe4\nlimit: 1\n");
        Ok(())
    }

    #[test]
    fn a_folder_in_use_is_deleted_completely_or_not_at_all() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let world = dir.path().join("world");
        fs::create_dir(&world)?;
        for name in ["a.dat", "b.dat", "c.dat"] {
            fs::write(world.join(name), b"chunk")?;
        }
        let delete = || {
            edit(
                dir.path(),
                "deleteServerFile",
                "world",
                &Value::Null,
                &Value::Null,
            )
        };
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // Java opens files without delete sharing.
            let open = fs::OpenOptions::new()
                .read(true)
                .share_mode(0x3)
                .open(world.join("b.dat"))?;
            assert!(delete().is_err());
            assert_eq!(fs::read_dir(&world)?.count(), 3);
            drop(open);
        }
        delete()?;
        assert_eq!(fs::read_dir(dir.path())?.count(), 0);
        delete()?;
        Ok(())
    }

    #[test]
    fn new_players_never_get_an_empty_uuid() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        // Values from Java's UUID.nameUUIDFromBytes, which offline servers use.
        assert_eq!(
            offline_uuid("Notch")?,
            "b50ad385-829d-3141-a216-7e7d7539ba7f"
        );
        fs::write(
            root.join("whitelist.json"),
            br#"[{"name":"Known","uuid":"custom"},{"name":"Old","uuid":""}]"#,
        )?;
        fs::write(
            root.join("usercache.json"),
            br#"[{"name":"Stale","uuid":"b50ad385-829d-3141-a216-7e7d7539ba7f"}]"#,
        )?;
        let names = json!(["Known", "Old", "Stale"]);
        let found = player_uuids(root, &names, false, |name| Ok(format!("mojang-{name}")))?;
        assert_eq!(
            found,
            HashMap::from([
                ("old".to_owned(), "mojang-Old".to_owned()),
                ("stale".to_owned(), "mojang-Stale".to_owned()),
            ])
        );
        let offline = |_: &str| bail!("no connection");
        assert!(player_uuids(root, &names, false, offline).is_err());
        assert!(player_uuids(root, &json!(["Known", "Old"]), false, offline)?.is_empty());

        fs::write(root.join("server.properties"), b"online-mode=false\n")?;
        let found = player_uuids(root, &json!(["Notch"]), false, offline)?;
        assert_eq!(found["notch"], "b50ad385-829d-3141-a216-7e7d7539ba7f");
        Ok(())
    }
}
