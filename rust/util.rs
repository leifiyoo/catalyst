use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    ffi::OsStr,
    fs,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

use crate::App;

pub fn arg(args: &Value, n: usize) -> Result<&str> {
    args.get(n)
        .and_then(Value::as_str)
        .with_context(|| format!("Missing text for argument {}", n + 1))
}

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn read_json(path: &Path) -> Result<Value> {
    let input = io::BufReader::new(fs::File::open(path)?);
    serde_json::from_reader(input).with_context(|| format!("Couldn't read {}", path.display()))
}

pub fn write_json(path: &Path, data: &Value) -> Result<()> {
    let parent = path
        .parent()
        .context("The data file has no parent directory")?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(&mut temp, data)?;
    temp.write_all(b"\n")?;
    temp.as_file().sync_all()?;
    temp.persist(path)
        .map_err(|error| error.error)
        .with_context(|| format!("Couldn't save {}", path.display()))?;
    Ok(())
}

/// Free bytes on the volume that holds `path`. A system without a usable `df` reports no
/// limit, so the check can't block restores there.
#[cfg(unix)]
pub(crate) fn available_space(path: &Path) -> Result<u64> {
    let output = Command::new("df")
        .arg("-Pk")
        .arg(path.canonicalize()?)
        .env("LC_ALL", "C")
        .output();
    Ok(output
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| parse_df(&String::from_utf8_lossy(&output.stdout)))
        .unwrap_or(u64::MAX))
}

/// Reads the "Available" column, the number before the capacity percentage. Device names
/// and mount points may contain spaces.
#[cfg(unix)]
fn parse_df(output: &str) -> Option<u64> {
    let fields: Vec<_> = output.lines().last()?.split_whitespace().collect();
    fields.windows(4).find_map(|columns| {
        columns[3].strip_suffix('%')?.parse::<u64>().ok()?;
        columns[0].parse::<u64>().ok()?;
        columns[1].parse::<u64>().ok()?;
        Some(columns[2].parse::<u64>().ok()?.saturating_mul(1024))
    })
}

#[cfg(windows)]
pub(crate) fn available_space(path: &Path) -> Result<u64> {
    use std::{iter::once, os::windows::ffi::OsStrExt, ptr};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            path: *const u16,
            available: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
    }

    let path: Vec<_> = path
        .canonicalize()?
        .as_os_str()
        .encode_wide()
        .chain(once(0))
        .collect();
    let mut available = 0;
    // Request the bytes available to this user so filesystem quotas are respected.
    if unsafe {
        GetDiskFreeSpaceExW(
            path.as_ptr(),
            &mut available,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error()).context("Could not determine free disk space.");
    }
    Ok(available)
}

/// Restrict paths from the UI and archives to the server tree. The last component may be new.
/// Windows-style separators are accepted on every system for compatibility with existing exports.
pub fn safe_path(root: &Path, relative: &str) -> Result<PathBuf> {
    let relative = relative.replace('\\', "/");
    let mut current = root.to_path_buf();
    for component in Path::new(&relative).components() {
        let Component::Normal(name) = component else {
            ensure!(
                component == Component::CurDir,
                "The path leaves the server folder"
            );
            continue;
        };
        let name_text = name.to_str().context("The filename is not valid Unicode")?;
        ensure!(file_name_is_safe(name_text), "The filename is not allowed");
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    ensure!(
                        metadata.file_attributes() & 0x400 == 0,
                        "Linked server paths are not allowed"
                    );
                }
                ensure!(
                    !metadata.is_symlink(),
                    "Linked server paths are not allowed"
                );
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(current)
}

pub(crate) fn file_name_is_safe(name: &str) -> bool {
    if name.ends_with(['.', ' '])
        || name.contains([':', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(|c| c < ' ')
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "AUX" | "CON" | "NUL" | "PRN" | "CONIN$" | "CONOUT$"
    ) && !stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|number| {
            matches!(
                number,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

/// Reports a problem that nobody is waiting for. A terminal is skipped, because the text would
/// land in the middle of the terminal app, and a closed stderr must not panic like `eprintln!`.
pub fn warn(message: &str) {
    use std::io::{IsTerminal, Write};
    let mut stderr = std::io::stderr();
    if !stderr.is_terminal() {
        let _ = writeln!(stderr, "{message}");
    }
}

pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
}

/// Runs a helper program to its end and collects its output. A program that hangs is stopped
/// after `timeout`, so the action waiting for it can't hang with it.
pub fn output(command: &mut Command, timeout: Duration) -> Result<Output> {
    fn collect(pipe: Option<impl Read + Send + 'static>) -> thread::JoinHandle<Vec<u8>> {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            bytes
        })
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = collect(child.stdout.take());
    let stderr = collect(child.stderr.take());
    let until = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("The program didn't finish in time");
        }
        thread::sleep(Duration::from_millis(25));
    };
    Ok(Output {
        status,
        stdout: stdout.join().unwrap_or_default(),
        stderr: stderr.join().unwrap_or_default(),
    })
}

