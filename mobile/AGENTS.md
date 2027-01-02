# Sonora for Android, in a web view

Rules for changing `mobile/`, on top of those in the root `AGENTS.md`. `README.md` beside this file says
how it is laid out, run and built.

## Rules

- **Never edit what `scripts/core.py` writes.** That is `src/core.ts`, `src-tauri/src/commands.rs` and
  the checkout in `vendor/sonora-core-mobile`. A patch to the core goes into `core.py`; run it again
  afterwards. What the app adds to the core by hand goes through `src/bridge.ts`.
- **Strings come from Fluent.** Use the key the desktop has where one fits. A key only the phone needs goes
  into `assets/i18n/en-US/mobile.ftl` and starts with `mobile-`. Run `python3 scripts/i18n-coverage.py`
  from the root of the repository afterwards.
- **Colours are tokens.** Read `var(--…)`, never a literal. A new colour token is also registered with
  `@property` in `src/theme.css` and named in `--color-glide`, or it jumps when the theme changes.
- **Every control has a name.** An icon button takes a `label`, and a gesture has a way to do the same by
  tapping, as the handle of a song opens a menu to move it.
- **Motion is transform and opacity**, so it stays smooth on a phone. Every change of page takes
  `--page-time`, between tabs as well as within one. Reduced motion turns all of it off in
  `src/theme.css`; a duration set from TypeScript has to follow that too.
- **Ask what a service can do.** Editing follows the `rights` of a playlist, and a control that the
  service has no use for is not drawn.
- **Pages stay alive under others.** A page that has unsaved changes says so through `asksFirst` in
  `src/state/router.ts`, which stops both the back button and the swipe.
- **Keep the mock in step.** `src/dev/mock.ts` answers every call in a plain browser, so a new call gets
  an answer there.

## Checks

```sh
npm run check
cd src-tauri && cargo fmt --check && cargo clippy --all-targets && cargo test
```

A change to what is drawn is looked at in the browser, dark and light. One that touches Rust, Kotlin,
playback or files is tried in the emulator or on a phone too, since the mock proves none of that.
