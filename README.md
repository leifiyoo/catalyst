<img src="resources/icon.png" width="96" height="96" alt="Catalyst logo">

# Catalyst

[![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-blue.svg)](LICENSE)
[![Platform: Windows](https://img.shields.io/badge/platform-Windows-111827.svg)](#installation)
[![Rust](https://img.shields.io/badge/built%20with-Rust-000000.svg?logo=rust&logoColor=white)](https://www.rust-lang.org/)

Catalyst is a desktop manager for Minecraft servers. It helps you create, run, configure, back up, and monitor multiple servers from one Windows app.

## Highlights

- Create Vanilla, Paper, Fabric, or Purpur servers; manage existing servers, including imported Forge servers
- Download and select the right Java runtime for each Minecraft version
- Use a built-in live console for server output and commands
- Search and install plugins from Modrinth
- Track TPS, memory, player activity, and events with CatalystAnalytics
- Schedule backups for worlds and server files
- Edit server settings, whitelist, and ban list from the UI
- Share a server through the built-in ngrok integration

## Installation

Download the latest Windows installer from [GitHub Releases](../../releases/latest).
Bach Installer enables automatic updates by default; updates install only while
Catalyst is closed. To check now, go to **Settings → About → Check for updates**.
If you download an update there, close Catalyst normally to install it after the
running servers have saved their worlds. Portable copies link to the release page.

| Platform | Status | Format |
| --- | --- | --- |
| Windows | Supported | `.exe` installer |
| Linux | Planned | Not available yet |

### Upgrading from Electron

Close the old Catalyst app before opening the Rust version. The native app uses the
same Catalyst data folder and reads the existing server registry, server folders,
backups, and integration settings in place. It also reads and writes Catalyst
server export ZIPs. On Windows the default folder is `%APPDATA%\Catalyst`.

## Development

Install [Rust](https://rustup.rs/) and, on Windows, Visual Studio Build Tools
with the Desktop development with C++ workload, Windows SDK, and CMake.
`rust-toolchain.toml` pins Rust 1.100 for GPUI. No Node.js installation is needed.

```shell
cargo run --locked
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

To try the app without opening your current servers or settings, pass a fresh folder:

```shell
cargo run --locked -- --data-dir scratch-catalyst-data
```

### Windows installer

Install [Bach Installer 0.11.5](https://github.com/usebach/bach-installer/releases/tag/v0.11.5)
and stage the Windows release files:

```powershell
cargo build --locked --release
New-Item -ItemType Directory -Force dist/native | Out-Null
Copy-Item target/release/catalyst.exe, build/catalyst.bach-managed dist/native/
bach build --strict
```

Run **Actions → Release → Run workflow** to bump the version and publish
`Catalyst-Setup-<version>.exe` and `latest.json` together. Use `dry_run` to
download the installer and feed as a workflow artifact without publishing.

## CatalystAnalytics

The desktop app ships with `resources/plugins/CatalystAnalytics.jar`. When analytics are enabled for a Paper or Purpur server, Catalyst copies the plugin into the server's `plugins/` directory and keeps it installed on future starts.

The plugin exposes a local REST API for dashboard data such as TPS, memory usage, joins, leaves, play time, chat counts, commands, kills, deaths, and approximate player location. Plugin details live in [catalyst-plugin/README.md](catalyst-plugin/README.md).

## Tech Stack

| Area | Tools |
| --- | --- |
| Desktop UI | GPUI and GPUI Kit |
| Desktop and server management | Rust |
| Server analytics plugin | Java (Paper and Purpur) |
| Windows installer and update feed | [Bach Installer](https://usebach.app) |

## License

Catalyst is licensed under the [GNU General Public License v3.0](LICENSE).
