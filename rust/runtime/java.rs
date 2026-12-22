use super::catalog::{https, verify_digest};
use crate::{App, util};
use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use sha2::Sha256;
use std::{
    collections::HashSet,
    env, fs,
    path::{Path, PathBuf},
    process::Stdio,
    sync::LazyLock,
    thread,
    time::{Duration, Instant},
};
use walkdir::WalkDir;

const JAVA: &str = if cfg!(windows) { "java.exe" } else { "java" };
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) fn required(mc_version: &str, plugin_server: bool) -> u32 {
    static VERSION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^([0-9]+)\.([0-9]+)(?:\.([0-9]+))?").unwrap());
    let Some(parts) = VERSION.captures(mc_version) else {
        return 8;
    };
    let number = |n| {
        parts
            .get(n)
            .and_then(|part| part.as_str().parse::<u32>().ok())
            .unwrap_or(0)
    };
    match (number(1), number(2), number(3)) {
        (26.., _, _) => 25,
        (1, 21.., _) | (1, 20, 5..) => 21,
        (1, 20, _) if plugin_server => 21,
        (1, 17..=20, _) => 17,
        (1, 16, 5..) if plugin_server => 16,
        (1, 12..=16, _) if plugin_server => 11,
        _ => 8,
    }
}

fn parse_version(text: &str) -> Option<u32> {
    static VERSION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?m)\bversion "([0-9]+)(?:\.([0-9]+))?"#).unwrap());
    let parts = VERSION.captures(text)?;
    let major = parts[1].parse().ok()?;
    if major == 1 {
        return Some(
            parts
                .get(2)
                .and_then(|v| v.as_str().parse().ok())
                .unwrap_or(major),
        );
    }
    Some(major)
}

pub(super) fn probe(path: &Path) -> Option<u32> {
    let mut child = util::command(path)
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + VERSION_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return None,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let output = child.wait_with_output().ok()?;
    parse_version(&String::from_utf8_lossy(&output.stderr))
        .or_else(|| parse_version(&String::from_utf8_lossy(&output.stdout)))
}

#[derive(Serialize)]
pub(super) struct Java {
    path: PathBuf,
    version: u32,
}

pub(super) fn discover(root: &Path) -> Vec<Java> {
    let mut paths = Vec::new();
    if let Some(home) = env::var_os("JAVA_HOME") {
        paths.push(PathBuf::from(home).join("bin").join(JAVA));
    }
    if let Some(path) = env::var_os("PATH") {
        paths.extend(
            env::split_paths(&path)
                .filter(|path| path.is_absolute())
                .map(|path| path.join(JAVA)),
        );
    }
    let mut roots = Vec::new();
    if cfg!(windows) {
        for program_files in ["ProgramFiles", "ProgramFiles(x86)"]
            .into_iter()
            .filter_map(env::var_os)
        {
            let base = PathBuf::from(program_files);
            roots.extend(
                [
                    "Java",
                    "Eclipse Foundation",
                    "AdoptOpenJDK",
                    "Amazon Corretto",
                    "BellSoft",
                    "Zulu",
                    "Microsoft",
                ]
                .map(|name| base.join(name)),
            );
        }
        if let Some(local) = env::var_os("LOCALAPPDATA") {
            roots.push(
                PathBuf::from(local)
                    .join("Programs")
                    .join("Eclipse Foundation"),
            );
        }
    } else if cfg!(target_os = "macos") {
        roots.extend([
            PathBuf::from("/Library/Java/JavaVirtualMachines"),
            PathBuf::from("/System/Library/Java/JavaVirtualMachines"),
        ]);
    } else {
        roots.extend([PathBuf::from("/usr/lib/jvm"), PathBuf::from("/usr/java")]);
    }
    for directory in roots {
        paths.extend(java_binaries(&directory));
    }
    if let Ok(entries) = fs::read_dir(root.join("runtimes")) {
        for entry in entries
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("java-"))
        {
            paths.extend(java_binaries(&entry.path()));
        }
    }
    let mut found = HashSet::new();
    paths.retain(|path| path.is_file() && found.insert(path.clone()));
    // Every probe starts a JVM. Running them together makes a server start wait for the
    // slowest one instead of all of them.
    let mut installed = thread::scope(|scope| {
        let probes = paths
            .into_iter()
            .map(|path| scope.spawn(move || probe(&path).map(|version| Java { path, version })))
            .collect::<Vec<_>>();
        probes
            .into_iter()
            .filter_map(|probe| probe.join().ok().flatten())
            .collect::<Vec<_>>()
    });
    installed.sort_by_key(|java| std::cmp::Reverse(java.version));
    installed
}

