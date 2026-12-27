# Contributing to SearchWiz

Thanks for helping improve SearchWiz, the Wiz suite's desktop file search app and command line.

## Reporting bugs and ideas

- Search [existing issues](https://github.com/BatchRouter/SearchWiz/issues) first.
- Use the **Bug report** or **Feature request** form, and include your OS, architecture and version (srw --version).
- Report security problems privately, as described in [SECURITY.md](SECURITY.md).

## Making changes

1. Fork the repository and start a branch from `dev`, the integration branch. `main` holds stable releases.
2. Keep each pull request to one change, and describe what it changes and how you tested it.
3. Run the project's checks before opening the pull request. For the Rust projects these are `cargo fmt --all -- --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings` and `cargo test --locked --workspace --all-targets`.
4. Open the pull request against `dev`. CI must pass, and a maintainer reviews it.

Contributions are licensed under the repository's license. The [shared Wiz guidelines](https://github.com/BatchRouter/CoreWiz/tree/dev/AI/instructions) describe design, development and release conventions across the suite.

By taking part, you agree to follow the [code of conduct](CODE_OF_CONDUCT.md).
