mod catalog;
mod create;
mod java;
mod parse;

use crate::{App, extras, ngrok, store, util};
use anyhow::{Context, Result, bail, ensure};
use parse::BackupSave;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque, hash_map::Entry},
    io::{BufReader, Read, Write},
    path::Path,
    process::{Child, ChildStdin, Stdio},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

const WORLD_SAVE: &str = "save-all flush";
/// The periodic save leaves out "flush", which stalls the server until every chunk is written.
const PERIODIC_SAVE: &str = "save-all";
const STOP_COMMANDS: &str = "save-all flush\nstop";
const WORLD_SAVE_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// A stopping server counts as hung after this long without any console output. Large worlds
/// need minutes to save, and terminating Java earlier loses or corrupts chunks.
const STOP_TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 120 });
/// A server that keeps logging errors must not block Catalyst from closing forever.
const STOP_LIMIT: Duration = Duration::from_secs(if cfg!(test) { 4 } else { 15 * 60 });
const STATS_INTERVAL: Duration = Duration::from_secs(10);
const MEMORY_INTERVAL: Duration = Duration::from_secs(30);
const BACKUP_SAVE_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_LOG_LINES: usize = 500;
const MAX_QUEUED_COMMANDS: usize = 16;
const MAX_COMMAND_BYTES: usize = 2 * 1024 * 1024;

#[derive(Default)]
pub struct Runtime {
    registry: Mutex<Registry>,
    logs: Mutex<HashMap<String, VecDeque<Value>>>,
    java_install: Mutex<()>,
}

#[derive(Default)]
struct Registry {
    closing: bool,
    processes: HashMap<String, Arc<Instance>>,
    deleting: HashSet<String>,
}

impl Runtime {
    pub fn is_running(&self, id: &str) -> bool {
        self.registry.lock().unwrap().processes.contains_key(id)
    }

    pub fn running_count(&self) -> usize {
        self.registry.lock().unwrap().processes.len()
    }

    pub(crate) fn running_port(&self, id: &str) -> Option<u16> {
        let instance = self.get(id)?;
        let state = instance.state.lock().unwrap();
        (state.phase == Phase::Running).then_some(state.port)
    }

    pub(crate) fn begin_delete(&self, id: &str) -> Result<DeleteGuard<'_>> {
        let mut registry = self.registry.lock().unwrap();
        ensure!(!registry.processes.contains_key(id), "Server is running");
        ensure!(
            registry.deleting.insert(id.to_owned()),
            "Server is already being deleted"
        );
        Ok(DeleteGuard {
            runtime: self,
            id: id.to_owned(),
        })
    }

    fn get(&self, id: &str) -> Option<Arc<Instance>> {
        self.registry.lock().unwrap().processes.get(id).cloned()
    }

    fn reserve(&self, id: &str) -> Result<Arc<Instance>> {
        let mut registry = self.registry.lock().unwrap();
        ensure!(!registry.closing, "Catalyst is shutting down");
        ensure!(!registry.deleting.contains(id), "Server is being deleted");
        match registry.processes.entry(id.to_owned()) {
            Entry::Occupied(_) => bail!("Server is already running"),
            Entry::Vacant(slot) => Ok(slot.insert(Arc::new(Instance::default())).clone()),
        }
    }
}

pub(crate) struct DeleteGuard<'a> {
    runtime: &'a Runtime,
    id: String,
}

impl Drop for DeleteGuard<'_> {
    fn drop(&mut self) {
        self.runtime
            .registry
            .lock()
            .unwrap()
            .deleting
            .remove(&self.id);
    }
}

#[derive(Default)]
struct Instance {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Phase {
    #[default]
    Preparing,
    Running,
    Draining,
    Stopping {
        since: Instant,
        last_output: Instant,
    },
    Finishing,
    Finished,
}

#[derive(Default)]
struct State {
    phase: Phase,
    input: Option<ConsoleInput>,
    port: u16,
    stats: Option<Stats>,
    ready: bool,
    restart_requested: bool,
    tps_disabled: bool,
    tps_continued: bool,
    poll_until: Option<Instant>,
    show_stats_until: Option<Instant>,
    last_memory_report: Option<Instant>,
    backup: BackupSave,
    backup_plain_save: bool,
    readers: u8,
}

impl Phase {
    fn stopping_now() -> Self {
        let now = Instant::now();
        Self::Stopping {
            since: now,
            last_output: now,
        }
    }

