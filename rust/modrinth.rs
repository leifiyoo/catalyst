use crate::{App, util};
use anyhow::{Context, Result, bail};
use reqwest::{StatusCode, Url};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use sha2::Sha512;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, MutexGuard},
    time::{Duration, Instant},
};

const API: &str = "https://api.modrinth.com/v2/";
const UA: &str = "Catalyst/1.0 (Modrinth API)";
/// No plugin or mod comes close to this. A longer file is cut off and fails its digest check.
const MAX_FILE_BYTES: u64 = 1024 * 1024 * 1024;
const TTL: Duration = Duration::from_secs(300);
/// One install, update or removal per server at a time, downloads included.
static INSTALL_LOCKS: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> =
    LazyLock::new(Mutex::default);
/// Held only while files are swapped, so listing never waits for a download.
static COMMIT_LOCK: Mutex<()> = Mutex::new(());
type Responses = HashMap<Url, (Instant, Arc<Value>)>;
static CACHE: LazyLock<Mutex<Responses>> = LazyLock::new(Mutex::default);

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value[key].as_str().filter(|s| !s.is_empty())
}

fn project_id(value: &Value) -> Result<&str> {
    text(value, "projectId").context("Modrinth project ID is required")
}

fn endpoint(parts: &[&str]) -> Result<Url> {
    let mut url = Url::parse(API)?;
    url.path_segments_mut()
        .expect("fixed API base URL")
        .pop_if_empty()
        .extend(parts.iter().copied());
    Ok(url)
}

fn get(app: &App, url: &Url) -> Result<reqwest::blocking::Response> {
    Ok(app.http.get(url.clone()).header("User-Agent", UA).send()?)
}

fn cached(app: &App, url: Url) -> Result<Arc<Value>> {
    {
        let mut cache = CACHE.lock().unwrap();
        let now = Instant::now();
        cache.retain(|_, (until, _)| *until > now);
        if let Some((_, value)) = cache.get(&url) {
            return Ok(Arc::clone(value));
        }
    }
    let value = Arc::new(get(app, &url)?.error_for_status()?.json()?);
    CACHE
        .lock()
        .unwrap()
        .insert(url, (Instant::now() + TTL, Arc::clone(&value)));
    Ok(value)
}

fn mapped(value: &Value, fields: &[(&str, &str)]) -> Value {
    Value::Object(
        fields
            .iter()
            .filter_map(|(from, to)| Some(((*to).to_owned(), value.get(*from)?.clone())))
            .collect(),
    )
}

fn facets(kind: &str, loader: Option<&str>, game_version: Option<&str>) -> Value {
    let mut groups = vec![vec![format!("project_type:{kind}")]];
    if let Some(version) = game_version {
        groups.push(vec![format!("versions:{version}")]);
    }
    if let Some(loader) = loader {
        groups.push(vec![format!("categories:{loader}")]);
    }
    json!(groups)
}

fn array(value: &Value) -> Result<&Vec<Value>> {
    value.as_array().context("Unexpected Modrinth API response")
}

fn search(app: &App, params: &Value) -> Result<Value> {
    let kind = text(params, "projectType").context("Modrinth project type is required")?;
    folder(kind)?;
    let limit = params["limit"]
        .as_f64()
        .unwrap_or(20.0)
        .floor()
        .clamp(1.0, 100.0) as u64;
    let offset = params["offset"].as_f64().unwrap_or(0.0).floor().max(0.0) as u64;
    let sort = text(params, "sort").unwrap_or("relevance");
    let loader = text(params, "loader");
    let game_version = text(params, "gameVersion");
    let mut filters = vec![(loader, game_version)];
    if loader.is_some() {
        filters.push((None, game_version));
    }
    if game_version.is_some() {
        filters.push((None, None));
    }
    let mut filters = filters.into_iter().peekable();
    let mut url = endpoint(&["search"])?;
    url.query_pairs_mut()
        .append_pair("query", text(params, "query").unwrap_or(""))
        .append_pair("limit", &limit.to_string())
        .append_pair("offset", &offset.to_string())
        .append_pair("index", sort);
    while let Some((loader, game_version)) = filters.next() {
        let mut request = url.clone();
        request
            .query_pairs_mut()
            .append_pair("facets", &facets(kind, loader, game_version).to_string());
        let response = get(app, &request)?;
        if response.status() == StatusCode::BAD_REQUEST && filters.peek().is_some() {
            continue;
        }
        let data: Value = response.error_for_status()?.json()?;
        let hits: Vec<_> = array(&data["hits"])?
            .iter()
            .map(|hit| {
                mapped(
                    hit,
                    &[
                        ("project_id", "projectId"),
                        ("slug", "slug"),
                        ("title", "title"),
                        ("description", "description"),
                        ("icon_url", "iconUrl"),
                        ("categories", "categories"),
                        ("client_side", "clientSide"),
                        ("server_side", "serverSide"),
                        ("downloads", "downloads"),
                        ("follows", "follows"),
                        ("author", "author"),
                        ("date_modified", "dateModified"),
                    ],
                )
            })
            .collect();
        return Ok(json!({"hits": hits, "totalHits": data["total_hits"]}));
    }
    unreachable!("at least one search is attempted")
}

