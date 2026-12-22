use crate::{App, util};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::IpAddr,
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct Ngrok {
    installing: AtomicBool,
    configuration: Mutex<()>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    shutting_down: bool,
    next_id: u64,
    tunnels: HashMap<String, Tunnel>,
}

struct Tunnel {
    id: u64,
    child: Child,
    public_url: Option<String>,
    port: u16,
}

const BINARY: &str = if cfg!(windows) { "ngrok.exe" } else { "ngrok" };
/// The ngrok agent is about 30 MB; this only stops a broken download from filling the disk.
const MAX_BINARY_BYTES: u64 = 256 * 1024 * 1024;
const CONFIG_TIMEOUT: Duration = Duration::from_secs(30);
const START_TIMEOUT: Duration = Duration::from_secs(10);

fn binary(app: &App) -> PathBuf {
    app.root.join("ngrok").join(BINARY)
}
fn config(app: &App) -> PathBuf {
    app.root.join("ngrok/config/ngrok.yml")
}
fn settings(app: &App) -> PathBuf {
    app.root.join("ngrok_settings.json")
}

fn download_url() -> Result<String> {
    let target = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "windows-amd64",
        ("macos", "x86_64") => "darwin-amd64",
        ("macos", "aarch64") => "darwin-arm64",
        ("linux", "x86_64") => "linux-amd64",
        ("linux", "aarch64") => "linux-arm64",
        (os, arch) => bail!("Unsupported platform/architecture: {os}/{arch}"),
    };
    Ok(format!(
        "https://bin.equinox.io/c/bNyj1mQVY4c/ngrok-v3-stable-{target}.zip"
    ))
}

struct InstallGuard<'a>(&'a AtomicBool);
impl Drop for InstallGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn install(app: &App, publish_progress: bool) -> Result<()> {
    if binary(app).is_file() {
        return Ok(());
    }
    let installing = &app.ngrok.installing;
    ensure!(
        !installing.swap(true, Ordering::AcqRel),
        "Installation already in progress"
    );
    let _guard = InstallGuard(installing);
    if binary(app).is_file() {
        return Ok(());
    }
    let dir = app.root.join("ngrok");
    fs::create_dir_all(dir.join("config"))?;
    let staging = tempfile::tempdir_in(&dir)?;
    let zip_path = staging.path().join("ngrok.zip");
    let response = app.http.get(download_url()?).send()?.error_for_status()?;
    ensure!(
        response.url().scheme() == "https",
        "Ngrok downloads must use HTTPS"
    );
    let mut last = None;
    util::download_response(response, &zip_path, MAX_BINARY_BYTES, |bytes, total| {
        if !publish_progress {
            return;
        }
        if let Some(total) = total.filter(|total| *total > 0) {
            let percent = (100.0 * (bytes as f64 / total as f64))
                .round()
                .clamp(0.0, 100.0) as u64;
            if last != Some(percent) {
                app.publish("ngrokInstallProgress", json!({"percent": percent}));
                last = Some(percent);
            }
        }
    })?;
    let mut archive = zip::ZipArchive::new(fs::File::open(zip_path)?)?;
    let mut entry = archive
        .by_name(BINARY)
        .context("Ngrok archive does not contain its executable")?;
    ensure!(
        entry.is_file() && !entry.is_symlink(),
        "Invalid ngrok executable entry"
    );
    let staged = staging.path().join(BINARY);
    let mut output = fs::File::create(&staged)?;
    let size = io::copy(&mut (&mut entry).take(MAX_BINARY_BYTES + 1), &mut output)?;
    ensure!(size <= MAX_BINARY_BYTES, "The ngrok download is too large");
    drop(output);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))?;
    }
    fs::rename(staged, binary(app))?;
    if publish_progress && last != Some(100) {
        app.publish("ngrokInstallProgress", json!({"percent": 100}));
    }
    Ok(())
}

