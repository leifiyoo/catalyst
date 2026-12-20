//! Server icons: the picture Minecraft shows in its server list (`server-icon.png`,
//! 64×64 in the server folder) doubles as the server's icon in Catalyst.
//!
//! The desktop shows a copy from the data folder whose name carries a revision, so a
//! changed icon gets a new path and never comes from an image cache.

use std::{fs, path::Path};

use anyhow::{Context, Result};
use image::{ImageFormat, imageops::FilterType};
use serde_json::{Value, json};

use crate::App;

/// Largest picture Catalyst decodes, so a huge or hostile file can't exhaust memory.
const MAX_BYTES: u64 = 20 * 1024 * 1024;

pub(super) fn pick() -> Result<Value> {
    let path = rfd::FileDialog::new()
        .set_title("Choose a server icon")
        .add_filter("Images", &["png", "jpg", "jpeg", "webp", "gif"])
        .pick_file();
    Ok(json!(path))
}

/// Crops the picture to a square, scales it to 64×64 and stores it for Minecraft and
/// for the desktop.
pub(super) fn set(app: &App, id: &str, source: &Path) -> Result<Value> {
    let size = fs::metadata(source)
        .context("Couldn't read that picture")?
        .len();
    anyhow::ensure!(size <= MAX_BYTES, "Pick a picture smaller than 20 MB.");
    let picture = image::ImageReader::open(source)
        .context("Couldn't read that picture")?
        .with_guessed_format()?
        .decode()
        .context("That file isn't a picture Catalyst can read")?
        .resize_to_fill(64, 64, FilterType::Lanczos3);
    let root = app.server_path(id)?;
    picture
        .save_with_format(root.join("server-icon.png"), ImageFormat::Png)
        .context("Couldn't save the icon in the server folder")?;

    let record = app.server(id)?;
    let revision = record["iconRevision"]
        .as_u64()
        .unwrap_or(0)
        .saturating_add(1);
    let folder = app.root.join("icons");
    fs::create_dir_all(&folder)?;
    remove_copies(&folder, id);
    let copy = folder.join(format!("{id}-{revision}.png"));
    picture.save_with_format(&copy, ImageFormat::Png)?;
    app.patch_server(id, json!({"iconRevision": revision, "iconPath": copy}))
}

/// Goes back to the generated letter tile and removes the Minecraft server icon.
pub(super) fn clear(app: &App, id: &str) -> Result<Value> {
    let root = app.server_path(id)?;
    let minecraft = root.join("server-icon.png");
    if minecraft.exists() {
        fs::remove_file(minecraft)?;
    }
    remove_copies(&app.root.join("icons"), id);
    app.patch_server(id, json!({"iconPath": Value::Null}))
}

fn remove_copies(folder: &Path, id: &str) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    let prefix = format!("{id}-");
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(&prefix) && name.ends_with(".png"))
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}
