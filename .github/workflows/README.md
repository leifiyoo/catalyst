# GitHub Actions workflows

**Rust checks** runs on pull requests, pushes to `main`, and manual dispatch. The Windows job checks Rust formatting, tests, and Clippy. The Linux terminal job tests, lints, and builds with desktop features disabled, then checks the npm launcher, npm packer, and shell installer with fake executables. It also packs the real Linux build, installs it with npm, and starts it. The macOS job tests, lints, and builds the Bach Setup disk image.

**Release** verifies the Windows installer and update feed, builds terminal executables for five targets, builds a universal macOS Bach installer and adds it to the update feed, and publishes GitHub downloads and npm tarballs. Run it from Actions or use `gh workflow run bach-release.yml -f bump=patch`. Use `-f dry_run=true` to keep the build artifacts without publishing or pushing a version change. A normal release can publish the terminal packages to npm once npm is set up as described below. After publishing a draft in GitHub, dispatch with `-f npm_release_tag=v2.1.0` to publish its saved npm tarballs. See the [release instructions](../../README.md#build-the-installer).

## Publishing to npm

The workflow publishes through npm's [trusted publishing](https://docs.npmjs.com/trusted-publishers), so the repository stores no npm token. npm only offers that for packages that exist. Before the first release, run `npm login` and `node npm/setup.mjs` with an account that has two-factor authentication. The script reserves `catalyst-mc` and its five `@catalystmc/cli-<platform>` packages with an empty 0.0.0 and connects them to `bach-release.yml`. Run the release within two days, because npm drops a connection that hasn't published by then. Running the script again is safe for the packages; remove an expired connection on npmjs.com first.

If only the npm step fails, dispatch the workflow again with `npm_release_tag`. Versions that npm already has are skipped.