fn parse_token(contents: &str) -> Option<&str> {
    contents.lines().find_map(|line| {
        let (key, value) = line.trim_start().split_once(':')?;
        if !matches!(key.trim_end(), "auth_token" | "authtoken") {
            return None;
        }
        let token = value.split('#').next()?.trim().trim_matches(['\'', '"']);
        (!token.is_empty() && token.bytes().all(token_byte)).then_some(token)
    })
}

fn token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
}

fn censored(token: &str) -> String {
    if token.len() > 7 {
        format!("****_****_****_{}", &token[token.len() - 7..])
    } else {
        "****".to_owned()
    }
}

fn censored_config(app: &App) -> Option<String> {
    // Only the file tunnels are started with: a token from anywhere else would look
    // configured while sharing fails, and could not be removed here.
    let contents = fs::read_to_string(config(app)).ok()?;
    parse_token(&contents).map(censored)
}

fn has_token(app: &App) -> bool {
    fs::read_to_string(config(app)).is_ok_and(|contents| parse_token(&contents).is_some())
}

fn redact(message: &str, token: &str) -> String {
    message.replace(token, "[redacted]")
}

/// The configuration with its authtoken replaced or added; everything else stays as it is.
fn with_token(contents: &str, token: &str) -> String {
    let key = |line: &str| {
        line.trim_start()
            .split_once(':')
            .map(|(key, value)| (key.trim_end().to_owned(), value.trim().to_owned()))
    };
    let mut lines: Vec<String> = contents.lines().map(str::to_owned).collect();
    let position = |lines: &[String], names: &[&str]| {
        lines
            .iter()
            .position(|line| key(line).is_some_and(|(key, _)| names.contains(&key.as_str())))
    };
    if let Some(index) = position(&lines, &["authtoken", "auth_token"]) {
        let line = &lines[index];
        let indent = &line[..line.len() - line.trim_start().len()];
        lines[index] = format!("{indent}authtoken: {token}");
    } else {
        // Version 3 files keep the token in their "agent" section, older ones at the top level.
        let version = lines
            .iter()
            .filter_map(|line| key(line))
            .find(|(key, _)| key == "version")
            .map(|(_, version)| version);
        if version.is_some_and(|version| version.trim_matches(['\'', '"']).starts_with('3')) {
            let agent = position(&lines, &["agent"]).unwrap_or_else(|| {
                lines.push("agent:".into());
                lines.len() - 1
            });
            let indent = lines
                .get(agent + 1)
                .map(|line| line.len() - line.trim_start().len())
                .filter(|indent| *indent > 0)
                .unwrap_or(4);
            lines.insert(
                agent + 1,
                format!("{}authtoken: {token}", " ".repeat(indent)),
            );
        } else {
            if position(&lines, &["version"]).is_none() {
                lines.insert(0, "version: 2".into());
            }
            lines.push(format!("authtoken: {token}"));
        }
    }
    lines.join("\n") + "\n"
}

/// Writes the token into the configuration itself instead of passing it to
/// `ngrok config add-authtoken`, because every program can read the arguments of another one.
fn configure_at(app: &App, token: &str, path: &Path) -> Result<()> {
    let directory = path.parent().context("No ngrok configuration directory")?;
    fs::create_dir_all(directory)?;
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    // Temporary files are private to this user on Unix, and the mode stays after the rename.
    let mut staged = tempfile::Builder::new()
        .suffix(".yml")
        .tempfile_in(directory)?;
    staged.write_all(with_token(&contents, token).as_bytes())?;
    staged.as_file().sync_all()?;
    let result = util::output(
        util::command(binary(app))
            .args(["config", "check", "--config"])
            .arg(staged.path()),
        CONFIG_TIMEOUT,
    )
    .context("Ngrok could not check the configuration")?;
    if result.status.success() {
        staged.persist(path).map_err(|error| error.error)?;
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&result.stderr);
    let stdout = String::from_utf8_lossy(&result.stdout);
    let details = if stderr.trim().is_empty() {
        stdout.trim()
    } else {
        stderr.trim()
    };
    if details.is_empty() {
        bail!("Ngrok configuration failed: {}", result.status);
    }
    bail!("{}", redact(details, token));
}

