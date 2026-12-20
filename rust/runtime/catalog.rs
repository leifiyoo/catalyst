use crate::{App, util};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use sha1::{Digest, Sha1};
use sha2::Sha256;
use std::{fs::File, io::Read, path::Path, time::Duration};

const PAPER: &str = "https://fill.papermc.io/v3/projects/paper";
const PURPUR: &str = "https://api.purpurmc.org/v2/purpur";
const VANILLA: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const FABRIC: &str = "https://meta.fabricmc.net/v2";
const USER_AGENT: &str = concat!(
    "Catalyst/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/leifiyoo/catalyst)"
);

const CALENDAR: &[&str] = &["26.4.1", "26.4", "26.3", "26.2", "26.1.2", "26.1.1"];
const LEGACY: &[&str] = &[
    "1.21.11", "1.21.10", "1.21.9", "1.21.8", "1.21.7", "1.21.6", "1.21.5", "1.21.4", "1.21.3",
    "1.21.1", "1.21", "1.20.6", "1.20.5", "1.20.4", "1.20.2", "1.20.1", "1.20", "1.19.4", "1.19.3",
    "1.19.2", "1.19.1", "1.19", "1.18.2", "1.18.1", "1.18", "1.17.1", "1.17", "1.16.5", "1.16.4",
    "1.16.3", "1.16.2", "1.16.1", "1.15.2", "1.15.1", "1.15", "1.14.4", "1.14.3", "1.14.2",
    "1.14.1", "1.14", "1.13.2", "1.13.1", "1.13", "1.12.2", "1.12.1", "1.12", "1.11.2", "1.10.2",
    "1.9.4", "1.8.8", "1.7.10",
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Framework {
    Paper,
    Purpur,
    Vanilla,
    Fabric,
}

impl Framework {
    pub(super) fn parse(value: &str) -> Result<Self> {
        match value {
            "Paper" => Ok(Self::Paper),
            "Purpur" => Ok(Self::Purpur),
            "Vanilla" => Ok(Self::Vanilla),
            "Fabric" => Ok(Self::Fabric),
            _ => bail!("Unsupported framework: {value}"),
        }
    }

    pub(super) fn supports_plugins(self) -> bool {
        matches!(self, Self::Paper | Self::Purpur)
    }

    pub(super) fn list_versions(self, app: &App) -> Vec<String> {
        self.online_versions(app).unwrap_or_else(|_| {
            CALENDAR
                .iter()
                .chain(LEGACY)
                .copied()
                .filter(|&version| {
                    self != Self::Fabric
                        || release_key(version).is_some_and(|key| key >= [1, 14, 0])
                })
                .map(str::to_owned)
                .collect()
        })
    }

    fn online_versions(self, app: &App) -> Result<Vec<String>> {
        let data = metadata(
            app,
            match self {
                Self::Paper => PAPER,
                Self::Purpur => PURPUR,
                Self::Vanilla => VANILLA,
                Self::Fabric => "https://meta.fabricmc.net/v2/versions/game",
            },
        )?;
        let mut versions = match self {
            Self::Paper => data["versions"]
                .as_object()
                .context("Paper versions are missing")?
                .values()
                .filter_map(Value::as_array)
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>(),
            Self::Purpur => array(&data["versions"])?
                .iter()
                .filter_map(Value::as_str)
                .collect(),
            Self::Vanilla => array(&data["versions"])?
                .iter()
                .filter(|item| item["type"].as_str() == Some("release"))
                .filter_map(|item| item["id"].as_str())
                .collect(),
            Self::Fabric => array(&data)?
                .iter()
                .filter(|item| item["stable"].as_bool() == Some(true))
                .filter_map(|item| item["version"].as_str())
                .collect(),
        }
        .into_iter()
        .filter_map(|version| {
            let key = release_key(version)?;
            (key >= [1, 7, 10]).then_some((key, version))
        })
        .collect::<Vec<_>>();
        ensure!(!versions.is_empty(), "No Minecraft releases found");
        versions.sort_unstable_by(|a, b| b.cmp(a));
        versions.dedup();
        Ok(versions
            .into_iter()
            .map(|(_, version)| version.to_owned())
            .collect())
    }

    pub(super) fn resolve(self, app: &App, version: &str) -> Result<Download> {
        let version = path_segment(version)?;
        match self {
            Self::Paper => {
                let data = metadata(app, &format!("{PAPER}/versions/{version}/builds"))?;
                let build = array(&data)?
                    .iter()
                    .filter(|build| build["downloads"]["server:default"]["url"].is_string())
                    .max_by_key(|build| {
                        (
                            build["channel"].as_str() == Some("STABLE"),
                            build["id"].as_u64(),
                        )
                    })
                    .with_context(|| format!("No builds found for Paper {version}"))?;
                let download = &build["downloads"]["server:default"];
                let mut asset = Download::server_jar(text(&download["url"])?.to_owned());
                if let Some(checksum) = download["checksums"]["sha256"].as_str() {
                    asset.checksum = Some(Checksum::Sha256(checksum.to_owned()));
                }
                Ok(asset)
            }
            Self::Purpur => Ok(Download::server_jar(format!(
                "{PURPUR}/{version}/latest/download"
            ))),
            Self::Vanilla => {
                let manifest = metadata(app, VANILLA)?;
                let entry = array(&manifest["versions"])?
                    .iter()
                    .find(|entry| entry["id"].as_str() == Some(version))
                    .with_context(|| format!("Vanilla version {version} not found in manifest"))?;
                let details = metadata(app, text(&entry["url"])?)?;
                let download = &details["downloads"]["server"];
                let url = download["url"].as_str().with_context(|| {
                    format!("No server download available for Vanilla {version}")
                })?;
                let mut asset = Download::server_jar(url.to_owned());
                asset.checksum = Some(Checksum::Sha1(text(&download["sha1"])?.to_owned()));
                Ok(asset)
            }
            Self::Fabric => {
                let (loader, installer) = (
                    fabric_stable(app, "loader")?,
                    fabric_stable(app, "installer")?,
                );
                Ok(Download {
                    url: format!(
                        "{FABRIC}/versions/loader/{version}/{loader}/{installer}/server/jar"
                    ),
                    jar_file: format!(
                        "fabric-server-mc.{version}-loader.{loader}-launcher.{installer}.jar"
                    ),
                    checksum: None,
                })
            }
        }
    }
}

fn path_segment(value: &str) -> Result<&str> {
    ensure!(
        !value.is_empty()
            && value.len() <= 64
            && value != "."
            && value != ".."
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_' | b'+')),
        "Invalid version: {value}"
    );
    Ok(value)
}

fn release_key(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = match parts.next() {
        Some(value) => value.parse().ok()?,
        None => 0,
    };
    parts.next().is_none().then_some([major, minor, patch])
}

fn metadata(app: &App, url: &str) -> Result<Value> {
    https(url)?;
    app.http
        .get(url)
        .header("Accept", "application/json")
        .header("User-Agent", USER_AGENT)
        .timeout(Duration::from_secs(8))
        .send()?
        .error_for_status()?
        .json()
        .with_context(|| format!("Invalid Minecraft metadata from {url}"))
}

fn array(value: &Value) -> Result<&Vec<Value>> {
    value
        .as_array()
        .context("Expected an array in Minecraft metadata")
}

fn text(value: &Value) -> Result<&str> {
    value
        .as_str()
        .context("Expected text in Minecraft metadata")
}

fn fabric_stable(app: &App, component: &str) -> Result<String> {
    let data = metadata(app, &format!("{FABRIC}/versions/{component}"))?;
    let version = array(&data)?
        .iter()
        .find(|item| item["stable"].as_bool() == Some(true))
        .with_context(|| format!("No stable Fabric {component} found"))?;
    Ok(path_segment(text(&version["version"])?)?.to_owned())
}

pub(super) fn https(url: &str) -> Result<()> {
    ensure!(
        reqwest::Url::parse(url)?.scheme() == "https",
        "Downloads must use HTTPS"
    );
    Ok(())
}

pub(super) struct Download {
    url: String,
    pub(super) jar_file: String,
    checksum: Option<Checksum>,
}

impl Download {
    fn server_jar(url: String) -> Self {
        Self {
            url,
            jar_file: "server.jar".into(),
            checksum: None,
        }
    }

    pub(super) fn fetch(
        &self,
        app: &App,
        path: &Path,
        progress: impl FnMut(u64, Option<u64>),
    ) -> Result<()> {
        https(&self.url)?;
        util::download(app, &self.url, path, progress)?;
        if let Some(checksum) = &self.checksum {
            checksum.verify(path)?;
        }
        Ok(())
    }
}

enum Checksum {
    Sha1(String),
    Sha256(String),
}

impl Checksum {
    fn verify(&self, path: &Path) -> Result<()> {
        match self {
            Self::Sha1(expected) => verify_digest::<Sha1>(path, expected, "SHA-1"),
            Self::Sha256(expected) => verify_digest::<Sha256>(path, expected, "SHA-256"),
        }
    }
}

pub(super) fn verify_digest<D: Digest>(path: &Path, expected: &str, name: &str) -> Result<()> {
    let mut file = File::open(path)?;
    let mut digest = D::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    ensure!(
        hex::encode(digest.finalize()).eq_ignore_ascii_case(expected.trim()),
        "Download integrity check failed ({name})"
    );
    Ok(())
}
