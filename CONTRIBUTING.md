# Contributing

Thanks for your interest in GitTree. Everyone is welcome to contribute.

## Getting started

1. Fork the repository.
2. Install [rustup](https://rustup.rs) and, on Linux, the packages listed in
   `packaging/install-linux-libraries.sh`.
3. Run `cargo run -p gittree-app` to launch the app.

## Development

- **Architecture**: start with the ownership map in [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) and the domain language in [`CONTEXT.md`](CONTEXT.md)
- **Engineering rules**: read `AGENTS.md` before changing code
- **Git operations**: add them to `gittree-core`, with tests on a real temporary repository
- **Views**: one file per surface in `crates/gittree-app/src/views/`; shared controls in `ui/`, colors and sizes in `theme.rs`
- **Texts**: add every text to both `assets/locales/en.json` and `it.json`
- **GitTree 1.x**: the Electron application in `src/` only receives fixes

## Running tests

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

## Pull requests

- Keep changes focused. One feature or fix per PR.
- Characterize existing behavior before a refactor and update tests at the
  narrowest meaningful Interface.
- Run the three commands above before submitting.
- Use conventional commit messages when possible.

## Licensing contributions

By submitting a contribution, you confirm that you have the right to provide
it and agree that it is licensed under the project's [MIT License](LICENSE).

## Code of Conduct

This project follows the [Contributor Covenant](CODE_OF_CONDUCT.md). Be respectful and constructive.