fn check_token(app: &App, raw: &str, validate: bool) -> Result<()> {
    let token = raw.trim();
    if validate && token.is_empty() {
        bail!("Authtoken is required");
    }
    if token.is_empty() || !token.bytes().all(token_byte) {
        if validate {
            bail!(
                "Invalid authtoken format. Only alphanumeric characters, underscores and hyphens are allowed."
            );
        }
        bail!("Invalid authtoken format");
    }
    if validate && token.len() < 20 {
        bail!("Authtoken is too short. Please check your token at dashboard.ngrok.com");
    }
    install(app, false).context("Failed to install ngrok")?;
    if !validate {
        let _guard = app.ngrok.configuration.lock().unwrap();
        return configure_at(app, token, &config(app));
    }
    // Like the desktop bridge, this uses ngrok's config command and never opens a public tunnel to validate.
    let dir = tempfile::tempdir_in(app.root.join("ngrok"))?;
    configure_at(app, token, &dir.path().join("ngrok.yml")).map_err(|error| {
        let message = error.to_string().to_ascii_lowercase();
        if [
            "invalid",
            "not found",
            "unauthorized",
            "authentication failed",
        ]
        .iter()
        .any(|term| message.contains(*term))
        {
            anyhow::anyhow!("Invalid authtoken. Please check your token at dashboard.ngrok.com")
        } else if ["network", "connection", "timeout"]
            .iter()
            .any(|term| message.contains(*term))
        {
            anyhow::anyhow!("Network error. Please check your internet connection.")
        } else {
            error
        }
    })
}

fn public_address(line: &str) -> Option<String> {
    let log: Value = serde_json::from_str(line).ok()?;
    let url = reqwest::Url::parse(log["url"].as_str()?).ok()?;
    if url.scheme() != "tcp" || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    Some(format!("{}:{}", url.host()?, url.port()?))
}

fn stop_child(mut child: Child) -> io::Result<()> {
    if child.try_wait()?.is_none()
        && let Err(error) = child.kill()
        && child.try_wait()?.is_none()
    {
        return Err(error);
    }
    child.wait()?;
    Ok(())
}

fn stop(app: &App, server_id: &str, expected: Option<u64>) -> Result<()> {
    let mut state = app.ngrok.state.lock().unwrap();
    if state
        .tunnels
        .get(server_id)
        .is_some_and(|tunnel| expected.is_none_or(|id| id == tunnel.id))
        && let Some(tunnel) = state.tunnels.remove(server_id)
    {
        stop_child(tunnel.child)?;
    }
    Ok(())
}

fn observe_exit(app: &Arc<App>, server_id: String, id: u64) {
    let weak = Arc::downgrade(app);
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_millis(500));
            let Some(app) = weak.upgrade() else {
                break;
            };
            let mut state = app.ngrok.state.lock().unwrap();
            let Some(tunnel) = state.tunnels.get_mut(&server_id).filter(|t| t.id == id) else {
                break;
            };
            if !matches!(tunnel.child.try_wait(), Ok(None)) {
                if let Some(tunnel) = state.tunnels.remove(&server_id) {
                    let _ = stop_child(tunnel.child);
                }
                break;
            }
        }
    });
}

fn enabled(app: &App) -> bool {
    util::read_json(&settings(app)).is_ok_and(|data| data["enabled"].as_bool() == Some(true))
}

pub(crate) fn start_automatic(app: &Arc<App>, server_id: &str) -> Result<()> {
    share_if_enabled(app, server_id, || start(app, server_id).map(|_| ()))
}

