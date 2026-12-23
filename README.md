<img src="resources/icon.png" width="96" height="96" alt="Catalyst logo">

# Catalyst

[![Release](https://img.shields.io/github/v/release/leifiyoo/catalyst?style=flat&colorA=000000&colorB=000000)](https://github.com/leifiyoo/catalyst/releases/latest)
[![License](https://img.shields.io/badge/license-GPL--3.0-000000?style=flat&colorA=000000&colorB=000000)](LICENSE)

Create, run, and manage Minecraft servers locally with a native Rust desktop app for Windows and macOS, or a terminal app for Linux, macOS and Windows.

[Website](https://catalyst.leifiyo.dev) · [Download for Windows](https://catalyst.leifiyo.dev/download?platform=windows) · [Download for macOS](https://catalyst.leifiyo.dev/download?platform=macos) · [All releases](https://github.com/leifiyoo/catalyst/releases/latest)

| Platform | Native desktop | Terminal |
| --- | --- | --- |
| Windows (x64) | [Installer (.exe)](https://catalyst.leifiyo.dev/download?platform=windows) | [ZIP](https://github.com/leifiyoo/catalyst/releases/latest/download/catalyst-win32-x64.zip) |
| macOS (Apple silicon & Intel) | [Universal installer (.dmg)](https://catalyst.leifiyo.dev/download?platform=macos) | [ARM64](https://github.com/leifiyoo/catalyst/releases/latest/download/catalyst-darwin-arm64.tar.gz) · [x64](https://github.com/leifiyoo/catalyst/releases/latest/download/catalyst-darwin-x64.tar.gz) |
| Linux (x64 & ARM64) | — | [x64](https://github.com/leifiyoo/catalyst/releases/latest/download/catalyst-linux-x64.tar.gz) · [ARM64](https://github.com/leifiyoo/catalyst/releases/latest/download/catalyst-linux-arm64.tar.gz) |

## How it works

1. Create a Vanilla, Paper, Fabric, or Purpur server, or import an existing one. Catalyst can download the right Java runtime for each Minecraft version.
2. Start the server, run commands in the live console, and install plugins from Modrinth. Manage settings, the whitelist, and the ban list without leaving the app.
3. Schedule world backups or export a stopped server as a ZIP. Use [CatalystAnalytics](catalyst-plugin/README.md) on Paper or Purpur to track TPS, memory, and player activity. You can share servers through ngrok and turn off automatic sharing for individual servers.

## Install

On Windows, run `Catalyst-Setup-<version>.exe` from [GitHub Releases](https://github.com/leifiyoo/catalyst/releases/latest). Automatic updates are enabled by default and install only while Catalyst is closed. To check now, open **Settings → About → Check for updates**.

On macOS, download `Catalyst-Setup-<version>.dmg` from [GitHub Releases](https://github.com/leifiyoo/catalyst/releases/latest), open the disk image, and double-click **Install Catalyst**. The same file runs on Apple silicon and Intel. The first launch may need **Open Anyway** in **System Settings → Privacy & Security**, because the build is not notarized by Apple. Automatic updates are enabled by default and install only while Catalyst is closed. Settings and servers live in `~/Library/Application Support/Catalyst`.

Upgrading from Electron? Close the old app first. Catalyst reads its existing servers, backups, and settings in place from `%APPDATA%\Catalyst` and still supports server export ZIPs.

## Linux and terminal

`catalyst-tui` is a full-screen terminal app for managing servers, using the live console, editing properties and files, managing the whitelist and bans, backing up worlds, installing Modrinth plugins and mods, viewing analytics, sharing via ngrok, and using the AI assistant. It does not require a desktop session and can be used over SSH. Press `?` for keyboard shortcuts; the mouse wheel scrolls and tabs are clickable.

Install the terminal app with npm:

```shell
npm install -g catalyst-mc
catalyst
```

On Linux or macOS, you can install it without Node.js:

```shell
curl -fsSL https://github.com/leifiyoo/catalyst/releases/latest/download/install.sh | sh
```

Terminal releases also include `catalyst-<platform>.tar.gz` (Windows: `.zip`) and a `SHA256SUMS` file. The Linux builds use static musl and do not need the host's glibc.

On Alpine or another glibc-free Linux distribution, install a Java runtime built for your distribution and compatible with your Minecraft version. Put its `bin` folder on `PATH` or set `JAVA_HOME` to its installation directory before starting Catalyst. The Java runtime Catalyst downloads for Linux requires glibc.

To build it yourself:

```shell
cargo build --locked --release --no-default-features --bin catalyst-tui
./target/release/catalyst-tui
```

It runs on Linux (including WSL), macOS, and Windows. The data folder is `~/.config/catalyst` on Linux; pass `--data-dir <folder>` to use another one. Quit from the app to save worlds and stop managed servers before closing the terminal. On Linux and macOS, hangup and termination signals also initiate graceful shutdown. Run it inside `tmux` or `screen` to keep it open after you disconnect.

Building for Linux needs a C compiler and `pkg-config`. TLS uses rustls, so OpenSSL isn't required. The GPUI desktop app runs on Windows and macOS.

## Development

Install [Rust](https://rustup.rs/). On Windows, install Visual Studio Build Tools with **Desktop development with C++**, the Windows SDK, and CMake. On macOS, install the Xcode command line tools. On Linux, build the terminal app with `--no-default-features`. The repository pins Rust 1.100.1. You don't need Node.js.

```shell
cargo run --locked -- --data-dir scratch-catalyst-data
cargo fmt --all -- --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

The scratch folder keeps development separate from your live servers and settings.

### Build the installer

Install [Bach Installer 0.11.5](https://github.com/usebach/bach-installer/releases/tag/v0.11.5), then run:

```powershell
cargo build --locked --release
New-Item -ItemType Directory -Force dist/native | Out-Null
Copy-Item target/release/catalyst.exe, build/catalyst.bach-managed, LICENSE dist/native/
bach build --strict --platform windows
```

On a Mac:

```shell
cargo build --locked --release
bash scripts/package-macos-app.sh 2.2.0 target/release/catalyst darwin-arm64 dist/macos
bach build --strict --platform macos
```

The [Release workflow](.github/workflows/bach-release.yml) builds and checks the Windows installer, the macOS Bach installer, and all five terminal targets (Linux and macOS x64/arm64, Windows x64) before publishing the installers, update feed and terminal downloads together. It publishes to npm without a stored token once `node npm/setup.mjs` has connected the packages, and skips npm with a warning before that. To build and package 2.1.0 without pushing a release commit or publishing, run `gh workflow run bach-release.yml -f version=2.1.0 -f dry_run=true` on a branch containing the updated workflow.

Draft releases include the npm tarballs as release assets. After publishing the draft on GitHub, run `gh workflow run bach-release.yml -f npm_release_tag=v2.1.0` to publish those packages without rebuilding or pushing a tag. Stable releases use the npm `latest` dist-tag by default. Pass `-f latest=false` for an older release to use `backport`. Prereleases use `next`.

## Community

[Get help](SUPPORT.md) · [Contribute](CONTRIBUTING.md) · [Report a vulnerability](SECURITY.md)

## License

[GNU General Public License v3.0](LICENSE)