fn java_binaries(root: &Path) -> impl Iterator<Item = PathBuf> {
    WalkDir::new(root)
        .max_depth(5)
        .follow_root_links(false)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry.file_name() == JAVA && entry.path().parent().is_some_and(|p| p.ends_with("bin"))
        })
        .map(walkdir::DirEntry::into_path)
        .filter(|path| path.is_file())
}

pub(super) fn java_home(bin: &Path) -> Option<PathBuf> {
    #[cfg(unix)]
    let resolved = bin.canonicalize().ok();
    #[cfg(unix)]
    let bin = resolved.as_deref().unwrap_or(bin);
    if !bin.is_absolute() {
        return None;
    }
    let directory = bin.parent()?;
    directory
        .ends_with("bin")
        .then(|| directory.parent().map(Path::to_owned))
        .flatten()
}

fn compatible(installed: u32, required: u32) -> bool {
    match required {
        8 | 16 => installed == required,
        // Paper builds for Minecraft 1.12 to 1.16 refuse to start on Java 17 or later.
        11 => (11..=16).contains(&installed),
        _ => installed >= required,
    }
}

/// A JDK is about 200 MB; the limit only stops a broken download from filling the disk.
const MAX_ARCHIVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(super) enum Stage {
    Discovering,
    Downloading,
    Extracting,
}

pub(super) fn install(
    app: &App,
    version: u32,
    mut progress: impl FnMut(Stage, f64, Option<u64>, Option<u64>),
) -> Result<PathBuf> {
    progress(Stage::Discovering, 0.0, None, None);
    let _install = app.runtime.java_install.lock().unwrap();
    if let Some(java) = discover(&app.root)
        .into_iter()
        .filter(|java| compatible(java.version, version))
        .min_by_key(|java| java.version)
    {
        progress(Stage::Discovering, 100.0, None, None);
        return Ok(java.path);
    }
    install_managed(app, version, progress)
        .with_context(|| format!("Failed to install Java {version}"))
}

fn install_managed(
    app: &App,
    version: u32,
    mut progress: impl FnMut(Stage, f64, Option<u64>, Option<u64>),
) -> Result<PathBuf> {
    let platform = match env::consts::OS {
        "windows" => "windows",
        "macos" => "mac",
        "linux" => "linux",
        other => bail!("Adoptium installation is not supported on {other}"),
    };
    let arch = match env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "aarch64",
        "x86" => "x86",
        other => bail!("Adoptium installation is not supported for {other}"),
    };
    let runtimes = app.root.join("runtimes");
    fs::create_dir_all(&runtimes)?;
    let stage = tempfile::tempdir_in(&runtimes)?;
    let archive = stage.path().join(if cfg!(windows) {
        "jdk.zip"
    } else {
        "jdk.tar.gz"
    });
    let contents = stage.path().join("extracted");
    fs::create_dir(&contents)?;
    let (url, checksum) = package(app, version, platform, arch)?;
    progress(Stage::Downloading, 0.0, Some(0), Some(0));
    let response = app
        .http
        .get(url)
        .timeout(Duration::from_secs(600))
        .send()?
        .error_for_status()?;
    util::download_response(response, &archive, MAX_ARCHIVE_BYTES, |bytes, total| {
        let percent = total.filter(|&total| total != 0).map_or(0.0, |total| {
            (100.0 * bytes as f64 / total as f64).min(100.0)
        });
        progress(
            Stage::Downloading,
            percent,
            Some(bytes),
            Some(total.unwrap_or(0)),
        );
    })?;
    verify_digest::<Sha256>(&archive, &checksum, "Java SHA-256")?;
    progress(Stage::Extracting, 0.0, None, None);
    extract(&archive, &contents)?;
    let binary = java_binaries(&contents)
        .next()
        .context("JDK home not found after extraction")?;
    ensure!(
        binary.canonicalize()?.starts_with(contents.canonicalize()?),
        "Unsafe Java binary path"
    );
    ensure!(
        probe(&binary).is_some_and(|actual| compatible(actual, version)),
        "Downloaded Java runtime did not start or has the wrong version"
    );
    let relative = binary.strip_prefix(&contents)?;
    let target = free_runtime_folder(&runtimes, version);
    fs::rename(&contents, &target)?;
    progress(Stage::Extracting, 100.0, None, None);
    Ok(target.join(relative))
}