fn share_if_enabled(app: &App, server_id: &str, launch: impl FnOnce() -> Result<()>) -> Result<()> {
    if enabled(app) && has_token(app) && app.server(server_id)?["useNgrok"].as_bool() != Some(false)
    {
        launch()?;
    }
    Ok(())
}

fn start(app: &Arc<App>, server_id: &str) -> Result<String> {
    let path = config(app);
    let (id, port, mut output) = {
        let mut state = app.ngrok.state.lock().unwrap();
        ensure!(!state.shutting_down, "Catalyst is shutting down");
        let port = app
            .runtime
            .running_port(server_id)
            .context("Server is not running")?;
        ensure!(port != 0, "Invalid server port.");
        if let Some(tunnel) = state.tunnels.get_mut(server_id) {
            if tunnel.child.try_wait()?.is_none() {
                let address = tunnel
                    .public_url
                    .clone()
                    .context("Tunnel is already starting")?;
                app.publish("ngrokUrlChanged", json!({"serverId": server_id, "publicUrl": address, "port": tunnel.port, "protocol": "tcp"}));
                return Ok(address);
            }
            state.tunnels.remove(server_id);
        }
        ensure!(binary(app).is_file(), "Ngrok is not installed");
        let _guard = app.ngrok.configuration.lock().unwrap();
        if !path.exists() {
            fs::create_dir_all(path.parent().context("No ngrok configuration directory")?)?;
            fs::write(&path, "version: 2\n")?;
        }
        let mut child = util::command(binary(app))
            .args([
                "tcp",
                &port.to_string(),
                "--log=stdout",
                "--log-format=json",
                "--config",
            ])
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let output = child.stdout.take().expect("stdout explicitly piped");
        let id = state.next_id;
        state.next_id += 1;
        state.tunnels.insert(
            server_id.to_owned(),
            Tunnel {
                id,
                child,
                public_url: None,
                port,
            },
        );
        (id, port, BufReader::new(output))
    };
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut tx = Some(tx);
        let mut line = String::new();
        while output.read_line(&mut line).is_ok_and(|n| n != 0) {
            if let Some(address) = tx.as_ref().and_then(|_| public_address(&line))
                && let Some(tx) = tx.take()
            {
                let _ = tx.send(address);
            }
            line.clear();
        }
    });
    let ready = (|| {
        let until = Instant::now() + START_TIMEOUT;
        loop {
            let next = rx.recv_timeout(Duration::from_millis(150));
            let mut state = app.ngrok.state.lock().unwrap();
            let tunnel = state
                .tunnels
                .get_mut(server_id)
                .filter(|tunnel| tunnel.id == id)
                .context("Tunnel start was cancelled")?;
            if tunnel.child.try_wait()?.is_some()
                || matches!(next, Err(mpsc::RecvTimeoutError::Disconnected))
            {
                bail!(
                    "Ngrok exited before opening a tunnel. Check your authtoken and ngrok account."
                );
            }
            if let Ok(address) = next {
                tunnel.public_url = Some(address.clone());
                app.publish("ngrokUrlChanged", json!({"serverId": server_id, "publicUrl": address, "port": port, "protocol": "tcp"}));
                return Ok(address);
            }
            ensure!(
                Instant::now() < until,
                "Failed to get tunnel URL. Ngrok may require authentication."
            );
        }
    })();
    if ready.is_ok() {
        observe_exit(app, server_id.to_owned(), id);
    } else {
        stop(app, server_id, Some(id))?;
    }
    ready
}

fn status(app: &App, server_id: &str) -> Value {
    let mut state = app.ngrok.state.lock().unwrap();
    if state
        .tunnels
        .get_mut(server_id)
        .is_some_and(|tunnel| matches!(tunnel.child.try_wait(), Ok(Some(_))))
    {
        state.tunnels.remove(server_id);
    }
    let address = state
        .tunnels
        .get(server_id)
        .and_then(|tunnel| tunnel.public_url.as_deref());
    let mut status = json!({"installed": binary(app).is_file(), "installing": app.ngrok.installing.load(Ordering::Acquire), "tunnelActive": address.is_some()});
    if let Some(address) = address {
        status["publicUrl"] = json!(address);
    }
    status
}

