# GitHub Actions workflows

**Rust checks** runs on pull requests, pushes to `main`, and manual dispatch. The Windows job checks Rust formatting, tests, and Clippy. The Linux terminal job tests, lints, and builds with desktop features disabled, then checks the npm launcher, npm packer, and shell installer with fake executables. It also packs the real Linux build, installs it with npm, and starts it.

**Release** verifies the Windows installer and update feed, builds terminal executables for five targets, and packages GitHub downloads and npm tarballs. Run it from Actions or use `gh workflow run bach-release.yml -f bump=patch`. Use `-f dry_run=true` to keep the build artifacts without publishing or pushing a version change. A normal release can publish the terminal packages to npm once npm is set up as described below. After publishing a draft in GitHub, dispatch with `-f npm_release_tag=v2.1.0` to publish its saved npm tarballs. See the [release instructions](../../README.md#build-the-installer).

## Publishing to npm

`catalyst-mc` and its five `catalyst-mc-<platform>` packages are created by their first release. npm only offers trusted publishing for packages that exist, so the first release needs a token:

1. Create an npm account with two-factor authentication.
2. Create a granular access token with **Bypass two-factor authentication**, **Read and write (publish and stage)** for **All Packages**, and a short expiry.
3. Store it with `gh secret set NPM_TOKEN -R leifiyoo/catalyst` and run the release.

Later releases can use trusted publishing, which needs no stored token. Set it up shortly before a release, because npm drops a new trusted publisher that hasn't published within two days. For each of the six packages, run `npm trust github <package> --repo leifiyoo/catalyst --file bach-release.yml --allow-publish` with npm 11.15 or newer. After that release succeeds, remove the `NPM_TOKEN` secret and revoke the token on npmjs.com.

If only the npm step fails, dispatch the workflow again with `npm_release_tag`. Versions that npm already has are skipped.
