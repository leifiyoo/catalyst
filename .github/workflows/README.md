# GitHub Actions workflows

**Rust checks** checks formatting, runs tests, and lints the Windows desktop app on pull requests and pushes to `main`.

**Release** builds the Windows executable, installer, and update feed. Run it from Actions, or use `gh workflow run bach-release.yml -f bump=patch`. Use `-f dry_run=true` to build the installer without publishing a release or pushing a version change.