/// The download address and SHA-256 of the newest release. The direct download endpoint
/// redirects to GitHub, which doesn't send a checksum.
fn package(app: &App, version: u32, platform: &str, arch: &str) -> Result<(String, String)> {
    let releases: Value = app
        .http
        .get(format!(
            "https://api.adoptium.net/v3/assets/latest/{version}/hotspot?architecture={arch}&image_type=jdk&os={platform}&vendor=eclipse"
        ))
        .timeout(Duration::from_secs(30))
        .send()?
        .error_for_status()?
        .json()?;
    parse_package(&releases)
        .with_context(|| format!("Java {version} isn't available for this system"))
}

fn parse_package(releases: &Value) -> Result<(String, String)> {
    let package = &releases[0]["binary"]["package"];
    let text = |key: &str| {
        package[key]
            .as_str()
            .filter(|text| !text.trim().is_empty())
            .with_context(|| format!("The Java release has no {key}"))
    };
    let url = text("link")?;
    https(url)?;
    Ok((url.to_owned(), text("checksum")?.to_owned()))
}

/// An existing folder may belong to a running server whose Java was only too busy to answer
/// the version probe, so it is never replaced.
fn free_runtime_folder(runtimes: &Path, version: u32) -> PathBuf {
    let mut target = runtimes.join(format!("java-{version}"));
    let mut suffix = 2;
    while target.exists() {
        target = runtimes.join(format!("java-{version}-{suffix}"));
        suffix += 1;
    }
    target
}

