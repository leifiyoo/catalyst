use crate::util;
use anyhow::{Context, Result, ensure};
use semver::Version;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::PathBuf, process::Stdio, sync::Mutex, time::Duration};

const RELEASES: &str = "https://github.com/leifiyoo/catalyst/releases";
const FEED: &str = "https://github.com/leifiyoo/catalyst/releases/latest/download/latest.json";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const UPDATE_AVAILABLE: i32 = 10;
const CHECK_TIMEOUT: Duration = Duration::from_secs(60);
/// The installer is small, but a slow connection may still need a while.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);

#[derive(Default)]
pub(super) struct Updates {
    queued: Mutex<Option<PathBuf>>,
}

impl Updates {
    pub(super) fn check(&self, http: &reqwest::blocking::Client) -> Result<Value> {
        if let Some(helper) = bach_helper() {
            let output = util::output(
                util::command(helper).args(["--check-update", "--json"]),
                CHECK_TIMEOUT,
            )
            .context("Couldn't run Bach's update check")?;
            return installed_metadata(output.status.code(), &output.stdout);
        }
        // Portable copies and older installers can still find the published setup file.
        let feed = http
            .get(FEED)
            .timeout(Duration::from_secs(15))
            .send()?
            .error_for_status()?
            .json()?;
        feed_metadata(feed, CURRENT)
    }

    pub(super) fn queue(&self) -> Result<Value> {
        let helper = bach_helper().context("Install Catalyst with Bach to update from the app")?;
        let output = util::output(
            util::command(&helper).arg("--download-update"),
            DOWNLOAD_TIMEOUT,
        )
        .context("Couldn't run Bach's update download")?;
        match output.status.code() {
            Some(UPDATE_AVAILABLE) => {
                *self.queued.lock().unwrap_or_else(|e| e.into_inner()) = Some(helper);
                Ok(json!({ "ready": true }))
            }
            Some(0) => Ok(json!({ "ready": false })),
            _ => anyhow::bail!("Bach couldn't download the Catalyst update"),
        }
    }

    pub(super) fn apply_queued(&self) -> Result<()> {
        let helper = self.queued.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(helper) = helper {
            // Wait for this executable to unlock, after Catalyst has saved its worlds.
            util::command(helper)
                .arg("--apply-update")
                .arg("--wait-for")
                .arg(std::process::id().to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .context("Open Catalyst and download the update again.")?;
        }
        Ok(())
    }
}

fn bach_helper() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?;
        // Older NSIS installs also have an uninstall.exe, but don't support Bach commands.
        if dir.join("catalyst.bach-managed").is_file() {
            let helper = dir.join("uninstall.exe");
            return helper.is_file().then_some(helper);
        }
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")?;
        let helper = PathBuf::from(home).join(
            "Library/Application Support/Bach/uninstallers/Catalyst/Uninstall Catalyst.app/Contents/MacOS/bach-setup",
        );
        if helper.is_file() {
            return Some(helper);
        }
    }
    None
}

#[derive(Deserialize)]
struct InstalledUpdate {
    current: VersionText,
    latest: VersionText,
    available: bool,
    notes: Option<String>,
}

#[derive(Deserialize)]
struct FeedUpdate {
    version: VersionText,
    notes: Option<String>,
}

// Validate versions before using them as URL path segments.
#[derive(Deserialize)]
#[serde(try_from = "String")]
struct VersionText(Version);

impl TryFrom<String> for VersionText {
    type Error = semver::Error;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Version::parse(text.strip_prefix('v').unwrap_or(&text)).map(Self)
    }
}

fn installed_metadata(status: Option<i32>, stdout: &[u8]) -> Result<Value> {
    ensure!(
        matches!(status, Some(0 | UPDATE_AVAILABLE)),
        "Bach couldn't check for Catalyst updates"
    );
    let update: InstalledUpdate = serde_json::from_slice(stdout)?;
    ensure!(
        update.available == (status == Some(UPDATE_AVAILABLE)),
        "Bach returned an inconsistent update result"
    );
    Ok(metadata(
        &update.latest.0,
        &update.current.0,
        update.available,
        true,
        update.notes,
    ))
}

fn feed_metadata(feed: FeedUpdate, current: &str) -> Result<Value> {
    let current = Version::parse(current)?;
    let latest = feed.version.0;
    Ok(metadata(
        &latest,
        &current,
        latest.cmp_precedence(&current).is_gt(),
        false,
        feed.notes,
    ))
}

fn metadata(
    latest: &Version,
    current: &Version,
    available: bool,
    managed: bool,
    notes: Option<String>,
) -> Value {
    json!({
        "updateAvailable": available,
        "latestVersion": latest.to_string(),
        "currentVersion": current.to_string(),
        "releaseUrl": format!("{RELEASES}/tag/v{latest}"),
        "releaseNotes": notes,
        "managed": managed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_feed_handles_portable_and_prerelease_versions() -> Result<()> {
        let feed =
            || serde_json::from_value(json!({"version": "1.3.0", "notes": "Faster startup"}));
        let update = feed_metadata(feed()?, "1.3.0-rc.1")?;
        assert_eq!(update["updateAvailable"], true);
        assert_eq!(update["managed"], false);
        assert_eq!(update["releaseNotes"], "Faster startup");
        assert_eq!(update["releaseUrl"], format!("{RELEASES}/tag/v1.3.0"));
        for version in ["1.3.0", "1.3.0+build.2", "1.4.0"] {
            assert_eq!(feed_metadata(feed()?, version)?["updateAvailable"], false);
        }
        assert!(
            serde_json::from_value::<FeedUpdate>(json!({"version": "1.3.0/../other"})).is_err()
        );
        Ok(())
    }

    #[test]
    fn installed_check_honors_bachs_offer_and_reports_failure() -> Result<()> {
        let offer = br#"{"current":"1.2.2","latest":"1.3.0","available":true}"#;
        let rollout = br#"{"current":"1.2.2","latest":"1.3.0","available":false}"#;
        assert_eq!(installed_metadata(Some(10), offer)?["managed"], true);
        assert_eq!(
            installed_metadata(Some(0), rollout)?["updateAvailable"],
            false
        );
        assert!(installed_metadata(Some(0), offer).is_err());
        assert!(installed_metadata(Some(1), b"").is_err());
        Ok(())
    }
}
