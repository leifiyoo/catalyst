use crate::{
    assistant::Chat,
    create::Create,
    prefs::Prefs,
    server::{ServerView, Tab},
    ui::{self, ACCENT, BAD, GOOD, Modal},
};
use anyhow::Result;
use catalyst::App;
use ratatui::{
    DefaultTerminal, Frame,
    crossterm::event::{
        self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
        MouseEventKind,
    },
    layout::{Constraint, Layout},
    prelude::*,
    widgets::Paragraph,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

type Job = Box<dyn FnOnce(&mut Tui) + Send>;
#[cfg(test)]
type TestJob = (
    &'static str,
    Value,
    Box<dyn FnOnce(&mut Tui, Result<Value, String>) + Send>,
);

const QUIT_TITLE: &str = "Quit Catalyst";

/// How long quitting lets a list finish its read, change and write steps.
const DRAIN_LIMIT: Duration = Duration::from_secs(5);

/// Counts the jobs that are changing files, so that quitting never cuts one off halfway.
#[derive(Default)]
pub struct Writes {
    active: Mutex<usize>,
    idle: Condvar,
}

struct Write(Arc<Writes>);

impl Writes {
    fn begin(self: &Arc<Self>) -> Write {
        *self.active.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        Write(self.clone())
    }

    pub fn active(&self) -> usize {
        *self.active.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn wait(&self, limit: Duration) {
        let active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        let _ = self
            .idle
            .wait_timeout_while(active, limit, |active| *active > 0);
    }
}

impl Drop for Write {
    fn drop(&mut self) {
        *self.0.active.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        self.0.idle.notify_all();
    }
}

fn changes_files(action: &str) -> bool {
    matches!(
        action,
        "saveServerProperties"
            | "saveWhitelist"
            | "saveBanlist"
            | "updateServerSettings"
            | "acceptEula"
            | "createServerFile"
            | "writeServerFile"
            | "deleteServerFile"
            | "renameServerFile"
            | "copyServerFile"
            | "setServerIcon"
            | "clearServerIcon"
            | "createServer"
            | "deleteServer"
            | "importServer"
            | "exportServer"
            | "createBackup"
            | "deleteBackup"
            | "restoreBackup"
            | "installModrinthProject"
            | "updateModrinthInstall"
            | "removeModrinthInstall"
            | "applyAiAssistantAction"
            | "updateAiAssistantSettings"
            | "configureNgrokAuthtoken"
            | "removeNgrokAuthtoken"
            | "setNgrokEnabled"
            | "installNgrok"
    )
}

/// A panicking job must still answer, or the list it was loading stays busy forever.
fn guarded(work: impl FnOnce() -> Result<Value, String>) -> Result<Value, String> {
    catch_unwind(AssertUnwindSafe(work))
        .unwrap_or_else(|_| Err("Something went wrong inside Catalyst. Try again.".into()))
}

#[derive(Default, PartialEq, Eq)]
enum Refresh {
    #[default]
    Idle,
    Pending,
    Stale,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Home,
    Create,
    Server,
    Assistant,
    Prefs,
}

pub struct Tui {
    pub app: Arc<App>,
    tx: Sender<Job>,
    rx: Receiver<Job>,
    pub view: View,
    pub modal: Option<Modal>,
    waiting: VecDeque<Modal>,
    writes: Arc<Writes>,
    pub quit: bool,
    pub pending: usize,
    pub status: Option<(String, bool, Instant)>,
    pub servers: Vec<Value>,
    pub selected: usize,
    pub create: Create,
    pub server: Option<ServerView>,
    pub chat: Chat,
    pub prefs: Prefs,
    pub system: Value,
    pub lan_ip: String,
    pub frame: usize,
    refreshed: Instant,
    refresh_state: Refresh,
    list_jobs: HashSet<(String, &'static str)>,
    /// The newest running read per server and action.
    loads: HashMap<(String, &'static str), u64>,
    last_load: u64,
    ticked: Instant,
    #[cfg(test)]
    pub test_jobs: Option<std::collections::VecDeque<TestJob>>,
}

fn taken_port(error: &str) -> Option<u16> {
    let rest = error.split("Port ").nth(1)?;
    let (digits, tail) = rest.split_once(' ')?;
    tail.starts_with("is already in use")
        .then(|| digits.parse().ok())?
}

pub fn execute(app: &Arc<App>, action: &str, args: &Value) -> Result<Value, String> {
    let value = app
        .call(action, args)
        .map_err(|error| format!("{error:#}"))?;
    if value["success"].as_bool() == Some(false) {
        return Err(value["error"]
            .as_str()
            .filter(|error| !error.is_empty())
            .unwrap_or("The operation failed")
            .to_owned());
    }
    Ok(value)
}

impl Tui {
    pub fn new(app: Arc<App>, writes: Arc<Writes>) -> Self {
        let mut tui = Self::idle(app);
        tui.writes = writes;
        tui.run("refreshServerStatuses", json!([]), |t, _| t.refresh());
        tui.run("getSystemInfo", json!([]), |t, r| {
            if let Ok(info) = r {
                t.system = info;
            }
        });
        tui.run("getLocalIp", json!([]), |t, r| {
            if let Ok(ip) = r {
                t.lan_ip = ip.as_str().unwrap_or_default().to_owned();
            }
        });
        tui
    }

    pub(crate) fn idle(app: Arc<App>) -> Self {
        let (tx, rx) = channel();
        Self {
            app,
            tx,
            rx,
            view: View::Home,
            modal: None,
            waiting: VecDeque::new(),
            writes: Arc::default(),
            quit: false,
            pending: 0,
            status: None,
            servers: Vec::new(),
            selected: 0,
            create: Create::default(),
            server: None,
            chat: Chat::default(),
            prefs: Prefs::default(),
            system: json!({}),
            lan_ip: String::new(),
            frame: 0,
            refreshed: Instant::now(),
            refresh_state: Refresh::Idle,
            list_jobs: HashSet::new(),
            loads: HashMap::new(),
            last_load: 0,
            ticked: Instant::now(),
            #[cfg(test)]
            test_jobs: Default::default(),
        }
    }

    pub fn run(
        &mut self,
        action: &'static str,
        args: Value,
        done: impl FnOnce(&mut Tui, Result<Value, String>) + Send + 'static,
    ) {
        #[cfg(test)]
        if let Some(jobs) = &mut self.test_jobs {
            jobs.push_back((action, args, Box::new(done)));
            return;
        }
        self.pending += 1;
        let app = self.app.clone();
        let tx = self.tx.clone();
        let write = changes_files(action).then(|| self.writes.begin());
        thread::spawn(move || {
            let result = guarded(|| execute(&app, action, &args));
            drop(write);
            let _ = tx.send(Box::new(move |tui: &mut Tui| {
                tui.pending = tui.pending.saturating_sub(1);
                done(tui, result);
            }));
        });
    }

    pub fn background(&self, work: impl FnOnce(&Arc<App>) + Send + 'static) {
        let app = self.app.clone();
        thread::spawn(move || work(&app));
    }

    /// Opens a dialog that a background job asks for. It waits for an open one, which may
    /// hold text the user is still typing.
    pub fn show(&mut self, modal: Modal) {
        if self.modal.is_some() {
            self.waiting.push_back(modal);
        } else {
            self.modal = Some(modal);
        }
    }

    pub fn notify(&mut self, message: impl Into<String>) {
        self.status = Some((message.into(), false, Instant::now()));
    }

    pub fn fail(&mut self, message: impl Into<String>) {
        let message = message.into();
        if message.chars().count() > 40 || message.contains('\n') {
            self.status = Some(("Error".into(), true, Instant::now()));
            self.show(Modal::text("Error", message));
        } else {
            self.status = Some((message, true, Instant::now()));
        }
    }

    pub fn report(&mut self, result: Result<Value, String>, success: &str) -> bool {
        match result {
            Ok(_) => {
                self.notify(success);
                true
            }
            Err(error) => {
                self.fail(error);
                false
            }
        }
    }

    pub fn refresh(&mut self) {
        if self.refresh_state != Refresh::Idle {
            self.refresh_state = Refresh::Stale;
            return;
        }
        self.refresh_state = Refresh::Pending;
        self.refreshed = Instant::now();
        self.run("getServers", json!([]), |t, r| {
            if std::mem::take(&mut t.refresh_state) == Refresh::Stale {
                t.refresh();
                return;
            }
            if let Ok(Value::Array(servers)) = r {
                t.servers = servers;
                t.selected = t.selected.min(t.servers.len().saturating_sub(1));
                if t.view == View::Server
                    && t.server
                        .as_ref()
                        .is_some_and(|s| t.record(&s.id).is_none() && !s.files.dirty())
                {
                    t.server = None;
                    t.view = View::Home;
                }
            }
        });
    }

    /// Reads something for display. When the same is asked for again before the answer is
    /// there, only the newest answer counts, so an old one can't overwrite it.
    pub fn load(
        &mut self,
        action: &'static str,
        args: Value,
        done: impl FnOnce(&mut Tui, Result<Value, String>) + Send + 'static,
    ) {
        let key = (args[0].as_str().unwrap_or_default().to_owned(), action);
        self.last_load += 1;
        let load = self.last_load;
        self.loads.insert(key.clone(), load);
        self.run(action, args, move |t, result| {
            if t.loads.get(&key) == Some(&load) {
                t.loads.remove(&key);
                done(t, result);
            }
        });
    }

    /// Ignores the answer of a running read that a change has made outdated.
    pub fn forget_load(&mut self, action: &'static str) {
        self.loads.retain(|(_, load), _| *load != action);
    }

    /// Whether a read is still running. Polling waits for it instead of piling up more.
    pub fn loading(&self, id: &str, action: &'static str) -> bool {
        self.loads.contains_key(&(id.to_owned(), action))
    }

    pub fn list_busy(&self, id: &str, list: &'static str) -> bool {
        self.list_jobs.contains(&(id.to_owned(), list))
    }

    pub fn run_list(
        &mut self,
        list: &'static str,
        action: &'static str,
        args: Value,
        done: impl FnOnce(&mut Tui, Result<Value, String>) + Send + 'static,
    ) {
        let id = args[0].as_str().unwrap_or_default().to_owned();
        if self.list_jobs.insert((id.clone(), list)) {
            self.run(action, args, move |t, result| {
                t.list_jobs.remove(&(id, list));
                done(t, result);
            });
        }
    }

    pub fn record(&self, id: &str) -> Option<&Value> {
        self.servers.iter().find(|server| server["id"] == id)
    }

    pub fn running(&self) -> usize {
        self.app.running_count()
    }

    pub fn start_server(&mut self, id: String) {
        let Some(record) = self.record(&id).cloned() else {
            return;
        };
        if record["eulaAccepted"].as_bool() == Some(false) {
            self.modal = Some(Modal::confirm(
                "Minecraft EULA",
                "To run this server you must accept the Minecraft EULA\nhttps://aka.ms/MinecraftEULA\n\nDo you accept?",
                move |t| {
                    t.run("acceptEula", json!([id.clone()]), move |t, r| {
                        if r.is_ok() {
                            t.refresh();
                            t.start_server_now(id);
                        } else if let Err(error) = r {
                            t.fail(error);
                        }
                    });
                },
            ));
        } else {
            self.start_server_now(id);
        }
    }

    fn start_server_now(&mut self, id: String) {
        if self.quit {
            return;
        }
        self.notify("Starting…");
        self.run(
            "startServerWithSharing",
            json!([id.clone()]),
            move |t, r| {
                match r {
                    Ok(value) => match value["tunnelWarning"].as_str() {
                        Some(warning) => t.fail(warning),
                        None => t.notify("Started"),
                    },
                    Err(error) => match taken_port(&error) {
                        Some(port) => t.offer_port(id, port),
                        None => t.fail(error),
                    },
                }
                t.refresh();
            },
        );
    }

    pub(crate) fn offer_port(&mut self, id: String, taken: u16) {
        self.status = None;
        self.show(Modal::input(
            format!("Port {taken} is already in use"),
            "Another server or program uses it. Enter a free port; the server starts right after.",
            taken.saturating_add(1).to_string(),
            move |t, text| {
                let Some(port) = text.parse::<u16>().ok().filter(|p| *p >= 1024) else {
                    return t.fail("Invalid port");
                };
                if t.list_busy(&id, "getServerProperties") {
                    return t.fail("Wait for server.properties to finish loading or saving.");
                }
                t.run_list(
                    "getServerProperties",
                    "getServerProperties",
                    json!([id.clone()]),
                    move |t, r| {
                        let mut lines =
                            match r {
                                Ok(Value::Array(lines)) => lines,
                                Ok(_) => return t.fail(
                                    "Could not read server.properties. The port was not changed.",
                                ),
                                Err(error) => return t.fail(error),
                            };
                        match lines.iter_mut().find(|l| l["key"] == "server-port") {
                            Some(line) => line["value"] = json!(port.to_string()),
                            None => {
                                lines.push(json!({"key": "server-port", "value": port.to_string()}))
                            }
                        }
                        t.run_list(
                            "getServerProperties",
                            "saveServerProperties",
                            json!([id.clone(), lines]),
                            move |t, r| {
                                if let Some(s) = t.server.as_mut().filter(|s| s.id == id) {
                                    if r.is_ok() {
                                        s.port = Some(port);
                                    }
                                    t.props_enter();
                                }
                                match r {
                                    Ok(_) => t.start_server_now(id),
                                    Err(error) => t.fail(error),
                                }
                            },
                        );
                    },
                );
            },
        ));
    }

    pub fn stop_server(&mut self, id: String) {
        self.notify("Stopping…");
        self.run("stopServer", json!([id]), |t, r| {
            if let Err(error) = r {
                t.fail(error);
            } else {
                t.notify("Stopped");
            }
            t.refresh();
        });
    }

    pub fn restart_server(&mut self, id: String) {
        self.notify("Restarting…");
        self.run("restartServer", json!([id]), |t, r| {
            if let Err(error) = r {
                t.fail(error);
            } else {
                t.notify("Restarted");
            }
            t.refresh();
        });
    }

    pub fn request_quit(&mut self) {
        if matches!(&self.modal, Some(Modal::Confirm { title, .. }) if title == QUIT_TITLE) {
            return;
        }
        let running = self.running();
        let dirty = self.server.as_ref().is_some_and(|s| s.files.dirty());
        let lost = self.app.lost_on_quit();
        if dirty || running > 0 || lost.is_some() {
            let mut messages = Vec::new();
            if dirty {
                messages.push("Quitting discards unsaved file edits.".to_owned());
            }
            if let Some(lost) = lost {
                messages.push(format!("Quitting cancels the running {lost}."));
            }
            if running > 0 {
                messages.push(format!(
                    "Quitting stops {running} running server(s) and saves their worlds first."
                ));
            }
            // An open dialog may hold typed text. It comes back when the answer is no.
            if let Some(open) = self.modal.take() {
                self.waiting.push_front(open);
            }
            self.modal = Some(Modal::confirm(QUIT_TITLE, messages.join("\n"), |t| {
                t.quit = true
            }));
        } else {
            self.quit = true;
        }
    }

    pub fn typing(&self) -> bool {
        match self.view {
            View::Create => self.create.typing(),
            View::Server => self.server.as_ref().is_some_and(ServerView::typing),
            View::Assistant => true,
            _ => false,
        }
    }

    pub fn key(&mut self, key: KeyEvent) {
        if ui::ctrl(&key, 'c') {
            self.request_quit();
            return;
        }
        if let Some(modal) = self.modal.take() {
            if let Some(modal) = modal.key(self, key) {
                self.modal = Some(modal);
            } else if self.modal.is_none() {
                self.modal = self.waiting.pop_front();
            }
            return;
        }
        if key.code == KeyCode::Char('?') && !self.typing() {
            self.modal = Some(Modal::text("Help", self.help()));
            return;
        }
        match self.view {
            View::Home => self.home_key(key),
            View::Create => self.create_key(key),
            View::Server => self.server_key(key),
            View::Assistant => self.assistant_key(key),
            View::Prefs => self.prefs_key(key),
        }
    }

    pub(crate) fn paste(&mut self, text: &str) {
        let multiline = if let Some(modal) = &self.modal {
            if !matches!(modal, Modal::Input { .. } | Modal::Select { .. }) {
                return;
            }
            false
        } else {
            if !self.typing() {
                return;
            }
            self.view == View::Server && self.server.as_ref().is_some_and(|s| s.tab == Tab::Files)
        };
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        for ch in text.chars() {
            let code = match ch {
                '\n' if multiline => KeyCode::Enter,
                '\n' | '\t' => KeyCode::Char(' '),
                ch if !ch.is_control() => KeyCode::Char(ch),
                _ => continue,
            };
            self.key(KeyEvent::new(code, KeyModifiers::NONE));
        }
    }

    pub fn mouse(&mut self, mouse: MouseEvent) {
        let up = match mouse.kind {
            MouseEventKind::ScrollUp => true,
            MouseEventKind::ScrollDown => false,
            MouseEventKind::Down(MouseButton::Left) => {
                if self.modal.is_none() && self.view == View::Server {
                    self.server_click(mouse.column, mouse.row);
                }
                return;
            }
            _ => return,
        };
        let code = if up { KeyCode::Up } else { KeyCode::Down };
        let step = KeyEvent::new(code, KeyModifiers::NONE);
        if self.modal.is_some() {
            self.key(step);
            return;
        }
        let handled = match self.view {
            View::Create => true,
            View::Server => self.server_scroll(up),
            View::Assistant => {
                self.chat.scroll_by(up, 3);
                true
            }
            _ => false,
        };
        if !handled {
            self.key(step);
        }
    }

    pub fn tick(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        if self.refresh_state == Refresh::Idle
            && self.refreshed.elapsed() > Duration::from_millis(1500)
        {
            self.refresh();
        }
        if self.ticked.elapsed() > Duration::from_secs(60) {
            self.ticked = Instant::now();
            self.background(|app| app.tick());
        }
        if self.view == View::Create {
            self.create_tick();
        }
        if self.view == View::Server {
            self.server_tick();
        }
    }

    fn title(&self) -> String {
        match self.view {
            View::Home => "Dashboard".into(),
            View::Create => "New server".into(),
            View::Server => {
                let name = self
                    .server
                    .as_ref()
                    .and_then(|s| self.record(&s.id))
                    .map(|r| ui::text(r, "name"))
                    .unwrap_or_default();
                format!("Servers › {name}")
            }
            View::Assistant => "Catalyst AI".into(),
            View::Prefs => "Preferences".into(),
        }
    }

    pub fn draw(&mut self, frame: &mut Frame) {
        let [head, body, foot] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        frame.render_widget(
            ratatui::widgets::Block::new().style(Style::new().bg(ui::BACKGROUND).fg(ui::TEXT)),
            frame.area(),
        );
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    format!(" Catalyst {} ", env!("CARGO_PKG_VERSION")),
                    Style::new()
                        .fg(ui::ON_ACCENT)
                        .bg(ACCENT)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(self.title(), ui::bold()),
            ])),
            head,
        );
        match self.view {
            View::Home => self.home_draw(frame, body),
            View::Create => self.create_draw(frame, body),
            View::Server => self.server_draw(frame, body),
            View::Assistant => self.assistant_draw(frame, body),
            View::Prefs => self.prefs_draw(frame, body),
        }
        let status = self.status.as_ref().filter(|(_, error, at)| {
            at.elapsed() < Duration::from_secs(if *error { 12 } else { 5 })
        });
        let mut footer = Line::raw(" ");
        if let Some((message, error, _)) = status {
            footer.spans.push(Span::styled(
                format!(
                    " {} {} ",
                    if *error { "✗" } else { "✓" },
                    crate::home::truncate(message, 48)
                ),
                Style::new()
                    .fg(ui::BACKGROUND)
                    .bg(if *error { BAD } else { GOOD })
                    .add_modifier(Modifier::BOLD),
            ));
            footer.spans.push(Span::raw("  "));
        }
        footer
            .spans
            .extend(ui::hints(&self.hints()).spans.into_iter().skip(1));
        frame.render_widget(Paragraph::new(footer), foot);
        if let Some(modal) = &self.modal {
            modal.draw(frame);
        }
    }

    fn hints(&self) -> String {
        match self.view {
            View::Home => "↑↓ select · Enter open · n new · i import · s start · x stop · a ask AI · p preferences · ? help · q quit",
            View::Create => "↑↓ field · ←→ change · Enter select/create · Esc cancel",
            View::Server => return self.server_hints(),
            View::Assistant => "Enter send · PgUp/PgDn scroll · ↑↓ actions · Ctrl-A apply action · Esc back",
            View::Prefs => "↑↓ select · Enter change · Esc back",
        }
        .to_owned()
    }

    fn help(&self) -> String {
        let common = "General\n  ?        this help\n  Ctrl-C   quit (asks before discarding edits or stopping servers)\n  Esc      go back / cancel\n  ↑ ↓      move, PgUp/PgDn jump\n\n";
        let page = match self.view {
            View::Home => {
                "Dashboard\n  Enter    open the selected server\n  n        create a new server\n  i        import a server from an exported .zip\n  s / x    start / stop the selected server\n  a        AI assistant\n  p        preferences (ngrok, assistant, Java)\n  q        quit"
            }
            View::Create => {
                "New server\n  Pick a name, framework, Minecraft version and memory,\n  then choose Create. Java and the server jar are downloaded automatically."
            }
            View::Server => {
                "Server\n  Tab / Shift-Tab   switch tab\n  1-9               jump to a tab (outside text fields)\n  Esc               back to the dashboard\n  r                 reload the current tab\n  Each tab lists its own keys in the bottom line."
            }
            View::Assistant => {
                "Assistant\n  Type a question and press Enter.\n  When the assistant proposes changes, select one with ↑↓ and press Ctrl-A to apply it."
            }
            View::Prefs => "Preferences\n  Enter changes the selected setting.",
        };
        format!("{common}{page}")
    }
}