fn details(app: &App, id: &str) -> Result<Value> {
    let project = cached(app, endpoint(&["project", id])?)?;
    let mut detail = mapped(
        &project,
        &[
            ("slug", "slug"),
            ("title", "title"),
            ("description", "description"),
            ("body", "body"),
            ("icon_url", "iconUrl"),
            ("downloads", "downloads"),
            ("followers", "followers"),
            ("client_side", "clientSide"),
            ("server_side", "serverSide"),
            ("categories", "categories"),
            ("project_url", "projectUrl"),
            ("source_url", "sourceUrl"),
            ("issues_url", "issuesUrl"),
            ("wiki_url", "wikiUrl"),
        ],
    );
    detail["projectId"] = json!(id);
    detail["gallery"] = Value::Array(
        project["gallery"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|image| {
                mapped(
                    image,
                    &[
                        ("url", "url"),
                        ("title", "title"),
                        ("description", "description"),
                        ("featured", "featured"),
                    ],
                )
            })
            .collect(),
    );
    Ok(detail)
}

fn versions(
    app: &App,
    id: &str,
    loader: Option<&str>,
    game_version: Option<&str>,
) -> Result<Arc<Value>> {
    let mut url = endpoint(&["project", id, "version"])?;
    // Changelogs make up much of the response and are never shown.
    url.query_pairs_mut()
        .append_pair("include_changelog", "false");
    if let Some(loader) = loader {
        url.query_pairs_mut()
            .append_pair("loaders", &json!([loader]).to_string());
    }
    if let Some(version) = game_version {
        url.query_pairs_mut()
            .append_pair("game_versions", &json!([version]).to_string());
    }
    let data = cached(app, url)?;
    array(&data)?;
    Ok(data)
}

fn published(v: &Value) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    chrono::DateTime::parse_from_rfc3339(v["date_published"].as_str()?).ok()
}

fn version_filters<'a>(
    loader: Option<&'a str>,
    version: Option<&'a str>,
) -> Vec<(Option<&'a str>, Option<&'a str>)> {
    let mut filters = vec![(loader, version)];
    if loader.is_some() && version.is_some() {
        filters.extend([(loader, None), (None, version)]);
    }
    if loader.is_some() || version.is_some() {
        filters.push((None, None));
    }
    filters
}

fn primary(version: &Value) -> Option<&Value> {
    let files = version["files"].as_array()?;
    files
        .iter()
        .find(|f| f["primary"].as_bool() == Some(true))
        .or(files.first())
}

fn list_versions(app: &App, id: &str, loader: Option<&str>, game: Option<&str>) -> Result<Value> {
    for (loader, game) in version_filters(loader, game) {
        let data = versions(app, id, loader, game)?;
        let mut versions: Vec<_> = array(&data)?.iter().collect();
        if versions.is_empty() {
            continue;
        }
        versions.sort_by_cached_key(|v| std::cmp::Reverse(published(v)));
        return Ok(Value::Array(
            versions
                .into_iter()
                .map(|v| {
                    let mut item = mapped(
                        v,
                        &[
                            ("id", "id"),
                            ("name", "name"),
                            ("version_number", "versionNumber"),
                            ("version_type", "versionType"),
                            ("date_published", "datePublished"),
                        ],
                    );
                    for (from, to) in [("loaders", "loaders"), ("game_versions", "gameVersions")] {
                        item[to] = v[from]
                            .as_array()
                            .map_or_else(|| json!([]), |values| json!(values));
                    }
                    let file = primary(v);
                    item["fileName"] = json!(
                        file.and_then(|f| text(f, "filename"))
                            .unwrap_or("No primary file")
                    );
                    if let Some(size) = file.and_then(|f| f.get("size")) {
                        item["fileSize"] = size.clone();
                    }
                    item
                })
                .collect(),
        ));
    }
    Ok(json!([]))
}

