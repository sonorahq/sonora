# sonora

A native, familiar music streaming client.

Built with Rust and [GPUI](https://github.com/zed-industries/zed), Zed's UI framework.
Cargo workspace, edition 2024, resolver 3.

## Crate layout

```
crates/
  sonora/     binary: main, window, actions, asset registry, HTTP client shim, tray, dock
  views/      screens, shells (Workspace, FullscreenView) and app chrome
  state/      GPUI entities holding app state, and all async orchestration
  cli/        the command line: what it asks the running app and how the answers look
  ui/         design system: theme, metrics, layout ladder and reusable elements
  router/     Destination enum, navigation history, Link trait
  input/      text input element, global actions and keybindings
  i18n/       Fluent localization: the `t!` macro, locale selection, embedded .ftl
  icons/      the icon packs: registry, active pack, path resolution, AssetSource
  embed/      build-script helper that walks a folder and writes include_bytes! literals
  webview/    a native browser window over a throwaway session, for cookie sign-ins and PO tokens
```

`mobile/` is an Android app in Tauri, a Cargo workspace of its own over the same core. It draws in a
web view, so the rules about gpui do not reach it, while the ones about strings, tokens, accessibility
and generated files do. Read `mobile/AGENTS.md` before changing it; `mobile/README.md` says how it is
built. Icons and `.ftl` files under `assets/` serve both apps, so check both when one changes.

Everything without a UI toolkit lives in [sonora-core](https://github.com/sonorahq/sonora-core),
which Sonora for iOS and Android uses too: the providers, `music`, `sound`, `engine`, `lyrics`,
`scrobble`, `storage`, the rules of listening in `logic`, what is kept on disk in `archive` and
Sonora Sessions in `rooms`. Its `AGENTS.md` describes them. The root `Cargo.toml` pins all of them
to one revision.

Dependency direction is strict. Do not create a back edge:

```
sonora → views → state → sonora-core
         sonora → providers
         state → webview, cli
         all ui-side crates → ui, router, input → ui → gpui
         every ui-side crate → i18n, icons → gpui
```

- `state` and `views` see only the traits and models of `music`, never a provider crate. Only
  `sonora/src/main.rs` names a concrete provider. Soloist, scrobbling, lyrics and cover lookup are
  not providers, so `state` and `views` reach them as the `soloist`, `scrobble`, `lyrics` and
  `artwork` crates.
- `ui` never knows about `music`, `state` or playback. Widgets that need app state live in
  `views/src/chrome/`.
- A rule belongs in sonora-core the moment it needs no `cx`, since the phone apps follow it too.
  `logic` decides, `archive` keeps, and `state` wraps both in an entity that redraws, saves and
  posts toasts.
- `music::drm` is the only way `state` and `views` reach protected playback. The CDM is never
  shipped in any artefact or package.

## Rules

- **Reuse before you build.** Check `crates/ui/src/lib.rs`, `crates/views/src/shared/` and
  `crates/views/src/chrome/` first, and extend an element with a builder method rather than
  writing a sibling.
- **Never hardcode a color, radius or size.** Read them from `cx.theme()` and `theme.metrics`. A
  literal `px(…)` is allowed only for a local, non-scaling detail declared as a module `const`. A
  new color token goes into `Theme`, every `Theme::*()` constructor, `ThemeOverrides` and
  `apply_color!`.
- **Text says what it is, not how heavy it is.** Take the size from `theme.text(Text::…)` and the
  weight from `.emphasis(Emphasis::…)`. `ui/src/emphasis.rs` says which kind is for what. Body text,
  rows of a list, the line under a name and explanations stay plain however small they are, and
  need no call. `Name` is for one thing that stands on its own, `Tag` for a short label that stands
  alone, `Title` for titles and group names. When everything in a view is heavy, nothing stands
  out, so take emphasis away before adding more. Clippy refuses `font_weight`, and text that fits
  no kind gets a new one in `Emphasis` rather than an `#[allow]`.
- **Never write a bare breakpoint.** Use the `ui::Room` ladder, and classify width with
  `Chrome::room` or `Chrome::content`, never the raw viewport. A view whose layout depends on
  width observes `Chrome::entity(cx)`.
- **Every user-facing string comes from Fluent.** Add the key to the matching `.ftl` file under `assets/i18n/en-US/`. Other locales may lag. Never call `t!` in a constructor: store the key and resolve it in `render`. Counts use Fluent selectors. Log messages and `.context(…)` stay in English.
- **Every interactive element is announced by screen readers.** A node reaches the
  accessibility tree only with both `.id()` and `.role()`; pair every role with an
  `aria_label` resolved from Fluent in `render` (icon-only buttons take their name from the
  tooltip). Keep ids stable across frames and unique within a list: wrap rows in
  `div().id(("kind", stable_id))` with `aria_position_in_set`/`aria_size_of_set`, never a bare
  row index. Extend `crates/ui/tests/a11y_tree.rs` with every new primitive.
- **Network work runs on tokio.** Anything touching `MusicApi`, `spotiffi` or sockets goes inside
  `Io::global(cx).spawn`, awaited from `cx.spawn` and applied in `this.update` ending with
  `cx.notify()`. Store the returned `Task` in a field and never detach a data load. Network-backed
  features belong in a `state` entity, not a view. An entity that caches provider data clears on
  `SessionEvent::SignedOut`.
- **Never drive a player from a view.** Go through `state::Playback`.
- **A view its owner feeds draws through `ui::Fed`.** `fed` draws the view again whenever the owner
  draws for more than a scroll, so its `changed` covers only what the owner decides while it draws.
  `compared` draws it again for `changed` alone. Never pair `cached` with `only_scrolled` yourself.
- **Animations glide on their own.** gpui keeps whatever an animation moves through layout off
  the pixel grid until it settles, text included, and lands it on the grid once it stops. Move
  things through layout (`left`, `top`, sizes), since a prepaint offset stays on whole pixels.
  Never smooth a motion with `pixel_snap(false)`, a whole-pixel layout plus a `layer_translate`
  remainder or a minimum width. A spring scroll is the exception, since its offset is applied
  after layout: the lyrics sheet scrolls by whole pixels and draws the remainder with
  `layer_translate`. `pixel_snap(false)` stays for text that draws unhinted on purpose, as the
  karaoke verse does.
- **Assets are picked up from their folder.** Drop an icon into `assets/icons/<pack>/` or a face
  into `assets/fonts/`. Call sites spell `"icons/<name>.svg"` and resolve it with `icons::path` at
  render.
- **Generated files are regenerated, never edited.** App icons come from
  `scripts/generate-icons.py`, `docs/THIRD-PARTY.md` from `scripts/generate-notices.py`, the README
  translation table from `scripts/i18n-coverage.py`.
- **Add only useful tests.** A test earns its place when it pins down a rule, a parser, a tricky
  edge case or a bug that could come back. Leave out tests that restate the code or only raise
  coverage. Existing tests are `#[cfg(test)] mod tests`
  at the bottom of the file they cover. Accessibility regression tests in
  `crates/ui/tests/a11y_tree.rs` are the exception: extend them with every new primitive.

## Design

- **Meaning lives in types.** Whatever an id, key or token says about the thing it names is a
  type or a field, never a pattern in its text. A song, file or station is a `TrackId`, an album,
  artist, playlist or genre an `ItemId`, and anything else gets an enum or a struct of its own
  (`state::Subject`, `station::Next`, `ui::DragOrigin`, `PinTarget { kind, id }`). Code asks
  the type: `id.is_local()`, `Shelf::of(&id)`, `match`. Text exists only at a boundary (storage,
  Sonora Sessions, router destinations, the command line, JSON) and is read back once there by
  the type's own reader: `TrackId::from`, `ItemId::read`, `state::pinned_item`,
  `state::pinned_track`. A value made inside the app is built with its constructor
  (`ItemId::provider`, `ItemId::local`, `Shelf::id`), never from text. In `state` and `views`,
  `starts_with`, `strip_prefix` or `split_once` on an id is a bug.
- **Optional capabilities are features.** `state` and `views` ask
  `features_of(shelf).get::<dyn X>()`, and a view draws a control behind a plain
  `if …has::<dyn X>()`. The traits live in `music::features` in sonora-core.
- **One reason to change.** `state` changes when app behaviour does and `views` when drawing does,
  while the rules every app shares change in sonora-core. A type
  answers questions about itself (`Origin::shelf`, `Subject::is_song`, `MusicProvider::kind`)
  instead of every caller deriving the answer.
- **UI is composed from elements.** Whatever a screen places is an element: a
  `#[derive(IntoElement)]` struct with builder methods and `impl RenderOnce`, shaped like
  `ui/src/button.rs` down to the `mem::take` and `refine` of caller styles. Its constructor takes only what it cannot exist without, and every option
  is a builder method. State that outlives a frame lives in an `Entity` with `impl Render`, or
  per element in `window.use_keyed_state`. When screens repeat the same calls in `render` to keep
  something in step, that sequence becomes one element that owns it, the way `shared::page::Page` owns
  the scroller, the frame and the table viewport of every page. Behaviour that draws nothing is a
  method on the type it acts on, through an extension trait when that type lives in another
  crate (`table.play(row)` from `TrackTable`). A module holds one job and is named after it.
  Free functions are for pure maths and formatting, and for private helpers below the element
  that uses them.

## Building and checks

```sh
nix develop                    # or direnv allow
cargo run --locked --package sonora
RUSTC_WRAPPER= dx serve --hot-patch --package sonora --features hot-reload   # hot reload
cargo fmt
cargo check --workspace
cargo test --workspace
cargo clippy --workspace --all-targets
```

The devShell brings cargo, clippy and rustfmt of the pinned `rust-toolchain.toml`. The flake's
default package compiles the working tree. CI caches the `stable` branch, the `nightly` branch and
main on sonora.cachix.org.
Linking uses the toolchain's default linker, rust-lld on `x86_64-unknown-linux-gnu`. To link with
mold instead, set `CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=-fuse-ld=mold"` in
your own environment and keep it out of the repository, since packagers build without mold.
The `widevine` crate of sonora-core compiles C++, so a C++ compiler is needed too.
`dx serve --hot-patch` patches a running debug build in about a second on every save. The first
build is a full one into its own `desktop-dev` profile. `RUSTC_WRAPPER=` keeps sccache out, since a
sccache server of another version fails the build. A changed struct layout, a dependency, gpui or
`Cargo.toml` needs a restart, `r` in the dx console.

Clippy is clean, `--all-targets` included, and stays that way. Boxed callback fields get a
module-local `type` alias rather than a `type_complexity` warning. The one `#[allow]` is
`reversed_empty_ranges` on the `clamp_range("abc", &(2..1))` test in `crates/ui/src/input/mod.rs`.

## Changing sonora-core

Clone it into the ignored `vendor/sonora-core` and run cargo through `scripts/with-core.sh`, which
points every shared crate at that checkout for one command:

```sh
scripts/with-core.sh run --package sonora
```

Open the pull request in sonora-core first. Once it is merged, move every `rev` of sonora-core in
the root `Cargo.toml` to the merge commit, copy `[patch.crates-io]` again when it changed there, let
`Cargo.lock` follow and commit that with whatever the app needs. Leave the lockfile the script
rewrote out of the commit.

## Patching gpui

`gpui` comes from the `sonorahq/gpui` fork, pinned by `rev`. To change it, clone the fork into
the ignored `vendor/gpui` (never a submodule), branch off `master`, and point Cargo at it while
you work:

```toml
[patch."https://github.com/sonorahq/gpui"]
gpui = { path = "vendor/gpui/crates/gpui" }
gpui_platform = { path = "vendor/gpui/crates/gpui_platform" }
```

Run `cargo fmt` and `cargo clippy` inside `vendor/gpui` too. Once the fork's change is merged,
drop the `[patch]`, move both `rev`s to the merge commit and let `Cargo.lock` follow. A `[patch]`
is never committed.

## Code style

- Every type and every function whose behaviour is not obvious from its name carries a `///`
  comment saying what it is for and what a caller has to know. One or two plain sentences.
- `use gpui::prelude::*;` then explicit imports. Traits are imported anonymously
  (`use ui::ActiveTheme as _;`).
- Module order: `use` block, `const`s, types, impls, private free helpers at the bottom.
- In render, prefer `.when()`, `.when_some()` and `.map()` over branching. Two-arm boolean choices
  use `match flag { true => …, false => … }`. Use let-else and return early.
- `anyhow::Result` at boundaries with lowercase `.context("cannot …")`. Logs are prefixed by
  subsystem (`"playback: …"`).
- Dependencies go in the root `[workspace.dependencies]`. `gpui` and `gpui_platform` are pinned to
  one git rev and move together.

## Commits

Conventional Commits: `type(scope): description`, imperative, lowercase, no trailing period, no
body. Scopes in use: `views`, `ui`, `music`, `state`, `playback`, `player`, `settings`, `router`,
`local`, `sonora`, `nix`.

## Pull requests

One heading, one list and, for a visual change, screenshots. Nothing else:

```markdown
## Summary

- add playlist create, rename, delete, visibility, and track mutation support
- add album and playlist queue actions
```

Bullets are lowercase, imperative, one line each, and describe behaviour rather than files.

A pull request that noticeably changes what the user sees gets screenshots of the result. That
means a new screen or element, a reworked layout, a theme change, or anything else a reviewer
would only judge by looking at it. When the change alters something that already exists, show it
before and after. The images go below the list with no heading. A small spacing nudge or a change
nobody can see needs none.

## Changelog

`CHANGELOG.md` follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Add to
`## [Unreleased]` as features land, under `Added`, `Changed` or `Fixed`. Each entry is one line
of about ten words at most saying what someone using Sonora can now do, since the notes are posted
to Discord. Leave out implementation details and any work no user can observe. Cutting a release is
the `release-sonora` skill.
