# AGENTS.md

Catalyst is a native Rust desktop manager for Minecraft servers. The desktop uses GPUI; the optional CatalystAnalytics plugin runs on the Minecraft server JVM.

## Commands

- `cargo run --locked` starts the app. Add `-- --data-dir <scratch-folder>` to keep development and testing away from live servers and settings.
- `cargo run --locked --no-default-features --bin catalyst-tui -- --data-dir <scratch-folder>` starts the terminal app. On Linux or WSL use `--no-default-features` for every cargo command.
- `cargo test --locked`, `cargo fmt --all -- --check`, and `cargo clippy --locked --all-targets -- -D warnings` are the CI checks.
- `cargo build --locked --release` builds the desktop executable. On Windows, copy it to `dist/native/` before `bach build --platform windows`. On macOS, `scripts/package-macos-app.sh` wraps the release binary in `Catalyst.app`, then `bach build --platform macos` writes `Catalyst-Setup-<version>.dmg`. See the [README](README.md) for the release flow.

## Layout

- `rust/main.rs`: native window, data directory and single-instance lock.
- `rust/lib.rs`: application services and request routing.
- `rust/runtime.rs` and `rust/runtime/`: Minecraft and Java provisioning, process lifecycle, live console and performance metrics.
- `rust/store.rs`, `rust/store/`, `rust/backups.rs`, and `rust/backups/`: JSON server registry, server files, import/export, and scheduled or manual backups.
- `rust/modrinth.rs`, `rust/ngrok.rs`, and `rust/extras/`: external integrations.
- `rust/tui/`: the `catalyst-tui` terminal app (ratatui), built with `--no-default-features` on Linux and servers. It calls the same `App::call` actions as the desktop; run work through `Tui::run`, never on the UI thread.
- `npm/` and `scripts/install.sh`: how the terminal app ships. The release workflow builds static musl Linux, macOS and Windows executables, attaches them to the GitHub release and publishes `catalyst-mc` plus one `@catalystmc/cli-<platform>` package per executable to npm.
- `rust/desktop/`: retained GPUI views. Use `design.rs` for typography and color roles. Run disk, network, and process work off the UI thread through `service::run`.
- `catalyst-plugin/`: Java plugin source. `resources/plugins/CatalystAnalytics.jar` is embedded in the desktop executable and installed into supported servers when enabled.

## Compatibility and safety

- Preserve the existing Catalyst data directory, registry, server files and exported ZIP formats. Test migration and destructive operations in isolated temporary directories.
- Treat imported archives, remote content, and model messages as untrusted. Keep files within the intended server directory, confirm assistant changes, and never write credentials to logs or UI messages.
- Save Minecraft worlds before stopping processes, and close managed tunnels on shutdown.
