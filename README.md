<div align="center">

<img src="./.github/readme-icon.svg" alt="" width="60" height="60">

<h1>Sonora</h1>

<p align="center">
  <a href="https://sonorahq.org/changelog">Changelog</a>
  ·
  <a href="https://sonorahq.org/docs">Docs</a>
  ·
  <a href="https://sonorahq.org/faq">FAQ</a>
</p>

[![Build](https://img.shields.io/github/actions/workflow/status/sonorahq/sonora/release.yml?style=flat-square&label=build)](https://github.com/sonorahq/sonora/actions/workflows/release.yml)
[![License](https://img.shields.io/github/license/sonorahq/sonora?style=flat-square&label=license&cacheSeconds=3600)](./COPYING)
![Installs](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fsonora-stats.nolight.dev%2Fcount&query=%24.count&label=Installs&color=blue&style=flat-square)
\
[![Discord](https://img.shields.io/badge/Discord-5865F2?style=for-the-badge&logo=discord&logoColor=white)](https://discord.gg/a8N8Tx23rV)
[![Matrix](https://img.shields.io/badge/Matrix-000000?style=for-the-badge&logo=matrix&logoColor=white)](https://matrix.to/#/#sonora:nolight.dev)
[![Support us](https://img.shields.io/badge/Support_us-FF5E5B?style=for-the-badge&logo=ko-fi&logoColor=white)](https://ko-fi.com/R5A72AGYNZ)

### A native, familiar music streaming client

Stream from your favorite services and play local files — all in one **native** app.
</div>

<div align="center">
    <table>
      <tr>
        <td colspan="2">
          <img width="1650" height="964" alt="Fullscreen lyrics of bad luck by We Came As Romans" src="./.github/screenshots/now-playing.png" />
        </td>
      </tr>
      <tr>
        <td width="50%">
          <img width="1650" height="964" alt="The A Beautiful Place To Drown album with lyrics open" src="./.github/screenshots/album.png" />
        </td>
        <td width="50%">
          <img width="1650" height="964" alt="The A Day To Remember artist page with lyrics open" src="./.github/screenshots/artist.png" />
        </td>
      </tr>
    </table>
</div>
<div align="center">
    <sub>
      Adaptive themes are optional. Everything is (or will be) customizable.
    </sub>
</div>

### On Android

<div align="center">
    <table>
      <tr>
        <td width="33%">
          <img width="720" height="1600" alt="The Four Year Strong artist page on Android" src="./.github/screenshots/android-artist.png" />
        </td>
        <td width="33%">
          <img width="720" height="1600" alt="The full screen player on Android in the colors of the cover" src="./.github/screenshots/android-player.png" />
        </td>
        <td width="33%">
          <img width="720" height="1600" alt="Lyrics on Android that follow the song word by word" src="./.github/screenshots/android-lyrics.png" />
        </td>
      </tr>
      <tr>
        <td width="33%">
          <img width="720" height="1600" alt="The home page on Android with quick picks" src="./.github/screenshots/android-home.png" />
        </td>
        <td width="33%">
          <img width="720" height="1600" alt="The Enemy Of The World album on Android" src="./.github/screenshots/android-album.png" />
        </td>
        <td width="33%">
          <img width="720" height="1600" alt="The downloads page on Android with an album under way" src="./.github/screenshots/android-downloads.png" />
        </td>
      </tr>
    </table>
</div>

The Android app lives in [`mobile/`](./mobile/README.md), which says how to build it.

> [!IMPORTANT]
> **Sonora is not a piracy tool.**
>
> Sonora is not a platform for obtaining or sharing copyrighted material. We will not implement any functions that can be used to export decrypted streams, DRM licenses, content keys, or to convert protected streams into media files.
>
> Sonora is not designed to circumvent subscriptions or other restrictions put in place by music streaming platforms. If the service demands that you have a valid subscription in order to play back their tracks, so will Sonora.
>
> Features aimed at ripping, downloading, distributing, or gaining access to protected streaming content are out of scope for the project.

## Installation

### macOS

Install with [Brew](https://brew.sh/):

```sh
brew install --cask nolight132/tap/sonora
```

Or install the [disk image](https://github.com/sonorahq/sonora/releases/latest), which updates itself.

### Linux

#### Arch

Install from the AUR with your AUR helper of choice:

```sh
yay -S sonora-bin
```

Or:

```sh
yay -S sonora
```

#### Flatpak

```sh
flatpak install --user https://sonorahq.github.io/sonora/sonora.flatpakref
```

#### Snap

Install from the [Snap Store](https://snapcraft.io/sonora): 

```sh
sudo snap install sonora
```

#### AppImage

Download from the [latest release](https://github.com/sonorahq/sonora/releases/latest), make it executable and run
it:

```sh
chmod +x sonora-*.AppImage
./sonora-*.AppImage
```

#### Other distributions

Some distributions package Sonora themselves. [Repology](https://repology.org/project/sonora/versions) lists them.

[![Packaging status](https://repology.org/badge/vertical-allrepos/sonora.svg)](https://repology.org/project/sonora/versions)

### Nix

Pick a channel with the input's ref and install `inputs.sonora.packages.${system}.default`:

```nix
inputs.sonora.url = "github:sonorahq/sonora/stable";   # the latest release
inputs.sonora.url = "github:sonorahq/sonora/nightly";  # the nightly
inputs.sonora.url = "github:sonorahq/sonora";          # main
```

Every channel is built for x86_64-linux and aarch64-linux and pushed to a binary cache, and `stable` only moves to a
release once its build is there. Trust the cache and Nix downloads Sonora instead of compiling it:

```nix
nix.settings = {
  extra-substituters = [ "https://sonora.cachix.org" ];
  extra-trusted-public-keys = [ "sonora.cachix.org-1:qbPeDsvZPbwUWHpQS5Oe0bjz5oHAVscHem+MCzwrc9Q=" ];
};
```

Building from source on macOS needs Xcode added to the Nix store, because the shaders compile with Apple's Metal compiler.

Configuration with NixOS or Home Manager is provided by the module under `programs.sonora`.

```nix
{ inputs, ... }: {
  imports = [ inputs.sonora.nixosModules.default ]; # NixOS
  # imports = [ inputs.sonora.homeModules.default ]; # Home Manager
  programs.sonora = {
    enable = true;
    settings = {
      general.provider = "youtube";
      playback.gapless = true;
      appearance.theme = "dark";
    };
  };
}
```

### Windows

#### WinGet

Install with [WinGet](https://github.com/microsoft/winget-cli), which comes with Windows 10 and 11:

```powershell
winget install SonoraHQ.Sonora
```

#### Installer

Download and run the [installer](https://github.com/sonorahq/sonora/releases/latest/download/Sonora-Setup.exe),
or the [ARM installer](https://github.com/sonorahq/sonora/releases/latest/download/Sonora-Setup-arm64.exe)
on Windows on ARM.

#### Portable

Download the latest `windows-msvc.exe` for your architecture from [Releases](https://github.com/sonorahq/sonora/releases/latest).

### Nightly

[Nightly builds](https://github.com/sonorahq/sonora/releases/tag/nightly-build) are available.

```sh
brew install --cask nolight132/tap/sonora-nightly
yay -S sonora-nightly-bin
nix run github:sonorahq/sonora/nightly
```

## Community

Feel free to join our [Discord](https://discord.gg/a8N8Tx23rV) server and [Matrix](https://matrix.to/#/#sonora:nolight.dev) space.
Discord is the primary one, but we do have a Matrix bridge.

## Translations

<!-- i18n:start -->

| Language | Translated | Coverage |
| --- | --- | --- |
| English (`en-US`) | 1967/1967 | 100% |
| Deutsch (`de`) | 1748/1967 | 89% |
| Español (`es`) | 1661/1967 | 84% |
| Català (`ca`) | 1421/1967 | 72% |
| Français (`fr`) | 1388/1967 | 71% |
| Italiano (`it`) | 1388/1967 | 71% |
| Bahasa Indonesia (`id`) | 1673/1967 | 85% |
| 日本語 (`ja`) | 1777/1967 | 90% |
| 한국어 (`ko`) | 1777/1967 | 90% |
| Русский (`ru`) | 1511/1967 | 77% |
| Українська (`uk`) | 1490/1967 | 76% |
| Polski (`pl`) | 1388/1967 | 71% |
| Čeština (`cs`) | 1488/1967 | 76% |
| Português (Brasil) (`pt-BR`) | 1388/1967 | 71% |
| Português (Portugal) (`pt-PT`) | 1388/1967 | 71% |
| 简体中文 (`zh-CN`) | 1388/1967 | 71% |
| 繁體中文 (`zh-TW`) | 1658/1967 | 84% |
| Türkçe (`tr`) | 1679/1967 | 85% |
| Shqip (`sq`) | 1388/1967 | 71% |
| Tiếng Việt (`vi`) | 1388/1967 | 71% |
| فارسی (`fa`) | 1714/1967 | 87% |

<!-- i18n:end -->

## Star History

<a href="https://www.star-history.com/?repos=sonorahq%2Fsonora&type=date&logscale=&legend=top-left">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=sonorahq/sonora&type=date&theme=dark&legend=top-left" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=sonorahq/sonora&type=date&legend=top-left" />
   <img alt="Star History Chart" src="https://api.star-history.com/chart?repos=sonorahq/sonora&type=date&legend=top-left" />
 </picture>
</a>

## Credits

Sonora is built with the help of some incredible open-source projects, including:

- [Zed](https://github.com/zed-industries/zed) — a wonderful editor (~~ab~~)used by all core team members. Conveniently provides `gpui` — their native Rust rendering stack.
- [yt-dlp](https://github.com/yt-dlp/yt-dlp) — certain YouTube ideas implemented in [ytmusic-rs](https://github.com/sonorahq/ytmusic-rs) :)

## Code signing policy

Free code signing provided by [SignPath.io](https://signpath.io), certificate by [SignPath Foundation](https://signpath.org).

The Windows executable and installer are built by GitHub Actions from this repository and are not
signed yet. The macOS app and disk image are built the same way, signed with Sonora's Developer ID
certificate and notarized by Apple.

- Authors: [members of sonorahq](https://github.com/orgs/sonorahq/people)
- Reviewers: [members of sonorahq](https://github.com/orgs/sonorahq/people)
- Approver: [@nolight132](https://github.com/nolight132)

What Sonora sends over the network, and to whom, is described in the
[privacy policy](docs/PRIVACY.md).

## License

Copyright (C) 2026 Sonora Contributors.

Sonora is free software, released under the [GNU General Public License version
3 or later](COPYING).

Sonora is an unofficial client.

The binary also embeds the [Inter](https://github.com/rsms/inter) typeface (SIL
Open Font License 1.1) and four interchangeable icon sets:
[Lucide](https://lucide.dev) (ISC), [Iconoir](https://iconoir.com) (MIT),
[Remix Icon](https://remixicon.com) 4.8.0 (Apache 2.0) and the
[Solar](https://www.figma.com/community/file/1166831539721848736) Linear set
(CC BY 4.0, by 480 Design). Each pack keeps its licence beside its files in
`assets/icons`. [`docs/THIRD-PARTY.md`](docs/THIRD-PARTY.md) lists every bundled dependency.