fn find_version(
    app: &App,
    id: &str,
    explicit: Option<&str>,
    loader: Option<&str>,
    game: Option<&str>,
) -> Result<Value> {
    if let Some(explicit) = explicit {
        // One version is a few kilobytes; a project's whole list can be over a megabyte.
        if let Ok(version) = cached(app, endpoint(&["version", explicit])?)
            && text(&version, "project_id") == Some(id)
        {
            return Ok(Value::clone(&version));
        }
        let data = versions(app, id, None, None)?;
        return array(&data)?
            .iter()
            .find(|v| text(v, "id") == Some(explicit))
            .cloned()
            .context("Selected version was not found on Modrinth");
    }
    let data = versions(app, id, loader, game)?;
    newest(array(&data)?.iter())
        .cloned()
        .context("No compatible versions found")
}

fn newest<'a>(versions: impl DoubleEndedIterator<Item = &'a Value>) -> Option<&'a Value> {
    versions.rev().max_by_key(|v| published(v))
}

/// How far a build is from a release; unknown channels count as the least stable.
fn channel(version: &Value) -> u8 {
    match text(version, "version_type") {
        Some("release") => 0,
        Some("beta") => 1,
        _ => 2,
    }
}

/// The newest compatible build, or the installed one when nothing newer exists. Going back
/// to an older build, or from a release to an alpha, can damage a plugin's saved data.
fn find_update(
    app: &App,
    id: &str,
    installed: Option<&str>,
    loader: Option<&str>,
    game: Option<&str>,
) -> Result<Value> {
    let data = versions(app, id, loader, game)?;
    let versions = array(&data)?;
    anyhow::ensure!(!versions.is_empty(), "No compatible versions found");
    // A build that was taken down can't be compared; offer the newest one then.
    let installed = installed.and_then(|version| {
        cached(app, endpoint(&["version", version]).ok()?)
            .ok()
            .filter(|version| text(version, "project_id") == Some(id))
    });
    let Some(installed) = installed else {
        return newest(versions.iter())
            .cloned()
            .context("No compatible versions found");
    };
    let update = newest(versions.iter().filter(|version| {
        channel(version) <= channel(&installed) && published(version) > published(&installed)
    }));
    Ok(update.unwrap_or(&installed).clone())
}

fn folder(kind: &str) -> Result<&'static str> {
    match kind {
        "mod" => Ok("mods"),
        "plugin" => Ok("plugins"),
        _ => bail!("Invalid Modrinth project type"),
    }
}

fn filename(raw: &str) -> Result<&str> {
    let name = raw.trim();
    if name.is_empty()
        || matches!(name, "." | "..")
        || name.len() > 255
        || name.contains(['/', '\\'])
    {
        bail!("Invalid Modrinth filename");
    }
    Ok(name)
}

fn file_path(server: &Path, kind: &str, name: &str) -> Result<PathBuf> {
    util::safe_path(server, &format!("{}/{}", folder(kind)?, filename(name)?))
}

fn entry_path(server: &Path, entry: &Value) -> Result<PathBuf> {
    file_path(
        server,
        text(entry, "projectType").context("Missing project type")?,
        text(entry, "fileName").context("Missing installed filename")?,
    )
}

fn manifest(server: &Path) -> Result<(PathBuf, Vec<Value>)> {
    let path = util::safe_path(server, ".catalyst/modrinth.json")?;
    let entries = match fs::File::open(&path) {
        Ok(file) => serde_json::from_reader(file).context("Invalid Modrinth install manifest")?,
        Err(err) if err.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(err) => return Err(err.into()),
    };
    Ok((path, entries))
}