/// No server jar comes close to this. It only stops a broken download from filling the disk.
const MAX_DOWNLOAD_BYTES: u64 = 1024 * 1024 * 1024;

pub fn download(
    app: &App,
    url: &str,
    dest: &Path,
    progress: impl FnMut(u64, Option<u64>),
) -> Result<()> {
    let url = reqwest::Url::parse(url).context("The download URL is invalid")?;
    ensure!(
        matches!(url.scheme(), "https" | "http"),
        "The download URL isn't a web address"
    );
    let response = app.http.get(url).timeout(Duration::from_secs(900)).send()?;
    download_response(response, dest, MAX_DOWNLOAD_BYTES, progress)
}

pub fn download_response(
    response: reqwest::blocking::Response,
    dest: &Path,
    limit: u64,
    progress: impl FnMut(u64, Option<u64>),
) -> Result<()> {
    let response = response.error_for_status()?;
    let size = response.content_length();
    save_download(response, size, dest, limit, progress)
}

fn save_download(
    mut input: impl Read,
    size: Option<u64>,
    dest: &Path,
    limit: u64,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<()> {
    ensure!(
        size.is_none_or(|size| size <= limit),
        "The download is too large"
    );
    let parent = dest
        .parent()
        .context("The download has no destination folder")?;
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    let mut buffer = vec![0_u8; 64 * 1024];
    let mut written = 0;
    progress(written, size);
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        ensure!(written + read as u64 <= limit, "The download is too large");
        file.write_all(&buffer[..read])?;
        written += read as u64;
        progress(written, size);
    }
    ensure!(
        size.is_none_or(|size| size == written),
        "The download ended before it was complete"
    );
    // Renaming first could leave an empty file behind after a power cut.
    file.as_file().sync_all()?;
    file.persist(dest).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn available_space_reads_the_volume() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let space = available_space(temp.path())?;
        assert!(space > 0 && space < u64::MAX);
        #[cfg(unix)]
        {
            let table = "Filesystem 1024-blocks Used Available Capacity Mounted on\n//nas/my share 1000 400 600 40% /mnt/my share\n";
            assert_eq!(parse_df(table), Some(600 * 1024));
            assert_eq!(parse_df("no numbers here"), None);
        }
        Ok(())
    }

    #[test]
    fn a_hanging_program_is_stopped() -> Result<()> {
        let shell = |script: &str| {
            let (program, flag) = if cfg!(windows) {
                ("cmd", "/c")
            } else {
                ("sh", "-c")
            };
            let mut shell = command(program);
            shell.args([flag, script]);
            shell
        };
        let done = output(&mut shell("echo ready"), Duration::from_secs(30))?;
        assert!(done.status.success());
        assert_eq!(String::from_utf8_lossy(&done.stdout).trim(), "ready");
        let mut hanging = if cfg!(windows) {
            let mut ping = command("ping");
            ping.args(["-n", "60", "127.0.0.1"]);
            ping
        } else {
            let mut sleep = command("sleep");
            sleep.arg("60");
            sleep
        };
        let started = Instant::now();
        assert!(output(&mut hanging, Duration::from_millis(200)).is_err());
        assert!(started.elapsed() < Duration::from_secs(30));
        Ok(())
    }

    #[test]
    fn a_download_past_its_limit_leaves_no_file_behind() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dest = temp.path().join("server.jar");
        let save = |size, limit| save_download(&[7_u8; 100][..], size, &dest, limit, |_, _| {});
        assert!(save(None, 99).is_err());
        assert!(save(Some(100), 99).is_err());
        assert!(save(Some(101), 200).is_err());
        assert_eq!(fs::read_dir(temp.path())?.count(), 0);
        save(Some(100), 100)?;
        assert_eq!(fs::read(&dest)?.len(), 100);
        Ok(())
    }

    #[test]
    fn accepts_nested_paths_but_rejects_traversal_and_device_aliases() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(
            safe_path(folder.path(), "world\\region/r.0.0.mca").unwrap(),
            folder.path().join("world/region/r.0.0.mca")
        );
        for path in [
            "../escape",
            "/etc/passwd",
            "C:/Windows",
            "nested/.. /escape",
            "nested/CON.txt",
            "nested/LPT².txt",
            "world:alternate",
            "\\\\server\\file",
        ] {
            assert!(safe_path(folder.path(), path).is_err(), "{path}");
        }
    }
}
