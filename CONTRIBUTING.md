# Contributing to Catalyst

Search [open issues](https://github.com/leifiyoo/catalyst/issues) before filing a bug or suggesting a feature. For larger changes, open an issue first so the intended behavior can be discussed before implementation. Follow the [Code of Conduct](CODE_OF_CONDUCT.md). Report vulnerabilities through the [security policy](SECURITY.md), not in a public issue.

## Set up the app

Follow the [development setup](README.md#development). Run with an isolated data folder to avoid opening your live servers and settings:

```shell
cargo run --locked -- --data-dir scratch-catalyst-data
```

Keep the existing server registry, server folders, and export format readable. Use temporary folders for tests that migrate, restore, or delete data.

## Open a pull request

Keep the PR focused. Describe the user-facing change, link the related issue if there is one, and list the checks you ran. Include screenshots for visual changes and note any test that could not be run.

```shell
cargo fmt --all -- --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

For installer changes, build and verify the setup file using the [installer instructions](README.md#build-the-installer). Do not commit credentials, local server data, or build outputs.