    fn stop_timed_out(self, now: Instant) -> bool {
        matches!(self, Self::Stopping { since, last_output }
            if now.duration_since(last_output) >= STOP_TIMEOUT
                || now.duration_since(since) >= STOP_LIMIT)
    }
}

impl State {
    fn send(&self, commands: &str) -> Result<()> {
        let input = self
            .input
            .as_ref()
            .context("Server console is not available")?;
        ensure!(
            commands.len() <= MAX_COMMAND_BYTES,
            "The server command is too long."
        );
        match input.commands.try_send(commands.to_owned()) {
            Ok(()) => Ok(()),
            Err(mpsc::TrySendError::Full(_)) => bail!("The server console queue is full."),
            Err(mpsc::TrySendError::Disconnected(_)) => bail!("The server console is closed."),
        }
    }
}

struct ConsoleInput {
    commands: mpsc::SyncSender<String>,
    stopping: Arc<AtomicBool>,
}

impl ConsoleInput {
    fn new(mut stdin: ChildStdin) -> Self {
        let (commands, pending) = mpsc::sync_channel::<String>(MAX_QUEUED_COMMANDS);
        let stopping = Arc::new(AtomicBool::new(false));
        let stop_requested = Arc::clone(&stopping);
        thread::spawn(move || {
            for command in pending {
                if write_command(&mut stdin, &command).is_err() {
                    return;
                }
            }
            if stop_requested.load(Ordering::Acquire) {
                let _ = write_command(&mut stdin, STOP_COMMANDS);
            }
        });
        Self { commands, stopping }
    }

