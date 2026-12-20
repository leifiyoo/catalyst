<img src="resources/icon.png" width="96" height="96" alt="Catalyst logo">

# Catalyst

[![Release](https://img.shields.io/github/v/release/leifiyoo/catalyst?style=flat&colorA=000000&colorB=000000)](https://github.com/leifiyoo/catalyst/releases/latest)
[![License](https://img.shields.io/badge/license-GPL--3.0-000000?style=flat&colorA=000000&colorB=000000)](LICENSE)

Create, run, and manage Minecraft servers from one Windows desktop app.

[Download for Windows](https://github.com/leifiyoo/catalyst/releases/latest)

## How it works

1. Create a Vanilla, Paper, Fabric, or Purpur server, or import an existing one. Catalyst can download the right Java runtime for each Minecraft version.
2. Start the server, run commands in the live console, and install plugins from Modrinth. Manage settings, the whitelist, and the ban list without leaving the app.
3. Schedule world backups or export a server as a ZIP. Use [CatalystAnalytics](catalyst-plugin/README.md) on Paper or Purpur to track TPS, memory, and player activity, or share your server through ngrok.

## Install

Run `Catalyst-Setup-<version>.exe` from [GitHub Releases](https://github.com/leifiyoo/catalyst/releases/latest). Automatic updates are enabled by default and install only while Catalyst is closed. To check now, open **Settings → About → Check for updates**.

Upgrading from Electron? Close the old app first. Catalyst reads its existing servers, backups, and settings in place from `%APPDATA%\Catalyst` and still supports server export ZIPs.

## Development

Install [Rust](https://rustup.rs/) and Visual Studio Build Tools with **Desktop development with C++**, the Windows SDK, and CMake. The repository pins Rust 1.100.1. You don't need Node.js.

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
Copy-Item target/release/catalyst.exe, build/catalyst.bach-managed dist/native/
bach build --strict
```

The [Release workflow](.github/workflows/bach-release.yml) publishes the installer and `latest.json` together. Use `dry_run` to build both without publishing.

## Community

[Get help](SUPPORT.md) · [Contribute](CONTRIBUTING.md) · [Report a vulnerability](SECURITY.md)

## License

[GNU General Public License v3.0](LICENSE)
