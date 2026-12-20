use super::{files, managed_root};
use crate::{App, util};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Number, Value, json};
use std::{
    borrow::Cow,
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
use uuid::Uuid;
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

const MANIFEST: &str = "manifest.json";
const MAX_ENTRIES: usize = 20_000;
const MAX_UNCOMPRESSED: u64 = 4 * 1024 * 1024 * 1024;
const MAX_MANIFEST: u64 = 1024 * 1024;

#[derive(Deserialize)]
struct Manifest {
    server: ManifestServer,
}

#[derive(Deserialize)]
struct ManifestServer {
    name: String,
    platform: String,
    #[serde(rename = "mcVersion")]
    mc_version: String,
    #[serde(rename = "ramMB")]
    ram_mb: Number,
    #[serde(rename = "jarFile")]
    jar_file: Option<String>,
}

impl ManifestServer {
    fn into_record(self, id: &str, path: &Path, custom_name: &str) -> Value {
        json!({
            "id": id, "name": if custom_name.is_empty() { &self.name } else { custom_name },
            "version": self.mc_version, "framework": self.platform, "serverPath": path,
            "ramMB": self.ram_mb, "status": "Offline", "players": "0/20",
            "createdAt": util::now(), "jarFile": self.jar_file.filter(|name| !name.is_empty()).unwrap_or_else(|| "server.jar".to_owned()),
        })
    }
}

pub(super) fn pick_archive() -> Result<Value> {
    let selected = rfd::FileDialog::new()
        .set_title("Select Server Export")
        .add_filter("ZIP archives", &["zip"])
        .pick_file();
    Ok(match selected {
        Some(path) => json!({"success": true, "filePath": path}),
        None => json!({"success": false, "error": "No file selected"}),
    })
}

fn path_name(name: &str, directory: bool) -> Result<Cow<'_, str>> {
    let name = if directory {
        name.strip_suffix(['/', '\\']).unwrap_or(name)
    } else {
        name
    };
    let normalized = if name.contains('\\') {
        Cow::Owned(name.replace('\\', "/"))
    } else {
        Cow::Borrowed(name)
    };
    ensure!(
        normalized.split('/').all(files::valid_name),
        "Invalid path in server export archive"
    );
    Ok(normalized)
}

fn unpack(path: &Path, destination: &Path) -> Result<ManifestServer> {
    let mut zip = ZipArchive::new(File::open(path)?)?;
    ensure!(
        zip.len() <= MAX_ENTRIES,
        "Import archive contains too many files"
    );
    let manifest = {
        let entry = zip
            .by_name(MANIFEST)
            .context("Invalid export file: missing manifest.json")?;
        let size = entry.size();
        ensure!(
            entry.is_file() && size <= MAX_MANIFEST,
            "Invalid export manifest"
        );
        let mut bytes = Vec::with_capacity(size as usize);
        entry.take(size + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 == size, "Invalid export manifest size");
        let manifest: Manifest =
            serde_json::from_slice(&bytes).context("Invalid export manifest")?;
        if let Some(jar) = &manifest.server.jar_file {
            ensure!(
                jar.is_empty() || files::valid_name(jar),
                "Invalid server JAR filename in export manifest"
            );
        }
        manifest.server
    };
    let mut total = 0;
    let mut seen = HashSet::with_capacity(zip.len());
    for index in 0..zip.len() {
        let entry = zip.by_index(index)?;
        let directory = entry.is_dir();
        ensure!(
            !entry.is_symlink(),
            "Linked archive entries are not supported"
        );
        let raw_name = entry
            .name()
            .context("Invalid filename in server export archive")?;
        let name = path_name(&raw_name, directory)?;
        ensure!(
            seen.insert(name.to_lowercase()),
            "Duplicate path in server export archive"
        );
        if name == MANIFEST {
            ensure!(raw_name == MANIFEST, "Invalid server manifest path");
            continue;
        }
        ensure!(
            !name.eq_ignore_ascii_case(MANIFEST),
            "Conflicting server manifest path"
        );
        let output = destination.join(name.as_ref());
        if directory {
            ensure!(
                entry.size() == 0,
                "Invalid directory in server export archive"
            );
            fs::create_dir_all(output)?;
        } else {
            let size = entry.size();
            ensure!(
                size <= MAX_UNCOMPRESSED - total,
                "Import archive is too large"
            );
            fs::create_dir_all(output.parent().context("Invalid archive path")?)?;
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(output)?;
            let written = io::copy(&mut entry.take(size + 1), &mut file)?;
            ensure!(written == size, "Invalid uncompressed file size in archive");
            total += written;
        }
    }
    Ok(manifest)
}