    fn stop(self) {
        self.stopping.store(true, Ordering::Release);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Stats {
    server_id: String,
    tps: Option<f64>,
    #[serde(rename = "memoryUsedMB")]
    memory_used_mb: Option<u64>,
    #[serde(rename = "memoryMaxMB")]
    memory_max_mb: u64,
    online_players: Vec<String>,
    player_count: usize,
    max_players: u64,
}

impl Stats {
    fn players(&self) -> String {
        format!("{}/{}", self.player_count, self.max_players)
    }
}

pub fn call(app: &Arc<App>, action: &str, args: &Value) -> Result<Value> {
    match action {
        "createServer" => create::call(app, &args[0]),
        "listMinecraftVersions" => Ok(json!(
            catalog::Framework::parse(util::arg(args, 0)?)?.list_versions(app)
        )),
        "discoverJava" => Ok(json!(java::discover(&app.root))),
        "getSystemInfo" => {
            let (total, max) = store::system_memory();
            Ok(json!({"totalMemoryMB": total, "maxRamMB": max}))
        }
        "startServer" => Ok(outcome(start(app, util::arg(args, 0)?, false))),
        "stopServer" => Ok(outcome(stop(app, util::arg(args, 0)?))),
        "restartServer" => Ok(outcome(restart(app, util::arg(args, 0)?, None))),
        "sendCommand" => Ok(outcome(send(app, util::arg(args, 0)?, util::arg(args, 1)?))),
        "getServerLogs" => {
            let id = util::arg(args, 0)?;
            let logs = app.runtime.logs.lock().unwrap();
            Ok(logs.get(id).map_or_else(|| json!([]), |lines| json!(lines)))
        }
        "getServerStats" => {
            let id = util::arg(args, 0)?;
            Ok(app.runtime.get(id).map_or(Value::Null, |instance| {
                json!(instance.state.lock().unwrap().stats)
            }))
        }
        "refreshServerStatuses" => {
            for server in app.servers()? {
                reconcile_offline(app, &server)?;
            }
            Ok(json!({"success": true}))
        }
        _ => bail!("Unknown runtime command: {action}"),
    }
}

fn outcome(result: Result<()>) -> Value {
    match result {
        Ok(()) => json!({"success": true}),
        Err(err) => json!({"success": false, "error": format!("{err:#}")}),
    }
}

pub fn shutdown(app: &Arc<App>) {
    let instances = {
        let mut registry = app.runtime.registry.lock().unwrap();
        registry.closing = true;
        registry
            .processes
            .iter()
            .map(|(id, instance)| (id.clone(), Arc::clone(instance)))
            .collect::<Vec<_>>()
    };
    thread::scope(|scope| {
        for (id, instance) in instances {
            scope.spawn(move || {
                let _ = stop_instance(app, &id, &instance);
            });
        }
    });
}

pub(crate) fn log(app: &App, id: &str, text: &str, kind: &str) {
    let line = json!({"timestamp": util::now(), "text": text, "type": kind});
    let mut logs = app.runtime.logs.lock().unwrap();
    let lines = if let Some(lines) = logs.get_mut(id) {
        lines
    } else {
        logs.entry(id.to_owned()).or_default()
    };
    if lines.len() == MAX_LOG_LINES {
        lines.pop_front();
    }
    app.publish("consoleOutput", json!({"serverId": id, "line": line}));
    lines.push_back(line);
}

/// Drops the console output of a deleted server.
pub(crate) fn forget_logs(app: &App, id: &str) {
    app.runtime.logs.lock().unwrap().remove(id);
}

fn status(
    app: &App,
    id: &str,
    next: &str,
    players: Option<&str>,
    clear_tunnel: bool,
) -> Result<()> {
    let mut patch = json!({"status": next});
    let mut event = json!({"serverId": id, "status": next});
    if let Some(players) = players {
        patch["players"] = json!(players);
    }
    if clear_tunnel {
        patch["ngrokUrl"] = Value::Null;
    }
    let updated = app.patch_server(id, patch)?;
    if players.is_some() {
        event["players"] = updated["players"].clone();
    }
    app.publish("serverStatus", event);
    Ok(())
}

fn stored_capacity(server: &Value) -> u64 {
    server["players"]
        .as_str()
        .and_then(|value| value.rsplit_once('/'))
        .and_then(|(_, max)| max.trim().parse().ok())
        .unwrap_or(20)
}

fn reconcile_offline(app: &App, server: &Value) -> Result<()> {
    let Some(id) = server["id"].as_str() else {
        return Ok(());
    };
    if matches!(
        server["status"].as_str(),
        Some("Starting" | "Online" | "Stopping")
    ) || !server["ngrokUrl"].is_null()
    {
        let registry = app.runtime.registry.lock().unwrap();
        if !registry.processes.contains_key(id) && !registry.deleting.contains(id) {
            status(
                app,
                id,
                "Offline",
                Some(&format!("0/{}", stored_capacity(server))),
                true,
            )?;
        }
    }
    Ok(())
}

fn property(app: &Arc<App>, id: &str, key: &str) -> Option<u64> {
    let properties = app.call("getServerProperties", &json!([id])).ok()?;
    properties
        .as_array()?
        .iter()
        .find(|prop| prop["key"].as_str() == Some(key))?["value"]
        .as_str()?
        .trim()
        .parse()
        .ok()
}

fn publish_stats(app: &App, state: &State) {
    if let Some(stats) = &state.stats {
        app.publish("serverStats", json!(stats));
    }
}

fn start(app: &Arc<App>, id: &str, wait_for_backup: bool) -> Result<()> {
    let _starting = if wait_for_backup {
        app.backups.begin_start_after_backup(id)?
    } else {
        app.backups.begin_start(id)?
    };
    start_reserved(app, id)
}

fn start_reserved(app: &Arc<App>, id: &str) -> Result<()> {
    let instance = app.runtime.reserve(id)?;
    let result = launch(app, id, &instance);
    if let Err(error) = &result {
        let mut state = instance.state.lock().unwrap();
        if state.phase == Phase::Preparing {
            log(
                app,
                id,
                &format!("Could not start server: {error:#}"),
                "stderr",
            );
            remove_instance(app, id, &instance, &mut state);
        }
    }
    result
}

fn launch(app: &Arc<App>, id: &str, instance: &Arc<Instance>) -> Result<()> {
    let record = app.server(id)?;
    ensure!(
        record["eulaAccepted"].as_bool() != Some(false),
        "Accept the Minecraft EULA before starting the server"
    );
    let folder = Path::new(
        record["serverPath"]
            .as_str()
            .context("This server has no folder")?,
    );
    let jar = record["jarFile"]
        .as_str()
        .filter(|name| !name.is_empty())
        .unwrap_or("server.jar");
    ensure!(
        !jar.contains('\\')
            && Path::new(jar).file_name().and_then(|name| name.to_str()) == Some(jar),
        "Invalid server JAR filename"
    );
    ensure!(
        util::safe_path(folder, jar)?.is_file(),
        "Server JAR is missing: {jar}"
    );
    let ram = record["ramMB"]
        .as_f64()
        .context("Invalid server memory allocation")?
        .max(256.0) as u64;
    let max_players = property(app, id, "max-players").unwrap_or_else(|| stored_capacity(&record));
    let plugins = matches!(record["framework"].as_str(), Some("Paper" | "Purpur"));
    let custom_java = record["javaPath"].as_str().filter(|path| !path.is_empty());
    let executable = if let Some(path) = custom_java {
        path.into()
    } else {
        let version = java::required(
            record["version"]
                .as_str()
                .context("Missing Minecraft version")?,
            plugins,
        );
        {
            let state = instance.state.lock().unwrap();
            ensure!(
                state.phase == Phase::Preparing,
                "Server start was cancelled"
            );
            log(
                app,
                id,
                &format!("Checking Java {version} runtime..."),
                "system",
            );
        }
        java::install(app, version, |_, _, _, _| {}).context("Java setup failed")?
    };
    let analytics_enabled = plugins && record["analyticsEnabled"].as_bool() == Some(true);
    let analytics_java = analytics_enabled.then(|| java::probe(&executable));
    let mut state = instance.state.lock().unwrap();
    ensure!(
        state.phase == Phase::Preparing,
        "Server start was cancelled"
    );
    let port = property(app, id, "server-port")
        .and_then(|port| u16::try_from(port).ok())
        .unwrap_or(25565);
    // Minecraft only reports a taken port after a long startup; catch it up front.
    // The desktop recognises this sentence and offers to move the server.
    ensure!(
        std::net::TcpListener::bind(("0.0.0.0", port)).is_ok(),
        "Port {port} is already in use by another server or program."
    );
    let java_source = if custom_java.is_some() {
        "custom Java path"
    } else {
        "Java runtime"
    };
    log(
        app,
        id,
        &format!("Using {java_source}: {}", executable.display()),
        "system",
    );
    if let Some(version) = analytics_java {
        prepare_analytics(app, id, folder, version);
    }
    let mut command = util::command(&executable);
    command
        .args(store::java_args(ram, jar))
        .current_dir(folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(home) = java::java_home(&executable) {
        command.env("JAVA_HOME", home);
    }
    let mut child = command
        .spawn()
        .with_context(|| format!("Could not launch {}", executable.display()))?;
    if let Err(error) = status(app, id, "Starting", None, false) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    log(app, id, "Starting server...", "system");
    state.input = child.stdin.take().map(ConsoleInput::new);
    state.port = port;
    state.phase = Phase::Running;
    state.stats = Some(Stats {
        server_id: id.to_owned(),
        tps: None,
        memory_used_mb: None,
        memory_max_mb: ram,
        online_players: Vec::new(),
        player_count: 0,
        max_players,
    });
    state.readers = 2;
    publish_stats(app, &state);
    let id: Arc<str> = id.into();
    read_output(
        app,
        &id,
        instance,
        child.stdout.take().expect("piped stdout"),
        "stdout",
    );
    read_output(
        app,
        &id,
        instance,
        child.stderr.take().expect("piped stderr"),
        "stderr",
    );
    let app = Arc::clone(app);
    let instance = Arc::clone(instance);
    thread::spawn(move || supervise(&app, &id, &instance, child, plugins));
    Ok(())
}

fn prepare_analytics(app: &App, id: &str, folder: &Path, version: Option<u32>) {
    match version {
        Some(17..) => match extras::install_analytics(folder) {
            Ok(()) => log(app, id, "CatalystAnalytics plugin verified.", "system"),
            Err(error) => log(
                app,
                id,
                &format!("Could not install CatalystAnalytics: {error:#}"),
                "stderr",
            ),
        },
        Some(version) => log(
            app,
            id,
            &format!(
                "Skipped installing CatalystAnalytics because it requires Java 17 or later. This server uses Java {version}."
            ),
            "system",
        ),
        None => log(
            app,
            id,
            "Skipped installing CatalystAnalytics because Catalyst could not verify Java 17 or later.",
            "system",
        ),
    }
}

fn read_output(
    app: &Arc<App>,
    id: &Arc<str>,
    instance: &Arc<Instance>,
    output: impl Read + Send + 'static,
    kind: &'static str,
) {
    let app = Arc::clone(app);
    let id = Arc::clone(id);
    let instance = Arc::clone(instance);
    thread::spawn(move || {
        let _ = parse::console_lines(BufReader::new(output), |raw| {
            let mut state = instance.state.lock().unwrap();
            if !matches!(
                state.phase,
                Phase::Running | Phase::Draining | Phase::Stopping { .. }
            ) {
                return;
            }
            if let Phase::Stopping { last_output, .. } = &mut state.phase {
                *last_output = Instant::now();
            }
            if kind == "stderr" || stdout(&app, &id, &instance, &mut state, raw) {
                log(&app, &id, raw, kind);
            }
        });
        let mut state = instance.state.lock().unwrap();
        state.readers -= 1;
        instance.changed.notify_all();
    });
}

fn stdout(app: &App, id: &str, instance: &Instance, state: &mut State, raw: &str) -> bool {
    if !matches!(state.phase, Phase::Running | Phase::Draining) {
        return true;
    }
    let line = parse::clean(raw);
    let message = parse::message(&line);
    if parse::restarting(message) {
        state.restart_requested = true;
    }
    if state.phase == Phase::Draining {
        return true;
    }
    if parse::stopping(message) {
        state.phase = Phase::Draining;
        if let Err(error) = status(app, id, "Stopping", None, false) {
            log(
                app,
                id,
                &format!("Could not save server status: {error:#}"),
                "stderr",
            );
        }
        instance.changed.notify_all();
        return true;
    }
    let old_backup = state.backup;
    state.backup.observe(message);
    if old_backup == BackupSave::Disabling
        && state.backup == BackupSave::Flushing
        && state.send(WORLD_SAVE).is_err()
    {
        state.backup = BackupSave::Failed;
    }
    if state.backup == BackupSave::Flushing
        && !state.backup_plain_save
        && parse::flush_unsupported(message)
    {
        state.backup_plain_save = true;
        if state.send("save-all").is_err() {
            state.backup = BackupSave::Failed;
        }
    }
    if state.backup != old_backup {
        instance.changed.notify_all();
    }
    let now = Instant::now();
    let continuation = state.tps_continued;
    let tps = parse::tps(message, continuation);
    let stats = state.stats.as_mut().expect("running processes have stats");
    let mut changed = false;
    if let Some(name) = parse::player_join(message) {
        if !stats.online_players.iter().any(|online| online == name) {
            stats.online_players.push(name.to_owned());
            changed = true;
        }
    } else if let Some(name) = parse::player_leave(message)
        && let Some(index) = stats
            .online_players
            .iter()
            .position(|online| online == name)
    {
        stats.online_players.remove(index);
        changed = true;
    }
    let roster_changed = changed;
    stats.player_count = stats.online_players.len();
    if let Some(tps) = tps.filter(|value| value.is_finite()) {
        stats.tps = Some(tps);
        changed = true;
    }
    state.tps_continued = tps.is_none() && parse::tps_header(message);
    let mut capacity_changed = false;
    if let Some(max) = parse::max_players(message) {
        capacity_changed = stats.max_players != max;
        stats.max_players = max;
        changed = true;
    }
    // Keep the registry's "players" in step, so every page shows the live count.
    if state.ready
        && (roster_changed || capacity_changed)
        && let Err(error) = status(app, id, "Online", Some(&stats.players()), false)
    {
        log(
            app,
            id,
            &format!("Could not save server status: {error:#}"),
            "stderr",
        );
    }
    let stats = state.stats.as_mut().expect("running processes have stats");
    if let Some((used, max)) = parse::memory(message) {
        if let Some(used) = used {
            stats.memory_used_mb = Some(used);
        }
        if let Some(max) = max {
            stats.memory_max_mb = max;
        }
        state.last_memory_report = Some(now);
        changed = true;
    }
    if !state.ready && parse::ready(message) {
        state.ready = true;
        if let Err(error) = status(app, id, "Online", Some(&stats.players()), false) {
            log(
                app,
                id,
                &format!("Could not save server status: {error:#}"),
                "stderr",
            );
        }
        changed = true;
    }
    if changed {
        publish_stats(app, state);
    }
    let internal = state.poll_until.is_some_and(|until| now < until)
        && !state.show_stats_until.is_some_and(|until| now < until)
        && parse::internal_stats(message, continuation && tps.is_some());
    if internal && parse::unknown_command(message) {
        state.tps_disabled = true;
    }
    !internal
}

fn supervise(app: &Arc<App>, id: &str, instance: &Instance, mut child: Child, plugins: bool) {
    let mut system = System::new().ok();
    let pid = Pid::from_u32(child.id());
    let mut next_memory = Instant::now();
    let mut next_stats = next_memory + STATS_INTERVAL;
    let mut next_save = next_memory + WORLD_SAVE_INTERVAL;
    let result = loop {
        match child.try_wait() {
            Ok(Some(exit)) => break Ok(exit),
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(error);
            }
        }
        let now = Instant::now();
        let mut state = instance.state.lock().unwrap();
        match state.phase {
            phase if phase.stop_timed_out(now) => {
                log(
                    app,
                    id,
                    "Server did not stop in time; terminating it.",
                    "system",
                );
                let _ = child.kill();
                break child.wait();
            }
            Phase::Running => {
                if now >= next_memory {
                    next_memory = now + MEMORY_INTERVAL;
                    if let Some(system) = &mut system
                        && state
                            .last_memory_report
                            .is_none_or(|last| now.duration_since(last) >= MEMORY_INTERVAL)
                    {
                        system.refresh_processes_specifics(
                            ProcessesToUpdate::Some(&[pid]),
                            true,
                            ProcessRefreshKind::nothing().with_memory(),
                        );
                        if let Some(process) = system.process(pid) {
                            state
                                .stats
                                .as_mut()
                                .expect("running processes have stats")
                                .memory_used_mb = Some((process.memory() + 524_288) / 1_048_576);
                        }
                    }
                }
                if now >= next_save && state.ready && state.backup == BackupSave::Idle {
                    next_save = now + WORLD_SAVE_INTERVAL;
                    let _ = state.send(PERIODIC_SAVE);
                }
                if now >= next_stats {
                    next_stats = now + STATS_INTERVAL;
                    if state.ready && plugins && !state.tps_disabled && state.send("tps").is_ok() {
                        state.poll_until = Some(now + Duration::from_secs(12));
                    }
                    publish_stats(app, &state);
                }
            }
            _ => {}
        }
        let _guard = instance
            .changed
            .wait_timeout(state, Duration::from_millis(200))
            .unwrap();
    };

    let state = instance.state.lock().unwrap();
    let (mut state, _) = instance
        .changed
        .wait_timeout_while(state, Duration::from_millis(500), |s| s.readers != 0)
        .unwrap();
    let max_players = state.stats.as_ref().map_or(20, |stats| stats.max_players);
    state.phase = Phase::Finishing;
    state.input = None;
    instance.changed.notify_all();
    drop(state);
    match result {
        Ok(exit) => log(
            app,
            id,
            &format!(
                "Server process exited with code {}",
                exit.code()
                    .map_or_else(|| "null".into(), |code| code.to_string())
            ),
            "system",
        ),
        Err(error) => log(
            app,
            id,
            &format!("Could not wait for server process: {error}"),
            "stderr",
        ),
    }
    let _ = app.call("stopNgrok", &json!([id]));
    if let Err(error) = status(app, id, "Offline", Some(&format!("0/{max_players}")), true) {
        log(
            app,
            id,
            &format!("Could not save server status: {error:#}"),
            "stderr",
        );
    }
    let mut state = instance.state.lock().unwrap();
    let restart_requested = state.restart_requested;
    remove_instance(app, id, instance, &mut state);
    drop(state);
    if restart_requested {
        log(
            app,
            id,
            "Detected restart command, restarting server...",
            "system",
        );
        match start(app, id, true) {
            Ok(()) => open_tunnel(app, id),
            Err(error) => log(
                app,
                id,
                &format!("Failed to restart server: {error:#}"),
                "stderr",
            ),
        }
    }
}

fn remove_instance(app: &App, id: &str, instance: &Instance, state: &mut State) {
    app.runtime.registry.lock().unwrap().processes.remove(id);
    state.phase = Phase::Finished;
    instance.changed.notify_all();
}

fn stop(app: &Arc<App>, id: &str) -> Result<()> {
    if let Some(instance) = app.runtime.get(id) {
        stop_instance(app, id, &instance)?;
    } else if let Some(record) = app.servers()?.into_iter().find(|record| record["id"] == id) {
        reconcile_offline(app, &record)?;
    }
    Ok(())
}

fn stop_instance(app: &App, id: &str, instance: &Instance) -> Result<()> {
    let mut state = instance.state.lock().unwrap();
    state.restart_requested = false;
    // Stopping flushes the world, so wait until the archive has finished reading it.
    let mut state = instance
        .changed
        .wait_while(state, |s| {
            s.phase == Phase::Running && s.backup != BackupSave::Idle
        })
        .unwrap();
    state.restart_requested = false;
    let status_result = match state.phase {
        Phase::Preparing => {
            remove_instance(app, id, instance, &mut state);
            return Ok(());
        }
        Phase::Running => {
            let result = status(app, id, "Stopping", None, false);
            state.phase = Phase::stopping_now();
            if let Some(input) = state.input.take() {
                input.stop();
            }
            instance.changed.notify_all();
            result
        }
        Phase::Draining => {
            state.phase = Phase::stopping_now();
            instance.changed.notify_all();
            Ok(())
        }
        _ => Ok(()),
    };
    let _guard = instance
        .changed
        .wait_while(state, |s| s.phase != Phase::Finished)
        .unwrap();
    status_result
}

fn restart(app: &Arc<App>, id: &str, issued_command: Option<&str>) -> Result<()> {
    let _starting = app.backups.begin_start(id)?;
    let instance = app.runtime.get(id).context("Server is not running")?;
    {
        let state = instance.state.lock().unwrap();
        ensure!(state.phase == Phase::Running, "Server is not running");
        if let Some(command) = issued_command {
            log(app, id, &format!("> {command}"), "system");
        }
        log(app, id, "Restarting server...", "system");
    }
    stop_instance(app, id, &instance)?;
    start_reserved(app, id)?;
    drop(_starting);
    open_tunnel(app, id);
    Ok(())
}

fn open_tunnel(app: &Arc<App>, id: &str) {
    if let Err(error) = ngrok::start_automatic(app, id) {
        log(
            app,
            id,
            &format!("Could not reopen the public tunnel: {error:#}"),
            "stderr",
        );
    }
}

fn send(app: &Arc<App>, id: &str, command: &str) -> Result<()> {
    let command = command.trim();
    ensure!(
        !command.is_empty() && !command.contains(['\r', '\n', '\0']),
        "Enter one server command"
    );
    if command.eq_ignore_ascii_case("restart") {
        return restart(app, id, Some(command));
    }
    let instance = app.runtime.get(id).context("Server is not running")?;
    let mut state = instance.state.lock().unwrap();
    ensure!(state.phase == Phase::Running, "Server is not running");
    ensure!(
        state.backup == BackupSave::Idle,
        "Wait for the live backup to finish before sending commands"
    );
    state.send(command)?;
    log(app, id, &format!("> {command}"), "system");
    if command.eq_ignore_ascii_case("tps") || command.eq_ignore_ascii_case("memory") {
        state.show_stats_until = Some(Instant::now() + Duration::from_secs(6));
    }
    Ok(())
}

pub(crate) fn flush_for_backup(app: &Arc<App>, id: &str) -> Result<()> {
    let instance = app
        .runtime
        .get(id)
        .context("The server stopped before the backup")?;
    let mut state = instance.state.lock().unwrap();
    ensure!(
        state.phase == Phase::Running && state.ready,
        "Server must be online before creating a live backup"
    );
    ensure!(
        state.backup == BackupSave::Idle,
        "Server is already preparing a backup"
    );
    state.send("save-off")?;
    state.backup = BackupSave::Disabling;
    state.backup_plain_save = false;
    let (state, _) = instance
        .changed
        .wait_timeout_while(state, BACKUP_SAVE_TIMEOUT, |state| {
            state.phase == Phase::Running
                && matches!(state.backup, BackupSave::Disabling | BackupSave::Flushing)
        })
        .unwrap();
    ensure!(
        state.phase == Phase::Running && state.backup == BackupSave::Frozen,
        "Minecraft did not confirm that the world was saved for backup"
    );
    Ok(())
}

pub(crate) fn finish_backup(app: &Arc<App>, id: &str) -> Result<()> {
    let instance = app
        .runtime
        .get(id)
        .context("The server stopped during the backup")?;
    let mut state = instance.state.lock().unwrap();
    if state.backup == BackupSave::Idle {
        return Ok(());
    }
    let result = if state.phase == Phase::Running {
        state
            .send("save-on")
            .context("Could not re-enable server saves")
    } else {
        Err(anyhow::anyhow!("The server stopped during the backup"))
    };
    if result.is_ok() {
        state.backup = BackupSave::Resuming;
        (state, _) = instance
            .changed
            .wait_timeout_while(state, BACKUP_SAVE_TIMEOUT, |state| {
                state.phase == Phase::Running && state.backup == BackupSave::Resuming
            })
            .unwrap();
    }
    let resumed = state.backup == BackupSave::Resumed;
    state.backup = BackupSave::Idle;
    instance.changed.notify_all();
    result?;
    ensure!(
        resumed,
        "Minecraft did not confirm that automatic saves were re-enabled"
    );
    Ok(())
}

fn write_command(mut writer: impl Write, commands: &str) -> std::io::Result<()> {
    writer.write_all(commands.as_bytes())?;
    writer.write_all(b"\n")?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graceful_stop_writes_complete_commands_in_order() {
        let mut stdin = Vec::new();
        write_command(&mut stdin, STOP_COMMANDS).unwrap();
        assert_eq!(stdin, b"save-all flush\nstop\n");
    }

    #[test]
    fn a_stopping_server_is_only_terminated_once_it_goes_silent() {
        let start = Instant::now();
        let stopping = |last_output| Phase::Stopping {
            since: start,
            last_output,
        };
        assert!(!stopping(start).stop_timed_out(start + STOP_TIMEOUT / 2));
        assert!(stopping(start).stop_timed_out(start + STOP_TIMEOUT));
        // Output while saving postpones the deadline, up to the overall limit.
        let saving = stopping(start + STOP_TIMEOUT);
        assert!(!saving.stop_timed_out(start + STOP_TIMEOUT + STOP_TIMEOUT / 2));
        assert!(stopping(start + STOP_LIMIT).stop_timed_out(start + STOP_LIMIT));
        assert!(!Phase::Draining.stop_timed_out(start + STOP_LIMIT * 2));
    }

    #[test]
    fn start_and_delete_reservations_cannot_overlap() {
        let runtime = Runtime::default();
        let deletion = runtime.begin_delete("test").unwrap();
        assert!(runtime.reserve("test").is_err());
        drop(deletion);
        runtime.reserve("test").unwrap();
        assert!(runtime.begin_delete("test").is_err());
        assert!(runtime.reserve("test").is_err());
    }

    #[test]
    fn export_and_start_cannot_overlap_and_the_running_port_is_retained() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let app = App::new(temp.path())?;
        let output = temp.path().join("export.zip");
        let instance = app.runtime.reserve("test")?;
        assert!(
            app.call("exportServer", &json!(["test", output]))
                .unwrap_err()
                .to_string()
                .contains("Stop the server")
        );
        let folder = temp.path().join("server");
        std::fs::create_dir(&folder)?;
        std::fs::write(folder.join("server.properties"), "server-port=25567")?;
        app.insert_server(json!({"id": "test", "name": "Test", "serverPath": folder, "framework": "Vanilla", "version": "1.21"}))?;
        let mut state = instance.state.lock().unwrap();
        state.phase = Phase::Running;
        state.port = 25566;
        drop(state);
        assert_eq!(property(&app, "test", "server-port"), Some(25567));
        assert_eq!(app.runtime.running_port("test"), Some(25566));
        remove_instance(&app, "test", &instance, &mut instance.state.lock().unwrap());
        assert_eq!(app.runtime.running_port("test"), None);

        let _exporting = app.backups.begin_export("test")?;
        let result = app.call("startServer", &json!(["test"]))?;
        assert_eq!(result["error"], "The server is being exported");
        assert!(!output.exists());
        Ok(())
    }

    #[test]
    fn legacy_java_skips_bundled_analytics_installation() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let app = App::new(temp.path())?;
        prepare_analytics(&app, "test", temp.path(), Some(16));
        let logs = app.call("getServerLogs", &json!(["test"]))?;
        let message = logs[0]["text"].as_str().unwrap();
        assert!(message.contains("requires Java 17"));
        assert!(message.contains("uses Java 16"));
        let plugin = temp.path().join("plugins/CatalystAnalytics.jar");
        assert!(!plugin.exists());
        prepare_analytics(&app, "test", temp.path(), Some(17));
        let mut archive = zip::ZipArchive::new(std::fs::File::open(plugin)?)?;
        let mut header = [0; 8];
        archive
            .by_name("dev/catalyst/analytics/CatalystAnalyticsPlugin.class")?
            .read_exact(&mut header)?;
        assert_eq!(u16::from_be_bytes([header[6], header[7]]), 61);
        Ok(())
    }

