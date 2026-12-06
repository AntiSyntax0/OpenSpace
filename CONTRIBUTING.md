# Contributing to OpenSpace

Thanks for helping! A few ground rules:

- Run `cargo fmt`, `cargo clippy --all-targets` and `cargo test` before sending a PR.
- **Determinism matters.** `openspace-sim` must stay integer-only: no floats, no
  `HashMap` iteration, no platform-dependent behaviour. CI compares a golden
  battle hash across Windows, macOS and Linux.
- Gameplay numbers belong in `content/*.ron`, not in code.
- Changing any type in `openspace-proto` requires bumping `PROTOCOL_VERSION`.
- Keep art and content original. Don't submit assets from other games.
- On low-memory machines, use `scripts/cargo-slot.sh` instead of `cargo` to cap
  concurrent builds.

By contributing you agree that your contributions are licensed under AGPL-3.0-or-later.
