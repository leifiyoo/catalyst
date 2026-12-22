mod analytics;
mod app;
mod assistant;
mod backups;
mod console;
mod content;
mod create;
mod files;
mod home;
mod players;
mod prefs;
mod props;
mod server;
mod settings;
#[cfg(test)]
mod tests;
mod ui;

use anyhow::{Context, Result, bail};
use catalyst::App;
use ratatui::crossterm::{
    event::{DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture},
    execute,
};
use std::{
    fs,
    io::{IsTerminal, Write},
    panic::{self, AssertUnwindSafe, catch_unwind, resume_unwind},
    path::PathBuf,
    sync::{
        Arc, Once,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

const EXIT_GRACE: Duration = Duration::from_millis(500);
/// A stalled download must not keep a quitting Catalyst open forever.
const WRITE_LIMIT: Duration = Duration::from_secs(5 * 60);

/// Windows ends a process as soon as its handler for a closing console returns, so this
/// one holds on until the servers are stopped.
#[cfg(windows)]
mod console_close {
    use std::{io, sync::OnceLock, thread};

    static CLOSE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(
            handler: Option<unsafe extern "system" fn(u32) -> i32>,
            add: i32,
        ) -> i32;
    }

    unsafe extern "system" fn handle(event: u32) -> i32 {
        // CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT and CTRL_SHUTDOWN_EVENT.
        if !matches!(event, 2 | 5 | 6) {
            return 0;
        }
        if let Some(close) = CLOSE.get() {
            close();
        }
        loop {
            thread::park();
        }
    }

    pub fn install(close: impl Fn() + Send + Sync + 'static) -> io::Result<()> {
        let _ = CLOSE.set(Box::new(close));
        if unsafe { SetConsoleCtrlHandler(Some(handle), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

struct TerminalModes;

impl Drop for TerminalModes {
    fn drop(&mut self) {
        let _ = execute!(std::io::stdout(), DisableBracketedPaste);
        let _ = execute!(std::io::stdout(), DisableMouseCapture);
        // `ratatui::restore` prints a failure, and printing to a terminal that was closed
        // panics. That ended the shutdown before Catalyst could exit.
        let _ = ratatui::try_restore();
    }
}

/// Lets the interface leave on its own first. Reading from a terminal that went away can
/// block forever, so a signal must be able to finish the shutdown without the main thread.
fn finish_shutdown(stopped: &Once, grace: Duration, shutdown: impl FnOnce()) {
    thread::sleep(grace);
    stopped.call_once(shutdown);
    thread::sleep(grace);
}

/// Ratatui's panic hook restores the terminal for a panic on any thread. The interface goes
/// on running when a background job panics, so only its own panics may do that.
fn limit_panic_hook_to_this_thread() {
    let interface = thread::current().id();
    let hook = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        if thread::current().id() == interface {
            hook(info);
        }
    }));
}

fn with_shutdown<T>(work: impl FnOnce() -> T, shutdown: impl FnOnce()) -> T {
    let result = catch_unwind(AssertUnwindSafe(work));
    shutdown();
    result.unwrap_or_else(|panic| resume_unwind(panic))
}

fn main() -> std::process::ExitCode {
    if let Err(error) = run() {
        eprintln!("Catalyst: {error:#}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut data_dir = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--data-dir") => {
                data_dir = Some(PathBuf::from(
                    args.next().context("Provide a folder after --data-dir")?,
                ))
            }
            Some("--version") => {
                println!("Catalyst {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            Some("--help" | "-h") => {
                println!(
                    "Catalyst {} (terminal)\nUsage: catalyst-tui [--data-dir <folder>] [--version]\n\nManage Minecraft servers from any terminal, including over SSH.\nPress ? inside the app for the key reference.",
                    env!("CARGO_PKG_VERSION")
                );
                return Ok(());
            }
            _ => bail!("Unknown argument: {}", arg.to_string_lossy()),
        }
    }
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        bail!("catalyst-tui needs an interactive terminal");
    }
    let app = App::new(match data_dir {
        Some(dir) => dir,
        None => App::default_root()?,
    })?;
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(app.root().join("catalyst.lock"))?;
    lock.try_lock().context("Catalyst is already using this data folder. Close the other Catalyst or choose another folder with --data-dir.")?;
    let interrupted = Arc::new(AtomicBool::new(false));
    let stopped = Arc::new(Once::new());
    let writes = Arc::new(app::Writes::default());
    let shut_down = {
        let (app, writes) = (app.clone(), writes.clone());
        move || {
            app.shutdown();
            writes.wait(WRITE_LIMIT);
        }
    };
    let terminate = {
        let (shut_down, interrupted, stopped) =
            (shut_down.clone(), interrupted.clone(), stopped.clone());
        move || {
            interrupted.store(true, Ordering::Relaxed);
            finish_shutdown(&stopped, EXIT_GRACE, &shut_down);
            drop(TerminalModes);
            std::process::exit(0);
        }
    };
    #[cfg(windows)]
    let close = terminate.clone();
    ctrlc::set_handler(terminate).context("Couldn't install the shutdown handler")?;
    #[cfg(windows)]
    console_close::install(close).context("Couldn't install the console close handler")?;
    with_shutdown(
        || {
            let _modes = TerminalModes;
            let mut terminal = ratatui::try_init()?;
            limit_panic_hook_to_this_thread();
            execute!(std::io::stdout(), EnableMouseCapture)?;
            if let Err(error) = execute!(std::io::stdout(), EnableBracketedPaste)
                && error.kind() != std::io::ErrorKind::Unsupported
            {
                return Err(error.into());
            }
            app::run(app.clone(), &mut terminal, &interrupted, writes.clone())
        },
        || {
            if app.running_count() > 0 {
                // The terminal may already be gone; a failed write must not skip the shutdown.
                let _ = writeln!(
                    std::io::stdout(),
                    "Stopping servers and saving worlds. Large worlds can take a few minutes, so keep this terminal open…"
                );
            }
            if writes.active() > 0 {
                let _ = writeln!(std::io::stdout(), "Finishing file changes…");
            }
            stopped.call_once(&shut_down);
        },
    )
}

#[cfg(test)]
mod shutdown_tests {
    use super::*;
    use std::{cell::Cell, sync::mpsc::channel};

    #[test]
    fn a_signal_finishes_the_shutdown_when_the_interface_hangs() {
        let stopped = Once::new();
        let calls = Cell::new(0);
        finish_shutdown(&stopped, Duration::ZERO, || calls.set(calls.get() + 1));
        assert_eq!(calls.get(), 1);
        finish_shutdown(&stopped, Duration::ZERO, || calls.set(calls.get() + 1));
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn run_boundary_waits_for_shutdown_on_quit_or_signal() {
        for signalled in [false, true] {
            let interrupted = Arc::new(AtomicBool::new(false));
            let signal = interrupted.clone();
            if signalled {
                signal.store(true, Ordering::Relaxed);
            }
            let (started, waiting) = channel();
            let (finish, release) = channel();
            let (done, completed) = channel();
            let worker = thread::spawn(move || {
                with_shutdown(
                    || assert_eq!(interrupted.load(Ordering::Relaxed), signalled),
                    || {
                        started.send(()).unwrap();
                        release.recv().unwrap();
                    },
                );
                done.send(()).unwrap();
            });
            waiting.recv_timeout(Duration::from_secs(5)).unwrap();
            signal.store(true, Ordering::Relaxed);
            assert!(completed.try_recv().is_err());
            finish.send(()).unwrap();
            completed.recv_timeout(Duration::from_secs(5)).unwrap();
            worker.join().unwrap();
        }
    }

    #[test]
    fn foreground_panic_unwinds_terminal_scope_then_shuts_down() {
        struct Guard<'a>(&'a Cell<bool>);
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }
        let restored = Cell::new(false);
        let stopped = Cell::new(false);
        let panic = catch_unwind(AssertUnwindSafe(|| {
            with_shutdown(
                || {
                    let _modes = Guard(&restored);
                    panic!("foreground draw failed");
                },
                || {
                    assert!(restored.get());
                    stopped.set(true);
                },
            );
        }));
        assert!(panic.is_err());
        assert!(stopped.get());
    }
}
