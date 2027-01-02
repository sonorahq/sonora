# Contributing to Sonora

Before you build a feature, read the [vision](https://sonorahq.org/docs/vision). When
unsure, please open an issue first.
We hate closing pull requests for changes that don't align with the vision as much as
you do.

## Building

Use Nix where available. The dev shell has everything:

```sh
nix develop          # or: direnv allow
cargo run --locked --package sonora
```

Without Nix you need [rustup](https://rustup.rs), which picks up `rust-toolchain.toml`, plus a
C++ compiler, `cmake`, `pkg-config` and the development packages for ALSA, D-Bus,
fontconfig, libxkbcommon, libxcb, libX11 and SQLite. Running it also needs a Vulkan driver. Install
those from your package manager.

For hot reload, start Sonora through `dx` from the dev shell instead of `cargo run`:

```sh
dx serve --hot-patch --package sonora --features hot-reload
```

Saving a file patches the running debug build, and every window renders again with the new code
while the app keeps its state. Changing the fields of a struct that is already alive needs a full
restart, so press `r` in the dx console. The `dx` version has to match the `subsecond` crate
that gpui pins, currently 0.7.10.

Run `cargo fmt`, `cargo test --workspace` and `cargo clippy --workspace --all-targets` before you
open a pull request.

The providers, playback, lyrics and everything else without an interface live in
[sonora-core](https://github.com/sonorahq/sonora-core), which the phone apps use too. A change there
goes to that repository first. `AGENTS.md` says how to try it in the app before it lands.

### The Android app in `mobile/`

It is a Tauri app with its own workspace, so the commands above do not reach it. `mobile/README.md` says
how to set it up. Before you open a pull request that touches it, run there:

```sh
npm run check
cd src-tauri && cargo fmt --check && cargo clippy --all-targets && cargo test
```

CI does not build it yet.

## Pull requests

Open them against `main`. Commits follow [Conventional Commits](https://www.conventionalcommits.org/)
with no body, and any major user-facing changes should be mentioned under `## [Unreleased]` in
`CHANGELOG.md`. Keep each entry to one line of about ten words at most about what users can now
do, without implementation details.

Screenshots are required for any non-trivial change to what users see: a new screen or element,
a reworked layout, a new setting, a theme change, or anything a reviewer would only judge by
looking at it. When you change something that already exists, show it before and after. A pull
request without them will not be reviewed until they are added. A small spacing nudge or a
change nobody can see needs none.

## Translations

English must be present for every key. Other locales can lag behind, since a missing key falls back to English.
It's okay to machine-translate a language you don't speak. Run `scripts/i18n-coverage.py` afterwards to refresh
the table in the README. `scripts/i18n-coverage.py ko` lists the keys Korean still lacks, and any key it keeps that
English no longer has, grouped by file.

## Accessibility

Sonora must stay usable with screen readers. Every interactive element needs a stable id, an
AccessKit role, and an accessible name resolved from Fluent in `render`; icon-only buttons take
their name from their tooltip, and list rows expose position and size of set. Run
`cargo test -p ui --test a11y_tree` and extend it when you add a primitive: it runs in CI on
every pull request, so a missing role or name fails the build. Roles on composed views have no
headless coverage yet, so new screens need a manual pass with a screen reader before merge.

## AI

Use whatever tools you like, but you must understand, review and test what you submit. PR descriptions,
issues and replies in discussions must be your own words. A generated summary of a small change is fine,
and so is AI proofreading or translation of text you wrote. Contributions that ignore this may be closed
without comment.

## License

Sonora is GPL-3.0-or-later, and your contributions are licensed under the same terms.