fn local_ip() -> String {
    let interfaces = if_addrs::get_if_addrs().unwrap_or_default();
    let candidates = interfaces
        .iter()
        .filter(|interface| !interface.is_loopback())
        .filter_map(|interface| match interface.ip() {
            IpAddr::V4(ip) => Some((interface.name.as_str(), ip)),
            _ => None,
        });
    for name in ["Ethernet", "Wi-Fi", "en0", "eth0", "wlan0"] {
        if let Some((_, ip)) = candidates.clone().find(|(candidate, _)| *candidate == name) {
            return ip.to_string();
        }
    }
    candidates
        .into_iter()
        .next()
        .map_or_else(|| "localhost".to_owned(), |(_, ip)| ip.to_string())
}

fn flag(result: Result<()>, key: &str) -> Value {
    match result {
        Ok(()) => json!({(key): true}),
        Err(error) => json!({(key): false, "error": format!("{error:#}")}),
    }
}

pub fn call(app: &Arc<App>, action: &str, args: &Value) -> Result<Value> {
    let payload = match action {
        "installNgrok" => flag(install(app, true), "success"),
        "startNgrok" => {
            let server_id = util::arg(args, 0)?;
            let port = args[1]
                .as_u64()
                .and_then(|p| u16::try_from(p).ok())
                .context("Invalid port number");
            match port.and_then(|_| start(app, server_id)) {
                Ok(address) => json!({"success": true, "publicUrl": address}),
                Err(error) => flag(Err(error), "success"),
            }
        }
        "stopNgrok" => flag(stop(app, util::arg(args, 0)?, None), "success"),
        "getNgrokStatus" => status(app, util::arg(args, 0)?),
        "getLocalIp" => json!(local_ip()),
        "configureNgrokAuthtoken" => flag(
            check_token(app, args[0].as_str().unwrap_or_default(), false),
            "success",
        ),
        "validateNgrokAuthtoken" => flag(
            check_token(app, args[0].as_str().unwrap_or_default(), true),
            "valid",
        ),
        "isNgrokAuthtokenConfigured" => json!(has_token(app)),
        "getNgrokAuthtokenCensored" => json!(censored_config(app)),
        "isNgrokEnabled" => json!(enabled(app)),
        "setNgrokEnabled" => {
            let enabled = args[0]
                .as_bool()
                .context("Ngrok enabled setting must be a boolean")?;
            let _guard = app.ngrok.configuration.lock().unwrap();
            util::write_json(&settings(app), &json!({"enabled": enabled}))?;
            Value::Null
        }
        "removeNgrokAuthtoken" => {
            let _guard = app.ngrok.configuration.lock().unwrap();
            let removed = match fs::remove_file(config(app)) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
                _ => Ok(()),
            };
            flag(removed, "success")
        }
        _ => bail!("Unknown ngrok command: {action}"),
    };
    Ok(payload)
}