    #[test]
    fn blocked_console_fixture() {
        if std::env::var_os("CATALYST_TEST_BLOCKED_INPUT").is_some() {
            thread::sleep(STOP_TIMEOUT + Duration::from_secs(10));
        }
    }

    #[test]
    fn shutdown_reaps_a_child_that_never_reads_console_input() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let app = App::new(temp.path())?;
        let folder = temp.path().join("server");
        std::fs::create_dir(&folder)?;
        app.insert_server(json!({"id": "test", "name": "Test", "serverPath": folder, "framework": "Vanilla", "version": "1.21"}))?;
        let instance = app.runtime.reserve("test")?;
        let mut child = util::command(std::env::current_exe()?)
            .args(["--exact", "runtime::tests::blocked_console_fixture"])
            .env("CATALYST_TEST_BLOCKED_INPUT", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let mut state = instance.state.lock().unwrap();
        state.input = child.stdin.take().map(ConsoleInput::new);
        state.phase = Phase::Running;
        state.stats = Some(Stats {
            server_id: "test".into(),
            tps: None,
            memory_used_mb: None,
            memory_max_mb: 1024,
            online_players: Vec::new(),
            player_count: 0,
            max_players: 20,
        });
        let command = "x".repeat(MAX_COMMAND_BYTES);
        state.send(&command)?;
        let mut full = false;
        for _ in 0..=MAX_QUEUED_COMMANDS {
            if let Err(error) = state.send(&command) {
                assert!(error.to_string().contains("queue is full"));
                full = true;
                break;
            }
        }
        assert!(full);
        drop(state);

        let (done, finished) = mpsc::channel();
        let worker = Arc::clone(&app);
        let supervised = Arc::clone(&instance);
        let supervisor =
            thread::spawn(move || supervise(&worker, "test", &supervised, child, false));
        let worker = Arc::clone(&app);
        let shutdown = thread::spawn(move || {
            worker.shutdown();
            let _ = done.send(());
        });
        finished.recv_timeout(STOP_TIMEOUT + Duration::from_secs(5))?;
        shutdown.join().unwrap();
        supervisor.join().unwrap();
        assert!(!app.runtime.is_running("test"));
        let logs = app.call("getServerLogs", &json!(["test"]))?;
        assert!(logs.as_array().unwrap().iter().any(|line| {
            line["text"]
                .as_str()
                .is_some_and(|text| text.contains("terminating it"))
        }));
        Ok(())
    }
}