enum DownloadDigest<'a> {
    Sha512(&'a str),
    Sha1(&'a str),
}

impl<'a> DownloadDigest<'a> {
    fn from_file(file: &'a Value) -> Result<Self> {
        let hashes = &file["hashes"];
        let (key, length) = if hashes.get("sha512").is_some() {
            ("sha512", 128)
        } else {
            ("sha1", 40)
        };
        let expected = hashes[key]
            .as_str()
            .filter(|value| value.len() == length && value.bytes().all(|b| b.is_ascii_hexdigit()))
            .with_context(|| format!("Modrinth did not provide a valid {key} download digest."))?;
        Ok(if key == "sha512" {
            Self::Sha512(expected)
        } else {
            Self::Sha1(expected)
        })
    }

    fn copy(&self, input: impl Read, output: impl Write) -> Result<()> {
        fn verify<D: Digest>(
            mut input: impl Read,
            mut output: impl Write,
            expected: &str,
        ) -> Result<()> {
            let mut digest = D::new();
            let mut buf = [0; 32 * 1024];
            loop {
                let n = input.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                let bytes = &buf[..n];
                digest.update(bytes);
                output.write_all(bytes)?;
            }
            anyhow::ensure!(
                hex::encode(digest.finalize()).eq_ignore_ascii_case(expected),
                "The Modrinth download did not match its expected digest."
            );
            Ok(())
        }
        match self {
            Self::Sha512(expected) => verify::<Sha512>(input, output, expected),
            Self::Sha1(expected) => verify::<Sha1>(input, output, expected),
        }
    }
}

fn download(app: &App, file: &Value, dest: &Path) -> Result<()> {
    let digest = DownloadDigest::from_file(file)?;
    let url = Url::parse(text(file, "url").context("Missing Modrinth download URL")?)?;
    let allowed = |url: &Url| {
        url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
    };
    anyhow::ensure!(allowed(&url), "Modrinth downloads must use HTTPS");
    let response = app.http.get(url).send()?.error_for_status()?;
    anyhow::ensure!(allowed(response.url()), "Modrinth downloads must use HTTPS");
    let file = fs::File::create(dest)?;
    digest.copy(response.take(MAX_FILE_BYTES), &file)?;
    // The old jar is deleted once this one is in place, so it has to be on disk by then.
    file.sync_all()?;
    Ok(())
}

struct FileChange {
    target: PathBuf,
    staged: Option<PathBuf>,
    tracked: bool,
}

impl FileChange {
    fn remove(target: PathBuf) -> Self {
        Self {
            target,
            staged: None,
            tracked: true,
        }
    }
}

fn occupied(target: &Path, tracked: bool) -> Result<bool> {
    match fs::symlink_metadata(target) {
        Ok(meta) if !meta.is_file() => {
            bail!(
                "The Modrinth destination is not a regular file: {}.",
                target.display()
            );
        }
        Ok(_) if !tracked => {
            bail!(
                "A file already exists at {}. Move it before installing this project.",
                target.display()
            );
        }
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn rename_noclobber(from: &Path, to: &Path) -> io::Result<()> {
    let mut path = tempfile::TempPath::try_from_path(from)?;
    path.disable_cleanup(true);
    path.persist_noclobber(to).map_err(|error| error.error)
}

struct Changes<'a> {
    app: &'a App,
    server: &'a Path,
    staging: tempfile::TempDir,
    entries: Vec<Value>,
    files: Vec<FileChange>,
    visiting: HashSet<String>,
}

impl<'a> Changes<'a> {
    fn new(app: &'a App, server: &'a Path, entries: Vec<Value>) -> Result<Self> {
        // On the server's volume, so files can be moved into place, but not among its own files.
        let parent = util::safe_path(server, ".catalyst")?;
        fs::create_dir_all(&parent)?;
        Ok(Self {
            app,
            server,
            staging: tempfile::tempdir_in(parent)?,
            entries,
            files: Vec::new(),
            visiting: HashSet::new(),
        })
    }

    fn stage(&mut self, request: &Value, version: &Value) -> Result<Value> {
        let id = project_id(request)?;
        if !self.visiting.insert(id.to_owned()) {
            bail!("Circular Modrinth dependency detected for {id}");
        }
        for dependency in version["dependencies"].as_array().into_iter().flatten() {
            if text(dependency, "dependency_type") != Some("required") {
                continue;
            }
            let pin = text(dependency, "version_id");
            let pinned_version = match (text(dependency, "project_id"), pin) {
                (None, Some(pin)) => Some(cached(self.app, endpoint(&["version", pin])?)?),
                _ => None,
            };
            let Some(dep_id) = text(dependency, "project_id").or_else(|| {
                pinned_version
                    .as_deref()
                    .and_then(|v| text(v, "project_id"))
            }) else {
                anyhow::ensure!(
                    pin.is_none(),
                    "Modrinth did not identify the project for a required dependency."
                );
                continue;
            };
            if let Some(entry) = self.entries.iter().find(|entry| {
                text(entry, "projectId") == Some(dep_id)
                    && entry_path(self.server, entry).is_ok_and(|path| {
                        path.is_file()
                            || self.files.iter().any(|change| {
                                same_path(&change.target, &path) && change.staged.is_some()
                            })
                    })
            }) {
                if let Some(pin) = pin
                    && text(entry, "versionId") != Some(pin)
                {
                    let parent = text(request, "title").unwrap_or(id);
                    let dependency = text(entry, "title").unwrap_or(dep_id);
                    let installed = text(entry, "versionId").unwrap_or("unknown");
                    bail!(
                        "{parent} requires {dependency} version {pin}, but version {installed} is installed or queued. Select the required dependency version and try again."
                    );
                }
                continue;
            }
            let dep_version = match &pinned_version {
                Some(version) => Arc::clone(version),
                None => Arc::new(find_version(
                    self.app,
                    dep_id,
                    pin,
                    text(request, "loader"),
                    text(request, "gameVersion"),
                )?),
            };
            let mut dep_request = mapped(
                request,
                &[
                    ("projectType", "projectType"),
                    ("loader", "loader"),
                    ("gameVersion", "gameVersion"),
                ],
            );
            dep_request["projectId"] = json!(dep_id);
            if let Ok(project) = details(self.app, dep_id) {
                for key in ["title", "slug", "iconUrl"] {
                    if let Some(value) = project.get(key) {
                        dep_request[key] = value.clone();
                    }
                }
            }
            self.stage(&dep_request, &dep_version)?;
        }
        let file = primary(version).context("No downloadable file available")?;
        let name = filename(text(file, "filename").context("Missing Modrinth filename")?)?;
        let target = file_path(
            self.server,
            text(request, "projectType").context("Missing project type")?,
            name,
        )?;
        let index = self
            .entries
            .iter()
            .position(|entry| text(entry, "projectId") == Some(id));
        let old = index
            .map(|i| entry_path(self.server, &self.entries[i]))
            .transpose()?;
        let tracked = old.as_ref().is_some_and(|path| same_path(path, &target));
        if occupied(&target, tracked)?
            && self.entries.iter().any(|entry| {
                text(entry, "projectId") != Some(id)
                    && entry_path(self.server, entry).is_ok_and(|path| same_path(&path, &target))
            })
        {
            bail!("Another tracked project already uses {name}.");
        }
        if self
            .files
            .iter()
            .any(|change| same_path(&change.target, &target))
        {
            bail!("Another project in this install already uses {name}.");
        }
        if let Some(old) = old.filter(|_| !tracked) {
            self.files.push(FileChange::remove(old));
        }
        let staged = self
            .staging
            .path()
            .join(format!("download-{}", self.files.len()));
        download(self.app, file, &staged)?;
        self.files.push(FileChange {
            target: target.clone(),
            staged: Some(staged),
            tracked,
        });
        let mut entry = mapped(
            request,
            &[
                ("projectId", "projectId"),
                ("projectType", "projectType"),
                ("slug", "slug"),
                ("iconUrl", "iconUrl"),
                ("loader", "loader"),
                ("gameVersion", "gameVersion"),
            ],
        );
        entry["versionId"] = json!(text(version, "id").context("Missing Modrinth version ID")?);
        entry["fileName"] = json!(name);
        entry["title"] = json!(text(request, "title").unwrap_or(id));
        entry["installedAt"] = json!(util::now());
        if let Some(index) = index {
            self.entries[index] = entry.clone();
        } else {
            self.entries.push(entry.clone());
        }
        self.entries.retain(|entry| {
            text(entry, "projectId") == Some(id)
                || !entry_path(self.server, entry).is_ok_and(|path| same_path(&path, &target))
        });
        self.visiting.remove(id);
        Ok(entry)
    }

    fn commit(self, manifest: &Path) -> Result<()> {
        // Keeps the swap apart from a backup restore and from file edits.
        let _editing = lock(&self.app.file_edits);
        let _guard = lock(&COMMIT_LOCK);
        let mut applied = Vec::new();
        let result: Result<()> = (|| {
            for (i, change) in self.files.iter().enumerate() {
                let target = &change.target;
                let saved = if occupied(target, change.tracked)? {
                    let backup = self.staging.path().join(format!("backup-{i}"));
                    fs::rename(target, &backup)?;
                    Some(backup)
                } else {
                    None
                };
                applied.push((target, saved, false));
                if let Some(staged) = &change.staged {
                    fs::create_dir_all(target.parent().context("Missing install directory")?)?;
                    match rename_noclobber(staged, target) {
                        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                            bail!(
                                "A file already exists at {}. Move it before installing this project.",
                                target.display()
                            );
                        }
                        result => result?,
                    }
                    applied.last_mut().unwrap().2 = true;
                }
            }
            util::write_json(manifest, &json!(self.entries))
        })();
        if let Err(error) = result {
            let mut rollback_error = None;
            for (target, saved, installed) in applied.into_iter().rev() {
                let rollback: io::Result<()> = match saved {
                    Some(saved) if installed => fs::rename(saved, target),
                    Some(saved) => rename_noclobber(&saved, target),
                    None if installed => fs::remove_file(target),
                    None => Ok(()),
                };
                if let Err(rollback) = rollback {
                    rollback_error.get_or_insert(rollback);
                }
            }
            if let Some(rollback) = rollback_error {
                let backup = self.staging.keep();
                bail!(
                    "{error:#}; rollback failed: {rollback}. Recovery files: {}",
                    backup.display()
                );
            }
            return Err(error);
        }
        Ok(())
    }
}

fn install_lock(server: &Path) -> Arc<Mutex<()>> {
    let mut locks = INSTALL_LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    locks.retain(|_, lock| Arc::strong_count(lock) > 1);
    Arc::clone(locks.entry(server.to_owned()).or_default())
}

fn lock(mutex: &Mutex<()>) -> MutexGuard<'_, ()> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

fn same_path(a: &Path, b: &Path) -> bool {
    a == b
        || cfg!(windows)
            && a.to_string_lossy()
                .eq_ignore_ascii_case(&b.to_string_lossy())
}

fn install(app: &App, server: &Path, request: &Value, update: bool) -> Result<Value> {
    let id = project_id(request)?;
    let (path, entries) = manifest(server)?;
    let mut request = request.clone();
    if update {
        let existing = entries
            .iter()
            .find(|entry| text(entry, "projectId") == Some(id))
            .context("Not installed")?;
        for key in ["projectType", "title", "slug", "iconUrl"] {
            request[key] = existing[key].clone();
        }
        for key in ["loader", "gameVersion"] {
            if request[key].is_null() {
                request[key] = existing[key].clone();
            }
        }
        let version = find_update(
            app,
            id,
            text(existing, "versionId"),
            text(&request, "loader"),
            text(&request, "gameVersion"),
        )?;
        if text(&version, "id") == text(existing, "versionId")
            && entry_path(server, existing)?.is_file()
        {
            return Ok(json!({"success": true, "updated": false, "entry": existing}));
        }
        let mut changes = Changes::new(app, server, entries)?;
        let entry = changes.stage(&request, &version)?;
        changes.commit(&path)?;
        return Ok(json!({"success": true, "updated": true, "entry": entry}));
    }
    let version = find_version(
        app,
        id,
        text(&request, "versionId"),
        text(&request, "loader"),
        text(&request, "gameVersion"),
    )?;
    let mut changes = Changes::new(app, server, entries)?;
    let entry = changes.stage(&request, &version)?;
    changes.commit(&path)?;
    Ok(json!({"success": true, "entry": entry}))
}

fn remove(app: &App, server: &Path, id: &str) -> Result<Value> {
    let (path, mut entries) = manifest(server)?;
    let Some(index) = entries
        .iter()
        .position(|entry| text(entry, "projectId") == Some(id))
    else {
        return Ok(json!({"success": true}));
    };
    let target = entry_path(server, &entries.remove(index))?;
    let shared = entries
        .iter()
        .any(|entry| entry_path(server, entry).is_ok_and(|p| same_path(&p, &target)));
    let mut changes = Changes::new(app, server, entries)?;
    if !shared {
        changes.files.push(FileChange::remove(target));
    }
    changes.commit(&path)?;
    Ok(json!({"success": true}))
}

pub fn call(app: &Arc<App>, action: &str, args: &Value) -> Result<Value> {
    match action {
        "searchModrinth" => search(app, &args[0]),
        "getModrinthProject" => details(app, util::arg(args, 0)?),
        "listModrinthVersions" => list_versions(
            app,
            util::arg(args, 0)?,
            args[1].as_str().filter(|s| !s.is_empty()),
            args[2].as_str().filter(|s| !s.is_empty()),
        ),
        "listModrinthInstalls" => {
            let id = util::arg(args, 0)?;
            let kind = util::arg(args, 1)?;
            let Ok(server) = app.server_path(id) else {
                return Ok(json!([]));
            };
            let _guard = lock(&COMMIT_LOCK);
            let (_, mut entries) = manifest(&server)?;
            entries.retain(|entry| {
                text(entry, "projectType") == Some(kind)
                    && entry_path(&server, entry).is_ok_and(|path| path.is_file())
            });
            Ok(Value::Array(entries))
        }
        "installModrinthProject" | "updateModrinthInstall" | "removeModrinthInstall" => {
            let update = action == "updateModrinthInstall";
            let result = (|| {
                let server = app.server_path(util::arg(args, 0)?)?;
                let installing = install_lock(&server);
                let _guard = lock(&installing);
                if action == "removeModrinthInstall" {
                    remove(app, &server, util::arg(args, 1)?)
                } else {
                    install(app, &server, &args[1], update)
                }
            })();
            Ok(result.unwrap_or_else(|error| {
                let mut value = json!({"success": false, "error": error.to_string()});
                if update {
                    value["updated"] = json!(false);
                }
                value
            }))
        }
        _ => bail!("Unknown Modrinth command: {action}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_search_facets_in_separate_and_groups() {
        assert_eq!(
            facets("plugin", Some("paper"), Some("1.21")),
            json!([
                ["project_type:plugin"],
                ["versions:1.21"],
                ["categories:paper"]
            ])
        );
        assert_eq!(
            version_filters(Some("paper"), Some("1.21")),
            vec![
                (Some("paper"), Some("1.21")),
                (Some("paper"), None),
                (None, Some("1.21")),
                (None, None),
            ]
        );
    }

    fn respond(url: Url, value: Value) {
        CACHE
            .lock()
            .unwrap()
            .insert(url, (Instant::now() + TTL, Arc::new(value)));
    }

    #[test]
    fn updates_never_downgrade_or_leave_the_release_channel() -> Result<()> {
        let root = tempfile::tempdir()?;
        let app = App::new(root.path())?;
        let id = "catalyst-update-fixture";
        let build = |version: &str, kind: &str, day: u32| {
            json!({"id": format!("{id}-{version}"), "project_id": id, "version_type": kind,
                "date_published": format!("2024-01-{day:02}T00:00:00Z")})
        };
        let compatible = [
            build("alpha", "alpha", 20),
            build("beta", "beta", 9),
            build("new", "release", 8),
            build("old", "release", 1),
        ];
        // Installed on purpose from the full list; not tagged for this server's version.
        let hotfix = build("hotfix", "release", 15);
        for version in compatible.iter().chain([&hotfix]) {
            respond(
                endpoint(&["version", text(version, "id").unwrap()])?,
                version.clone(),
            );
        }
        let mut url = endpoint(&["project", id, "version"])?;
        url.query_pairs_mut()
            .append_pair("include_changelog", "false")
            .append_pair("loaders", "[\"paper\"]")
            .append_pair("game_versions", "[\"1.21\"]");
        respond(url, json!(compatible));
        for (installed, expected) in [
            ("old", "new"),
            ("new", "new"),
            ("beta", "beta"),
            ("alpha", "alpha"),
            ("hotfix", "hotfix"),
        ] {
            let installed = format!("{id}-{installed}");
            let found = find_update(&app, id, Some(&installed), Some("paper"), Some("1.21"))?;
            assert_eq!(found["id"], format!("{id}-{expected}"), "from {installed}");
        }

        let (manifest, _) = manifest(root.path())?;
        let entry = json!({"projectId": id, "projectType": "plugin", "fileName": "demo.jar",
            "versionId": format!("{id}-hotfix"), "loader": "paper", "gameVersion": "1.21"});
        util::write_json(&manifest, &json!([entry]))?;
        fs::create_dir_all(root.path().join("plugins"))?;
        fs::write(root.path().join("plugins/demo.jar"), b"hotfix")?;
        let result = install(&app, root.path(), &json!({"projectId": id}), true)?;
        assert_eq!(result["updated"], false);
        assert_eq!(fs::read(root.path().join("plugins/demo.jar"))?, b"hotfix");
        Ok(())
    }

    #[test]
    fn listing_does_not_wait_for_a_running_download() -> Result<()> {
        let root = tempfile::tempdir()?;
        let app = App::new(root.path().join("data"))?;
        app.insert_server(json!({"id": "x", "name": "Test", "serverPath": root.path(), "framework": "Paper", "version": "1.21"}))?;
        let installing = install_lock(&app.server_path("x")?);
        let _download = lock(&installing);
        let other = install_lock(Path::new("another server"));
        assert!(other.try_lock().is_ok());
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(call(&app, "listModrinthInstalls", &json!(["x", "plugin"])));
        });
        assert_eq!(receiver.recv_timeout(Duration::from_secs(10))??, json!([]));
        Ok(())
    }

    #[test]
    fn install_keeps_untracked_files_even_if_they_appear_after_staging() -> Result<()> {
        let root = tempfile::tempdir()?;
        let app = App::new(root.path())?;
        let target = root.path().join("plugins/demo.jar");
        fs::create_dir_all(target.parent().unwrap())?;
        fs::write(&target, b"manually installed")?;
        let (manifest, _) = manifest(root.path())?;
        util::write_json(&manifest, &json!([]))?;

        let request = json!({"projectId": "demo", "projectType": "plugin"});
        let version = json!({"id": "v1", "files": [{"filename": "demo.jar"}]});
        let mut changes = Changes::new(&app, root.path(), Vec::new())?;
        let error = changes.stage(&request, &version).unwrap_err();
        assert!(error.to_string().contains("already exists"));

        fs::remove_file(&target)?;
        let staged = changes.staging.path().join("staged.jar");
        fs::write(&staged, b"downloaded")?;
        assert!(!occupied(&target, false)?);
        fs::write(&target, b"manually installed")?;
        changes.files.push(FileChange {
            target: target.clone(),
            staged: Some(staged),
            tracked: false,
        });
        assert!(
            changes
                .commit(&manifest)
                .unwrap_err()
                .to_string()
                .contains("already exists")
        );
        assert_eq!(fs::read(&target)?, b"manually installed");
        assert_eq!(util::read_json(&manifest)?, json!([]));
        Ok(())
    }

    #[test]
    fn commit_replaces_tracked_files_and_reinstalls_missing_ones() -> Result<()> {
        let root = tempfile::tempdir()?;
        let app = App::new(root.path())?;
        let target = root.path().join("plugins/demo.jar");
        let (manifest, _) = manifest(root.path())?;
        fs::create_dir_all(target.parent().unwrap())?;
        for old in [Some(b"previous".as_slice()), None] {
            if let Some(old) = old {
                fs::write(&target, old)?;
            }
            let entry = json!({"projectId": "demo", "projectType": "plugin", "fileName": "demo.jar", "versionId": "v2"});
            let mut changes = Changes::new(&app, root.path(), vec![entry.clone()])?;
            let staged = changes.staging.path().join("staged.jar");
            assert!(staged.starts_with(root.path().join(".catalyst")));
            fs::write(&staged, b"updated")?;
            changes.files.push(FileChange {
                target: target.clone(),
                staged: Some(staged),
                tracked: true,
            });
            changes.commit(&manifest)?;
            assert_eq!(fs::read(&target)?, b"updated");
            assert_eq!(util::read_json(&manifest)?, json!([entry]));
            fs::remove_file(&target)?;
        }
        Ok(())
    }

    #[test]
    fn requires_and_verifies_a_supported_download_digest() -> Result<()> {
        let bytes = b"fixture jar";
        let sha1 = hex::encode(Sha1::digest(bytes));
        let sha512 = hex::encode(Sha512::digest(bytes));
        for hashes in [
            json!({}),
            json!({"sha1": ""}),
            json!({"sha1": "x".repeat(40)}),
            json!({"sha512": "f".repeat(127)}),
            json!({"sha512": "", "sha1": sha1}),
            json!({"sha512": null, "sha1": sha1}),
        ] {
            assert!(
                DownloadDigest::from_file(&json!({"hashes": hashes})).is_err(),
                "{hashes}"
            );
        }
        for hashes in [
            json!({"sha512": sha512.to_uppercase(), "sha1": sha1}),
            json!({"sha1": sha1}),
        ] {
            let file = json!({"hashes": hashes});
            let digest = DownloadDigest::from_file(&file)?;
            let mut output = Vec::new();
            digest.copy(bytes.as_slice(), &mut output)?;
            assert_eq!(output, bytes);
            assert!(digest.copy(b"wrong bytes".as_slice(), io::sink()).is_err());
        }
        Ok(())
    }

    #[test]
    fn installed_and_staged_dependencies_must_match_required_pins() -> Result<()> {
        let root = tempfile::tempdir()?;
        let app = App::new(root.path())?;
        let target = root.path().join("plugins/dep.jar");
        let (manifest, _) = manifest(root.path())?;
        fs::create_dir_all(target.parent().unwrap())?;
        let entries = vec![
            json!({"projectId": "dep", "projectType": "plugin", "fileName": "dep.jar", "versionId": "v1"}),
        ];
        util::write_json(&manifest, &json!(entries))?;
        let request = json!({"projectId": "parent", "projectType": "plugin"});
        let version = json!({"dependencies": [
            {"dependency_type": "required", "project_id": "dep", "version_id": "v2"}
        ]});
        for staged in [false, true] {
            let mut changes = Changes::new(&app, root.path(), entries.clone())?;
            if staged {
                changes.files.push(FileChange {
                    target: target.clone(),
                    staged: Some(changes.staging.path().join("staged.jar")),
                    tracked: false,
                });
            } else {
                fs::write(&target, b"installed dependency")?;
            }
            let error = changes.stage(&request, &version).unwrap_err().to_string();
            assert!(error.contains("requires dep version v2"), "{error}");
            assert!(error.contains("version v1"), "{error}");
            assert_eq!(util::read_json(&manifest)?, json!(entries));
            assert!(!root.path().join("plugins/parent.jar").exists());
            if !staged {
                assert_eq!(fs::read(&target)?, b"installed dependency");
                fs::remove_file(&target)?;
            }
        }
        Ok(())
    }

    #[test]
    fn places_files_by_kind_and_rejects_names_that_escape_or_alias() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path();
        for (kind, directory) in [("plugin", "plugins"), ("mod", "mods")] {
            let actual = file_path(path, kind, " demo.jar ")?;
            assert_eq!(actual, path.join(directory).join("demo.jar"));
        }
        for unsafe_name in [
            "../escape.jar",
            "..\\escape.jar",
            "C:escape.jar",
            "file.jar:stream",
            "NUL.jar",
            ".",
            "..",
        ] {
            assert!(
                file_path(path, "plugin", unsafe_name).is_err(),
                "{unsafe_name}"
            );
        }
        Ok(())
    }
}
