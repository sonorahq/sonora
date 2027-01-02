# Sonora for Android, in a web view

The phone interface of Sonora: a Tauri app whose pages are written in TypeScript with SolidJS, over
the same [sonora-core](https://github.com/sonorahq/sonora-core) the desktop plays through. Fonts,
themes, icons and translations are read from `assets/` of this repository, so a change there reaches
both apps.

```
scripts/core.py     checks out sonora-core and writes the bindings to it
scripts/android.sh  runs the Tauri CLI with the environment an Android build needs
src/core.ts         written by core.py: every call and type of the core
src/theme.ts        the colours the app wears: theme files, the adaptive theme, the player
src/tint.ts         the colour maths behind them, after `crates/ui/src/palette.rs`
src/bridge.ts       the calls to what src-tauri adds to the core
src/state/          what the app knows: accounts, player, library, downloads, saved files, where the listener is
src/ui/             pieces: sheets, page stack, rows, covers, gestures
src/shell/          what stays on screen: tabs, mini player, player, menus
src/screens/        the pages
src/dev/mock.ts     a made-up core for a plain browser
src-tauri/          the Rust half, and the Android project in gen/android
```

## Working on it

```sh
cd mobile
npm install
python3 scripts/core.py   # once, and again when the root Cargo.toml moves sonora-core
npm run dev               # the interface at localhost:1420, over the mock
npm run check             # types, and whether the bindings are current
```

`?empty` in the address starts without an account, `?offline` without a connection and `?kind=youtube`
with an account of another service. `?faceless` takes the artists their pictures, and `?busy` starts
with a download under way.

## Building for a phone

Needs the Android SDK with an NDK, a JDK, and `rustup target add aarch64-linux-android`.

```sh
npm run android           # runs on a connected phone or emulator, and reloads on save
npm run apk -- --debug    # a debug APK
```

Release APKs are unsigned until a keystore is set up.

The APK lands in `src-tauri/gen/android/app/build/outputs/apk/universal/`.

## Colours

`palette` in `src/theme.ts` holds what the app wears, and `wearTheme` keeps it in custom properties on
the page. With the adaptive theme on, it takes the hue of the cover that plays. A page calls
`wearPictures` to give the whole app colours of its own while it is the one on screen, as the artist
page does with the photo, or with the latest covers when there is none. The full screen player always
wears the colours of its song, through `songColors`, whether the adaptive theme is on or not.

## Downloads

`src/state/downloads.ts` and `src/state/saves.ts` know how far everything is, and `DownloadMark` in
`src/ui/download.tsx` draws it: an arrow, then a ring that fills, then a solid icon. Its colour is the
`download` token, which is a theme's `status_info` or else blue.

## Saved songs

Downloads play inside Sonora and stay where only it reads them. Saving is apart from them and lives
in `src-tauri/src/saves.rs`: songs of the listener's own Plex and Jellyfin
servers become files in a folder they chose, and an album or a playlist gets a folder of its own there. A song is fetched anew for
it, with an engine of its own. `SavedFiles.kt` writes the files and `SavingService.kt` keeps the app
alive meanwhile. No other service can be added here: Sonora turns no protected stream into a file.

## Recommended songs

Under a playlist the listener may change, `src-tauri/src/suggestions.rs` deals out songs that go with
it. They come from `logic::smart`, where smart shuffle gets its own: Spotify's recommendations, and
the radio of the playlist on every other service that has one.

## The core

`mobile/` is a Cargo workspace of its own, since its `[patch]` table has to repeat the one of
sonora-core. The `mobile` crate of sonora-core is made for Swift and Kotlin: it builds no Rust library
and its types do not serialize. `core.py` therefore patches the checkout it keeps in
`vendor/sonora-core-mobile`. Once sonora-core does both itself, the patching can go.
