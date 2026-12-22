#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod desktop;

use anyhow::{Context, Result, bail};
use catalyst::{App, util};
use std::{
    fs,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    path::PathBuf,
};

fn main() -> std::process::ExitCode {
    if let Err(error) = run() {
        eprintln!("Catalyst: {error:#}");
        rfd::MessageDialog::new()
            .set_title("Catalyst couldn't start")
            .set_description(format!("{error:#}"))
            .set_level(rfd::MessageLevel::Error)
            .show();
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
                    "Catalyst {}\nUsage: catalyst [--data-dir <folder>] [--version]",
                    env!("CARGO_PKG_VERSION")
                );
                return Ok(());
            }
            _ => bail!("Unknown argument: {}", arg.to_string_lossy()),
        }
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
    lock.try_lock().context("Catalyst is already using this data folder. Switch to the open window or choose another folder.")?;
    let preferences = app.root().join("desktop.json");
    let settings = util::read_json(&preferences).unwrap_or_else(|_| {
        // The next change saves over the file, so keep one that can't be read.
        if preferences.exists() {
            let _ = fs::copy(&preferences, preferences.with_extension("json.damaged"));
        }
        Default::default()
    });
    // Save the worlds and stop the servers even if the interface crashes.
    let result = catch_unwind(AssertUnwindSafe(|| desktop::launch(app.clone(), settings)));
    app.shutdown();
    result.unwrap_or_else(|panic| resume_unwind(panic))?;
    if let Err(error) = app.apply_queued_update() {
        rfd::MessageDialog::new()
            .set_title("Catalyst couldn't start the update")
            .set_description(error.to_string())
            .set_level(rfd::MessageLevel::Warning)
            .show();
    }
    Ok(())
}
