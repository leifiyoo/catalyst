# GitHub Actions workflows

**Rust checks** runs on pull requests, pushes to `main`, and manual dispatch. The Windows job checks Rust formatting, tests, and Clippy. The Linux terminal job tests, lints, and builds with desktop features disabled, then checks the npm launcher, npm packer, and shell installer with fake executables.

**Release** verifies the Windows installer and update feed, builds terminal executables for five targets, and packages GitHub downloads and npm tarballs. Run it from Actions or use `gh workflow run bach-release.yml -f bump=patch`. Use `-f dry_run=true` to keep the build artifacts without publishing or pushing a version change. A normal release can publish the terminal packages to npm when `NPM_TOKEN` is set. After publishing a draft in GitHub, dispatch with `-f npm_release_tag=v2.1.0` to publish its saved npm tarballs. See the [release instructions](../../README.md#build-the-installer).