#[cfg(windows)]
fn extract(archive: &Path, destination: &Path) -> Result<()> {
    use std::{fs::File, io, path::Component};
    let mut zip = zip::ZipArchive::new(File::open(archive)?)?;
    let mut total_size = 0u64;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let path = entry
            .enclosed_name()
            .context("Unsafe Java ZIP entry path")?;
        ensure!(
            path.components().all(
                |c| matches!(c, Component::Normal(name) if !name.to_string_lossy().contains(':'))
            ),
            "Unsafe Java ZIP entry name: {}",
            path.display()
        );
        ensure!(
            entry
                .unix_mode()
                .is_none_or(|mode| mode & 0o170000 != 0o120000),
            "Unexpected symlink in Java ZIP"
        );
        total_size = total_size.saturating_add(entry.size());
        ensure!(
            total_size <= 4 * 1024 * 1024 * 1024,
            "Java archive is too large"
        );
        let target = util::safe_path(
            destination,
            path.to_str().context("Invalid Java ZIP entry name")?,
        )?;
        if entry.is_dir() {
            fs::create_dir_all(target)?;
        } else {
            fs::create_dir_all(target.parent().context("Invalid Java ZIP entry path")?)?;
            io::copy(&mut entry, &mut File::create(target)?)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn extract(archive: &Path, destination: &Path) -> Result<()> {
    use flate2::read::GzDecoder;
    use std::{fs::File, os::unix::fs::symlink, path::Component};
    let mut archive = tar::Archive::new(GzDecoder::new(File::open(archive)?));
    let mut links = Vec::new();
    let mut total_size = 0u64;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?;
        ensure!(
            path.components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir)),
            "Unsafe Java TAR entry path"
        );
        let kind = entry.header().entry_type();
        if kind.is_symlink() {
            let link = entry.link_name()?.context("Missing Java TAR link target")?;
            ensure!(link.is_relative(), "Unsafe Java TAR link target");
            links.push((destination.join(&*path), link.into_owned()));
            continue;
        }
        if kind.is_hard_link() {
            let link = entry
                .link_name()?
                .context("Missing Java TAR hardlink target")?;
            ensure!(
                link.components()
                    .all(|c| matches!(c, Component::Normal(_) | Component::CurDir)),
                "Unsafe Java TAR hardlink target"
            );
        } else {
            ensure!(
                kind.is_file() || kind.is_dir(),
                "Unexpected Java TAR entry type"
            );
        }
        total_size = total_size.saturating_add(entry.size());
        ensure!(
            total_size <= 4 * 1024 * 1024 * 1024,
            "Java archive is too large"
        );
        entry.unpack_in(destination)?;
    }
    let root = destination.canonicalize()?;
    for (path, target) in &links {
        let parent = path.parent().context("Unsafe Java TAR link path")?;
        fs::create_dir_all(parent)?;
        ensure!(
            parent.canonicalize()?.starts_with(&root),
            "Unsafe Java TAR link path"
        );
        symlink(target, path)?;
    }
    for (path, _) in links {
        ensure!(
            path.canonicalize()?.starts_with(&root),
            "Unsafe Java TAR link target"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{compatible, free_runtime_folder, parse_package, parse_version, required};
    use serde_json::json;

    #[test]
    fn java_downloads_need_a_checksum_and_https() {
        let release = |link: &str, checksum: &str| json!([{"binary": {"package": {"link": link, "checksum": checksum}}}]);
        assert_eq!(
            parse_package(&release("https://example.com/jdk.zip", "abc")).unwrap(),
            ("https://example.com/jdk.zip".into(), "abc".into())
        );
        assert!(parse_package(&release("https://example.com/jdk.zip", "")).is_err());
        assert!(parse_package(&release("http://example.com/jdk.zip", "abc")).is_err());
        assert!(parse_package(&json!([])).is_err());
    }

    #[test]
    fn a_new_runtime_never_replaces_an_existing_one() {
        let runtimes = tempfile::tempdir().unwrap();
        let first = free_runtime_folder(runtimes.path(), 21);
        assert!(first.ends_with("java-21"));
        std::fs::create_dir(&first).unwrap();
        assert!(free_runtime_folder(runtimes.path(), 21).ends_with("java-21-2"));
        assert!(first.is_dir());
    }

    #[test]
    fn minecraft_java_boundaries_and_pre_releases() {
        for (minecraft, plugin_server, java) in [
            ("1.11.2", true, 8),
            ("1.12", true, 11),
            ("1.16.4", true, 11),
            ("1.16.5", true, 16),
            ("1.16.5", false, 8),
            ("1.17", false, 17),
            ("1.20.4", true, 21),
            ("1.20.4", false, 17),
            ("1.20.5-pre2", false, 21),
            ("1.21", true, 21),
            ("26.1.1", false, 25),
            ("26.2-rc1", true, 25),
            ("25w40a", false, 8),
            ("2.0", false, 8),
        ] {
            assert_eq!(required(minecraft, plugin_server), java, "{minecraft}");
        }
    }

    #[test]
    fn detects_legacy_and_modern_java_with_wrapper_output() {
        assert_eq!(parse_version("java version \"1.8.0_202\""), Some(8));
        assert_eq!(
            parse_version(
                "Picked up JAVA_TOOL_OPTIONS: -Xmx1G\nopenjdk version \"21.0.2\" 2024-01-16"
            ),
            Some(21)
        );
        assert_eq!(parse_version("No Java runtime present"), None);
        assert!(!compatible(21, 8));
        assert!(compatible(16, 16));
        assert!(!compatible(17, 16));
        assert!(compatible(21, 17));
        assert!(compatible(16, 11));
        assert!(!compatible(17, 11));
        assert!(!compatible(17, 21));
    }
}
