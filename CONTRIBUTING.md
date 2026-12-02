# Contributing to Parcel

Thank you for wanting to help. Issues and pull requests are welcome.

## Before you start

- For anything bigger than a fix, open an issue first so we can agree on the direction before you spend the time.
- Parcel is a native Rust app on [GPUI](https://www.gpui.rs) and [gpui-component](https://github.com/longbridge/gpui-component). You need Rust 1.85 or newer; see the README for what Linux needs.

## Building and testing

```sh
cargo run --release          # run it
cargo check                  # quick check while you work (the dev profile is much faster than release)
cargo test                   # all tests
```

Build and test in batches rather than after every edit. `cargo check --release` rebuilds every dependency from
scratch; use the plain dev profile between edits and a release build when you want to try the app.

## How the code is written

[AGENTS.md](AGENTS.md) holds the design philosophy and the UI rules (sliding segmented controls, hover-only
actions that overlay the row, shared icon buttons, how dragging reorders, where spinners come from). Please read
it before touching the interface; a change that follows it is merged faster.

- Anything that can take time (git, file walks, network) runs off the main thread, and the UI shows what it
  already has.
- Write for macOS, Windows and Linux even when you can only try one.
- Never force passwords to be saved; imports stay under the user's control.
- Add a test for logic that can be tested without a window.

## Commits and pull requests

- A short imperative subject (`fix(git): ...`, `feat(files): ...`), and a body when the why is not obvious.
- Keep a pull request to one thing. Say what changes and why; add a screenshot for anything on screen.
- By contributing you agree that your work is released under the [MIT license](LICENSE).