pub fn run(
    app: Arc<App>,
    terminal: &mut DefaultTerminal,
    interrupted: &AtomicBool,
    writes: Arc<Writes>,
) -> Result<()> {
    let mut tui = Tui::new(app, writes);
    let mut quit_since = None;
    // Saving a list reads it, changes it and writes it, so quitting lets those steps finish.
    let mut exiting = |tui: &Tui| {
        interrupted.load(Ordering::Relaxed)
            || tui.quit
                && (tui.list_jobs.is_empty()
                    || quit_since.get_or_insert_with(Instant::now).elapsed() > DRAIN_LIMIT)
    };
    let mut drawn: Option<Instant> = None;
    'ui: while !exiting(&tui) {
        // Between events and results only fading messages and creation progress change.
        if tui.create.busy || drawn.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
            terminal.draw(|frame| tui.draw(frame))?;
            drawn = Some(Instant::now());
        }
        if event::poll(Duration::from_millis(80))? {
            drawn = None;
            loop {
                if exiting(&tui) {
                    break 'ui;
                }
                match event::read()? {
                    Event::Key(key) if key.kind != KeyEventKind::Release => tui.key(key),
                    Event::Mouse(mouse) => tui.mouse(mouse),
                    Event::Paste(text) => tui.paste(&text),
                    _ => {}
                }
                if !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }
        while let Ok(job) = tui.rx.try_recv() {
            if exiting(&tui) {
                break 'ui;
            }
            job(&mut tui);
            drawn = None;
        }
        if exiting(&tui) {
            break;
        }
        tui.tick();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{complete, tui};

    #[test]
    fn quitting_waits_for_file_changes_even_when_a_job_panics() {
        assert!(guarded(|| panic!("broken job")).is_err());
        assert_eq!(guarded(|| Ok(json!(1))), Ok(json!(1)));
        let writes = Arc::new(Writes::default());
        let write = writes.begin();
        let (release, released) = channel::<()>();
        let worker = thread::spawn(move || {
            let _write = write;
            let _ = released.recv();
            panic!("broken job");
        });
        writes.wait(Duration::from_millis(20));
        assert_eq!(writes.active(), 1);
        release.send(()).unwrap();
        writes.wait(Duration::from_secs(5));
        assert_eq!(writes.active(), 0);
        assert!(changes_files("createServer"));
        assert!(worker.join().is_err());
    }

    #[test]
    fn a_background_error_waits_for_the_open_dialog() {
        let (_dir, mut tui) = tui();
        tui.modal = Some(Modal::input("Name", "", "", |t, name| t.notify(name)));
        tui.paste("typed");
        tui.fail("The server could not be started because Java is missing.");
        tui.paste(" text");
        tui.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(tui.status.as_ref().unwrap().0, "typed text");
        assert!(matches!(tui.modal, Some(Modal::Text { .. })));
        tui.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(tui.modal.is_none());
    }

    #[test]
    fn refresh_is_single_flight_and_discards_invalidated_results() {
        let (_dir, mut tui) = tui();
        tui.refresh();
        tui.refreshed -= Duration::from_secs(2);
        tui.tick();
        tui.tick();
        assert_eq!(tui.test_jobs.as_ref().unwrap().len(), 1);
        assert!(tui.refresh_state == Refresh::Pending);
        tui.refresh();
        tui.refresh();
        complete(&mut tui, "getServers", Ok(json!([{"id": "stale"}])));
        assert!(tui.record("test").is_some());
        assert!(tui.record("stale").is_none());
        assert_eq!(tui.test_jobs.as_ref().unwrap().len(), 1);
        complete(&mut tui, "getServers", Ok(json!([{"id": "fresh"}])));
        assert!(tui.record("fresh").is_some());
        assert!(tui.refresh_state == Refresh::Idle);
    }
}