pub fn shutdown(app: &Arc<App>) {
    let mut state = app.ngrok.state.lock().unwrap();
    state.shutting_down = true;
    for (_, tunnel) in state.tunnels.drain() {
        let _ = stop_child(tunnel.child);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_sharing_requires_global_settings_and_honors_the_server_opt_out() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let app = App::new(temp.path())?;
        let server = temp.path().join("server");
        fs::create_dir(&server)?;
        app.insert_server(json!({"id": "test", "name": "Test", "serverPath": server, "framework": "Vanilla", "version": "1.21"}))?;
        let mut launches = 0;
        share_if_enabled(&app, "test", || {
            launches += 1;
            Ok(())
        })?;
        util::write_json(&settings(&app), &json!({"enabled": true}))?;
        share_if_enabled(&app, "test", || {
            launches += 1;
            Ok(())
        })?;
        assert_eq!(launches, 0);

        let config = config(&app);
        fs::create_dir_all(config.parent().unwrap())?;
        fs::write(config, "authtoken: fixture_token")?;
        share_if_enabled(&app, "test", || {
            launches += 1;
            Ok(())
        })?;
        assert_eq!(launches, 1);
        app.patch_server("test", json!({"useNgrok": false}))?;
        share_if_enabled(&app, "test", || {
            launches += 1;
            Ok(())
        })?;
        assert_eq!(launches, 1);
        app.patch_server("test", json!({"useNgrok": true}))?;
        share_if_enabled(&app, "test", || {
            launches += 1;
            Ok(())
        })?;
        assert_eq!(launches, 2);
        Ok(())
    }

    #[test]
    fn shows_and_removes_only_the_token_that_tunnels_use() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let app = App::new(temp.path())?;
        let path = config(&app);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(
            temp.path().join("ngrok/ngrok.yml"),
            "authtoken: unused_value_7654321",
        )?;
        assert_eq!(
            call(&app, "getNgrokAuthtokenCensored", &json!([]))?,
            Value::Null
        );
        fs::write(&path, "authtoken: sensitive_value_1234567")?;
        assert_eq!(
            call(&app, "getNgrokAuthtokenCensored", &json!([]))?,
            "****_****_****_1234567"
        );
        for _ in 0..2 {
            assert_eq!(
                call(&app, "removeNgrokAuthtoken", &json!([]))?["success"],
                true
            );
            assert!(!path.exists());
        }
        Ok(())
    }

    #[test]
    fn token_displays_only_the_trailing_suffix_and_never_appears_in_errors() {
        let token = "sensitive_value_1234567";
        let config = format!("# authtoken: ignored\nagent:\n  authtoken: '{token}' # comment\n");
        let parsed = parse_token(&config).unwrap();
        assert_eq!(parsed, token);
        assert_eq!(censored(parsed), "****_****_****_1234567");
        assert_eq!(censored("short"), "****");
        assert_eq!(
            redact(&format!("Token {token} rejected: {token}"), token),
            "Token [redacted] rejected: [redacted]"
        );
        assert_eq!(parse_token("authtoken: # empty\n"), None);
    }

    #[test]
    fn saving_a_token_keeps_the_rest_of_the_configuration() {
        for (before, after) in [
            ("", "version: 2\nauthtoken: new\n"),
            ("version: 2\n", "version: 2\nauthtoken: new\n"),
            (
                "version: 2\nauthtoken: old # mine\nregion: eu\n",
                "version: 2\nauthtoken: new\nregion: eu\n",
            ),
            (
                "version: \"3\"\nagent:\n  authtoken: old\n  region: eu\n",
                "version: \"3\"\nagent:\n  authtoken: new\n  region: eu\n",
            ),
            (
                "version: 3\nagent:\n  region: eu\n",
                "version: 3\nagent:\n  authtoken: new\n  region: eu\n",
            ),
            ("version: 3\n", "version: 3\nagent:\n    authtoken: new\n"),
        ] {
            assert_eq!(with_token(before, "new"), after);
            assert_eq!(parse_token(&with_token(before, "new")), Some("new"));
        }
    }

    #[test]
    fn extracts_only_a_tcp_endpoint_from_its_own_agent_log() {
        assert_eq!(
            public_address(r#"{"msg":"started tunnel","url":"tcp://0.tcp.ngrok.io:19191"}"#)
                .as_deref(),
            Some("0.tcp.ngrok.io:19191")
        );
        assert_eq!(
            public_address(r#"{"msg":"started web service","url":"http://127.0.0.1:4040"}"#),
            None
        );
    }
}