pub(super) fn import(app: &App, archive: &Path, custom_name: &str) -> Result<Value> {
    // Initialize recovery before extraction can expose a new server folder.
    app.servers()?;
    let servers = managed_root(&app.root)?;
    let staging = tempfile::tempdir_in(&servers)?;
    let data = staging.path().join("data");
    fs::create_dir(&data)?;
    let manifest = unpack(archive, &data)?;
    let id = Uuid::new_v4().to_string();
    let destination = servers.join(&id);
    let mut record = manifest.into_record(&id, &destination, custom_name);
    record["eulaAccepted"] = json!(files::eula_accepted(&data));
    fs::rename(&data, &destination)?;
    if let Err(error) = app.insert_server(record.clone()) {
        if let Err(cleanup) = fs::remove_dir_all(&destination) {
            return Err(error).context(format!(
                "Could not remove incomplete server directory ({}): {cleanup}",
                destination.display()
            ));
        }
        return Err(error);
    }
    Ok(json!({"success": true, "server": record}))
}

fn options(size: u64) -> SimpleFileOptions {
    SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .large_file(size >= u32::MAX as u64)
}

fn write_archive(
    root: &Path,
    output: &Path,
    staged: &mut NamedTempFile,
    record: &Value,
) -> Result<()> {
    let mut manifest = json!({
        "version": "1.0", "exportedAt": util::now(), "server": {
            "name": record["name"], "platform": record["framework"],
            "mcVersion": record["version"], "ramMB": record["ramMB"],
        },
    });
    if let Some(jar) = record.get("jarFile") {
        manifest["server"]["jarFile"] = jar.clone();
    }
    let staged_path = staged.path().to_path_buf();
    let mut zip = ZipWriter::new(staged.as_file_mut());
    zip.start_file(MANIFEST, options(0))?;
    serde_json::to_writer_pretty(&mut zip, &manifest)?;
    let entries = files::walk(root).filter_entry(|entry| {
        let excluded = entry.depth() == 1
            && entry.file_name().to_str().is_some_and(|name| {
                name.eq_ignore_ascii_case(MANIFEST)
                    || (entry.file_type().is_dir() && matches!(name, "logs" | "backups" | "cache"))
            });
        !excluded
            && files::traversable(entry)
            && entry.path() != output
            && entry.path() != staged_path
    });
    for entry in entries {
        let entry = entry?;
        let relative = entry.path().strip_prefix(root)?;
        let mut name = String::new();
        for component in relative.components() {
            let component = component
                .as_os_str()
                .to_str()
                .context("Server filename is not valid Unicode")?;
            ensure!(
                files::valid_name(component),
                "Server filename is not supported in exports: {component}"
            );
            if !name.is_empty() {
                name.push('/');
            }
            name.push_str(component);
        }
        if entry.file_type().is_dir() {
            zip.add_directory(name, options(0))?;
        } else if entry.file_type().is_file() {
            let mut file = File::open(entry.path())?;
            zip.start_file(name, options(file.metadata()?.len()))?;
            io::copy(&mut file, &mut zip)?;
        }
    }
    zip.finish()?.flush()?;
    Ok(())
}

fn default_destination(record: &Value) -> Result<(PathBuf, String)> {
    let downloads = dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join("Downloads")))
        .context("Downloads folder not found; choose an export destination")?;
    fs::create_dir_all(&downloads)?;
    let name = record["name"]
        .as_str()
        .unwrap_or("server")
        .chars()
        .filter(|&ch| {
            ch >= ' ' && !matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        })
        .take(64)
        .collect::<String>();
    let name = name.trim_matches(|ch: char| ch.is_whitespace() || ch == '.');
    Ok((
        downloads,
        if name.is_empty() { "server" } else { name }.to_owned(),
    ))
}

