# Sonora Web server

`sonora-server` serves **Sonora Web**: an installable web app that runs the Sonora playback
session and library for browsers on the same network. It embeds the PWA shell, streams audio to
the browser, and keeps the queue, queue history, pins, web settings and Sonora Sessions on the
server. The API uses a bearer token; stream and cover links are short-lived HMAC signatures.

## Run the server

From the repository root, with the pinned Rust toolchain:

```sh
cargo run --locked --package server -- \
  --root /path/to/your/music \
  --token "replace-with-a-long-random-token" \
  --bind 0.0.0.0 \
  --port 8080
```

Then open `http://localhost:8080` on this computer. Phones and tablets on the same network open
`http://<your-computer-ip>:8080` and enter the token once. Use **Add to Home Screen** in the mobile
browser to install it as a standalone web app.

Flags:

- `--root`: folder whose local audio files the server lists and streams. Required when serving.
- `--token`: bearer token required by the API. Pass a long random value; if you bind beyond
  loopback and omit it, the server logs a warning and the API is open to that network.
- `--bind`: address to listen on. Defaults to `127.0.0.1`. Use `0.0.0.0` only on a trusted LAN.
- `--port`: port to listen on. Defaults to `8080`.
- `--state`: SQLite file for the queue, library root, pins, web settings and recent plays.
  Defaults to `sonora-server/state.sqlite` under the platform data directory.
- `--grace`: seconds a playing session lasts without a client heartbeat before pausing. Defaults
  to `15`.

Keep the state database, account folders and `.env` out of version control. `.env` is already
ignored by the repository.

## Sign in to music sources

Clients only present the server token and never see provider credentials. Sign a source in once
from the server computer, then restart the running server.

| Sources | Sign-in |
| --- | --- |
| `youtube`, `soundcloud`, `deezer`, `apple` | `sonora-server --login SOURCE` opens a sign-in window, or pass `--cookies-file PATH` / set `SONORA_<SOURCE>_COOKIES`. |
| `subsonic`, `jellyfin` | `sonora-server --login SOURCE --server URL --username NAME --password PASS`, or set `SONORA_<SOURCE>_SERVER`, `SONORA_<SOURCE>_USERNAME` and `SONORA_<SOURCE>_PASSWORD`. |
| `plex`, `tidal`, `spotify` | `sonora-server --login SOURCE` runs the provider's interactive approval flow in the terminal. |

Examples:

```sh
# YouTube Music from a Cookie header file
sonora-server --login youtube --cookies-file ~/.config/sonora/youtube-cookies.txt

# Self-hosted Subsonic or Navidrome
sonora-server --login subsonic --server https://music.example.com --username alice --password 'secret'

# Remove a stored sign-in
sonora-server --logout youtube
```

`--login ... --guest` starts a source as a guest where the provider allows it. YouTube Music also
reads `SONORA_YOUTUBE_COOKIES` or `SONORA_YOUTUBE_COOKIE_FILE` from the process environment or a
`.env` file in the working directory. The same `SONORA_<SOURCE>_COOKIES` naming applies to the
other cookie sources.

## Web app features

- Responsive library, search, recents, playlists, folders, albums, artists, radio and pins.
- Shared playback queue, play next/add/move/remove, shuffle, repeat, gapless playback, loudness
  normalisation and configurable crossfade.
- Full-screen Now Playing with artwork, queue and independently scrolling lyrics.
- Installable PWA shell with offline library/covers and saved tracks.
- Sonora Sessions, member list, Play on between browser clients, and provider Cast devices
  (currently YouTube Music Cast discovery).
- Scrobbling to Last.fm, Libre.fm, ListenBrainz, Maloja and teal.fm.
- Optional Discord Rich Presence run by the server.

## Deployment notes and limitations

- **HTTPS outside localhost:** service workers, the offline cache and full PWA installation need a
  secure context. Put the server behind HTTPS (for example Caddy, Tailscale or a TLS reverse
  proxy) when using it from phones and tablets. Plain HTTP on a LAN is still usable for live
  playback and queue control, but service worker features are unavailable.
- **One server token:** this is a shared single-server setup for a trusted home network, not
  multi-user accounts with separate libraries. Do not expose it directly to the public internet.
- **Autoplay:** browsers may block audio started by another device until the receiving page gets a
  user gesture. The web player shows a tap-to-play prompt when that happens.
- **Desktop-only features:** tray menus, global desktop hotkeys and opening files from the OS stay
  in the desktop app. Discord Rich Presence runs from the server instead.
- **Protected providers:** Spotify and Apple Music protected streams depend on the desktop
  engine's DRM/Soloist setup. Source data and playback are wired through the existing provider
  crates, but DRM-protected playback is not reimplemented in the browser.
- **Translations:** the web strings ship in English (`en-US`) and Spanish (`es`); other locales
  fall back to English.

## Development checks

```sh
cargo fmt --check
cargo test -p server
cargo clippy -p server --all-targets
node --check crates/server/web/app.js
```