pub(super) fn export(app: &App, id: &str, destination: Option<&Path>) -> Result<Value> {
    let record = app.server(id)?;
    let server = Path::new(
        record["serverPath"]
            .as_str()
            .context("Invalid server path")?,
    );
    let server = files::target(server, "", true)?.canonicalize()?;
    let (parent, name) = if let Some(destination) = destination {
        let filename = destination
            .file_name()
            .and_then(|name| name.to_str())
            .context("Invalid export filename")?;
        ensure!(files::valid_name(filename), "Invalid export filename");
        let parent = destination
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        (parent.to_path_buf(), filename.to_owned())
    } else {
        default_destination(&record)?
    };
    let parent = parent
        .canonicalize()
        .context("Export destination folder not found")?;
    let output = match destination {
        Some(_) => parent.join(&name),
        None => parent.join(format!("{name}-export.zip")),
    };
    let mut staged = NamedTempFile::new_in(&parent)?;
    write_archive(&server, &output, &mut staged, &record)?;
    staged.as_file().sync_all()?;
    let result = if let Some(destination) = destination {
        staged.persist(&output).map_err(|error| error.error)?;
        // Keep the user-selected spelling (rather than a Windows canonical namespace path).
        destination.to_path_buf()
    } else {
        let mut candidate = output;
        let mut suffix = 2;
        loop {
            match staged.persist_noclobber(&candidate) {
                Ok(_) => break candidate,
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                    staged = error.file;
                    candidate = parent.join(format!("{name}-export-{suffix}.zip"));
                    suffix += 1;
                }
                Err(error) => return Err(error.error.into()),
            }
        }
    };
    Ok(json!({"success": true, "path": result}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_round_trip_preserves_legacy_manifest_and_world_data() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let app = App::new(temp.path())?;
        let source = managed_root(temp.path())?.join("source");
        fs::create_dir_all(source.join("world/region"))?;
        fs::create_dir_all(source.join("world/empty"))?;
        fs::create_dir_all(source.join("logs"))?;
        fs::write(source.join("world/region/r.0.0.mca"), b"world data")?;
        fs::write(source.join("logs/latest.log"), b"not exported")?;
        fs::write(source.join("launcher.jar"), b"jar bytes")?;
        fs::write(source.join(MANIFEST), b"not the export manifest")?;
        let archive = source.join("export.zip");
        app.insert_server(json!({
            "id": "source", "name": "My Server", "framework": "Fabric", "version": "1.21",
            "serverPath": source, "ramMB": 4096, "jarFile": "launcher.jar", "status": "Offline",
        }))?;
        assert_eq!(
            app.call("exportServer", &json!(["source", archive]))?["path"],
            json!(archive)
        );
        let result = app.call("importServer", &json!([archive, "Renamed"]))?;
        let record = app.server(
            result["server"]["id"]
                .as_str()
                .context("Missing imported server ID")?,
        )?;
        let output = Path::new(
            record["serverPath"]
                .as_str()
                .context("Missing imported server folder")?,
        );
        assert_eq!(record["name"], "Renamed");
        assert_eq!(record["framework"], "Fabric");
        assert_eq!(record["version"], "1.21");
        assert_eq!(record["jarFile"], "launcher.jar");
        assert_eq!(record["ramMB"], 4096);
        assert_eq!(record["eulaAccepted"], false);
        assert!(output.join("world/empty").is_dir());
        assert_eq!(
            fs::read(output.join("world/region/r.0.0.mca"))?.as_slice(),
            b"world data"
        );
        assert_eq!(
            fs::read(output.join("launcher.jar"))?.as_slice(),
            b"jar bytes"
        );
        assert!(!output.join(MANIFEST).exists());
        assert!(!output.join("logs").exists());
        assert!(!output.join("export.zip").exists());
        assert_eq!(fs::read_dir(output)?.count(), 2);
        Ok(())
    }

    #[test]
    fn old_manifest_without_jar_file_uses_legacy_default() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let archive = temp.path().join("legacy.zip");
        let mut zip = ZipWriter::new(File::create(&archive)?);
        zip.start_file(MANIFEST, options(0))?;
        zip.write_all(br#"{"version":"1.0","exportedAt":"2026-02-10T00:00:00.000Z","server":{"name":"Legacy","platform":"Vanilla","mcVersion":"1.20","ramMB":1024}}"#)?;
        zip.start_file("server.jar", options(0))?;
        zip.write_all(b"legacy jar")?;
        zip.finish()?;
        let output = temp.path().join("restored");
        fs::create_dir(&output)?;
        let record = unpack(&archive, &output)?.into_record("new-id", &output, "");
        assert_eq!(record["name"], "Legacy");
        assert_eq!(record["jarFile"], "server.jar");
        assert_eq!(record["players"], "0/20");
        assert_eq!(
            fs::read(output.join("server.jar"))?.as_slice(),
            b"legacy jar"
        );
        Ok(())
    }

    #[test]
    fn archive_paths_are_portable_and_cannot_escape_the_server() -> Result<()> {
        assert_eq!(
            path_name("world\\region\\chunk.mca", false)?,
            "world/region/chunk.mca"
        );
        for invalid in [
            "../sibling",
            "world/../../sibling",
            "/absolute",
            "C:\\absolute",
            "server:stream",
            "world/NUL",
            "file. ",
        ] {
            assert!(path_name(invalid, false).is_err(), "accepted {invalid}");
        }
        Ok(())
    }

    #[test]
    fn rejecting_a_linked_entry_leaves_no_partial_server() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let app = App::new(temp.path())?;
        let archive = temp.path().join("unsupported.zip");
        let mut zip = ZipWriter::new(File::create(&archive)?);
        zip.start_file(MANIFEST, options(0))?;
        zip.write_all(
            br#"{"server":{"name":"Linked","platform":"Vanilla","mcVersion":"1.20","ramMB":1024}}"#,
        )?;
        zip.start_file("world/level.dat", options(0))?;
        zip.write_all(b"world data")?;
        zip.add_symlink("world/level-copy.dat", "level.dat", options(0))?;
        zip.finish()?;

        assert!(app.call("importServer", &json!([archive, ""])).is_err());
        assert!(app.servers()?.is_empty());
        assert!(fs::read_dir(managed_root(temp.path())?)?.next().is_none());
        Ok(())
    }
}
