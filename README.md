<p align="center">
  <img src="assets/ytmusic.svg" alt="YTMusic icon" width="128" height="128" />
</p>

<h1 align="center">YTMusic</h1>

<p align="center">
  A fast, native, GPU-accelerated desktop player for YouTube Music written in Rust.
</p>

<p align="center">
  <a href="https://github.com/ryanbarlow97/YTMusic/actions/workflows/ci.yml">
    <img src="https://github.com/ryanbarlow97/YTMusic/actions/workflows/ci.yml/badge.svg" alt="CI" />
  </a>
  <a href="https://github.com/ryanbarlow97/YTMusic/releases">
    <img src="https://img.shields.io/github/v/release/ryanbarlow97/YTMusic?display_name=tag" alt="Latest Release" />
  </a>
  <a href="LICENSE">
    <img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT License" />
  </a>
</p>

---

## Highlights

- **Native GPU-Accelerated UI** — Built with [Iced](https://iced.rs/) and `wgpu` custom WGSL fluid-light shaders, responsive desktop layout, and idle-aware frame scheduling.
- **OKLCH Artwork-Adaptive Themes** — Perceptually balanced Dark and Light palettes dynamically derived from the active track's album artwork, plus automatic system theme detection. A CSS file of your own can set the colours.
- **Pure-Rust Audio & DSP Engine** — Decodes streams directly with `symphonia` + `cpal` (no browser runtime or external audio daemon), featuring:
  - Songs that follow one another without a pause, streamed ones too, and an optional crossfade
  - 10-band parametric equaliser with built-in and custom presets
  - Loudness normalization & soft-knee safety limiter
  - WSOLA pitch-locked playback speed control
  - Cubic low-volume curve for fine quiet listening
  - Speaker fill for surround setups (Windows and macOS)
  - A–B loop markers and sleep timer
  - Live 48-band FFT vinyl visualizer & sub-bass beat response
- **Synchronized Lyrics & Lyric Cards** — Timed lyric playback with automatic studio-song alignment, which lines them up with music videos by the marks of [SponsorBlock](https://sponsor.ajay.app/), manual timing nudge controls, and a PNG lyric card exporter.
- **Skips What Is Not Music** — Jumps over spoken intros, skits and credits in music videos where the SponsorBlock community has marked them (off by default).
- **Offline Library & Downloads** — Download individual tracks, albums, and playlists locally with full Offline Mode support and SQLite-backed library caching.
- **Drag and Drop** — Drag any song onto a playlist in the sidebar, onto "New playlist", or between the songs of the queue.
- **Accounts** — Switch between the accounts and channels of your Google session from the avatar menu, or open the YouTube Music page in a window of its own (needs a Chromium-based browser).
- **Listening History & Analytics** — Track play history, top artists/tracks, listening streaks, and total time with a dedicated podcast filter.
- **Floating Miniplayer** — Compact always-available miniplayer window with artwork or the music video, transport controls, and quick access back to the main window.
- **Play on Other Devices** — Send the music to a Chromecast, or to a TV or speaker that works like one, from a button in the player (turn it on under **Settings → Connections**). The device fetches the songs from YouTube itself, so the equaliser, loudness, speed, loop and crossfade do not apply there, and live stations and offline mode only play on the computer.
- **Native Cross-Platform OS Integrations**:
  - System media controls: MPRIS (Linux), SMTC (Windows), and MediaRemote (macOS), with shuffle and repeat on Linux and Windows
  - Track progress on the taskbar or dock, and playback buttons on the Windows taskbar
  - `ytmd://` links (Linux and Windows)
  - System tray integration & native desktop notifications
  - Discord Rich Presence
  - Last.fm scrobbling & Now Playing updates
  - Configurable OS-wide global hotkeys (Windows, macOS, Linux/X11)
  - Launch on boot support
  - Optional companion server for apps such as a Stream Deck, compatible with version 1 of the YTMDesktop API (port 9863, each app has to be allowed once), and the local `ytmdesktop-ipc` socket or pipe that tells programs on this computer what plays

## Architecture

YTMusic is organized as a seven-crate Cargo workspace (`edition = "2024"`):

| Crate | Responsibility |
| --- | --- |
| [`ytmusic-core`](crates/ytmusic-core) | YouTube Music Innertube API client, response parsers, stream resolution, SQLite storage, offline downloads manager, timed lyrics & SponsorBlock helpers, player/queue state, and configuration/keyring storage. |
| [`ytmusic-audio`](crates/ytmusic-audio) | Pure-Rust audio decoding (`symphonia`) and playback (`cpal`), 10-band parametric EQ, WSOLA time-stretching, loudness normalization, 48-band FFT analyzer, and music videos through `ffmpeg`. |
| [`ytmusic-auth`](crates/ytmusic-auth) | Cross-platform Google / YouTube Music session authentication: native browser cookie import, Netscape cookie jar support, and optional one-shot WebView sign-in. |
| [`ytmusic-cast`](crates/ytmusic-cast) | Finds Chromecasts and devices like them on the network, and plays songs on them. |
| [`ytmusic-integrations`](crates/ytmusic-integrations) | OS media controls (MPRIS/SMTC/MediaRemote), system tray, desktop notifications, Discord Rich Presence, Last.fm scrobbling, global hotkeys, launch-on-boot, update checks, and the optional Companion HTTP/WebSocket API. |
| [`ytmusic-ui`](crates/ytmusic-ui) | Iced views, shell navigation, OKLCH theming, WGSL shaders, custom canvas visualizers, lyric card exporter, command palette, overlays, and the floating Miniplayer window. |
| [`ytmusic-app`](crates/ytmusic-app) | Executable entrypoint (`ytmusic`) wiring UI state, reactive subscriptions, background services, audio engine, and OS integrations together. |

## Installation

### Prebuilt Releases

Download the latest archive for your platform from the [Releases](https://github.com/ryanbarlow97/YTMusic/releases) page and verify its checksum against `SHA256SUMS.txt`:

- **Linux (`x86_64`)**: `ytmusic-linux-x86_64.tar.gz` (includes `ytmusic`, `assets/ytmusic.desktop`, and `assets/ytmusic.svg`)
- **Windows (`x86_64`)**: `ytmusic-windows-x86_64.zip`
- **macOS (Apple Silicon / Intel)**: `ytmusic-macos-aarch64.tar.gz` / `ytmusic-macos-x86_64.tar.gz`

Later versions install themselves. Turn that off in **Settings → About**, and the app only tells you about them.

To install the desktop launcher and icon on Linux after extracting:

```bash
tar -xzf ytmusic-linux-x86_64.tar.gz
cd ytmusic-linux-x86_64
install -Dm755 ytmusic ~/.local/bin/ytmusic
install -Dm644 assets/ytmusic.desktop ~/.local/share/applications/ytmusic.desktop
install -Dm644 assets/ytmusic.svg ~/.local/share/icons/hicolor/scalable/apps/ytmusic.svg
```

### Building from Source

YTMusic builds cleanly with a standard Rust stable toolchain and **requires zero `cmake`** on any platform (TLS uses `native-tls`, SQLite is compiled directly via `cc`, audio codecs are pure Rust via `symphonia`, and Linux desktop integrations use pure-Rust D-Bus).

#### Prerequisites

- **All platforms**: [Rust](https://rustup.rs/) (stable toolchain supporting Rust 2024 edition)
- **Linux (Debian / Ubuntu)**:
  ```bash
  sudo apt-get update
  sudo apt-get install -y \
    pkg-config \
    libasound2-dev \
    libssl-dev \
    libxkbcommon-dev \
    libwayland-dev \
    libx11-dev \
    libxrandr-dev \
    libxi-dev \
    libxcursor-dev \
    libdbus-1-dev
  ```
- **Windows**: Visual Studio Build Tools (C++ / MSVC toolchain). System TLS (SChannel), WASAPI, DirectX/Vulkan, and WebView2 are built in.
- **macOS**: Xcode Command Line Tools (`xcode-select --install`). System TLS (Security), CoreAudio, Metal, and WKWebView are built in.

#### Build & Run

```bash
git clone https://github.com/ryanbarlow97/YTMusic.git
cd YTMusic
cargo build --release --bin ytmusic
./target/release/ytmusic
```

For running tests in headless environments without a system keyring/Secret Service prompt:

```bash
YTMUSIC_NO_KEYRING=1 cargo test --workspace
```

### Optional Runtime Tools

YTMusic works out of the box for direct audio streaming and offline downloads without external binaries. Two optional tools unlock extra capabilities when installed on your `PATH`:

- **`yt-dlp`** *(optional)* — Provides fallback stream resolution for restricted tracks and enables automatic cookie import from Chromium-family browsers.
- **`ffmpeg`** *(optional)* — Shows music videos. Without it only their sound plays.

## Your Own Colours

Turn on **Settings → Look → Your own stylesheet** and choose a CSS file. It reloads when you save it. These variables count, for both themes or for one of them:

```css
:root { --accent: #7cf; }
:root[data-scheme="dark"] { --ground: #101418; --well: #0a0d10; }
:root[data-scheme="light"] { --ground: oklch(0.97 0.01 230); }
```

The others are `--raise`, `--raise-2`, `--ink`, `--ink-2`, `--ink-3`, `--on-accent`, `--glow` and `--danger`. Everything else in the file is ignored.

## Keyboard Shortcuts

Press `?` anywhere in the app to open the interactive shortcut sheet. OS-wide global hotkeys can also be configured under **Settings → Shortcuts**.

| Category | Shortcut | Action |
| --- | --- | --- |
| **Playback** | `Space` | Play or pause |
| | `Ctrl+←` / `Ctrl+→` | Previous / next track |
| | `Shift+←` / `Shift+→` | Back / forward 10 seconds |
| | `Ctrl+↑` / `Ctrl+↓` | Volume up / down |
| | `M` | Mute |
| | `S` | Shuffle |
| | `R` | Repeat |
| | `Alt+L` | Like this track |
| | `[` / `]` / `\` | Loop start / loop end / clear loop |
| **Getting around** | `Ctrl+K` or `/` | Search |
| | `Ctrl+P` | Command palette |
| | `Ctrl+F` | Filter this page |
| | `Alt+←` / `Alt+→` / `Alt+Home` | Back / forward / home |
| | `P` / `Q` / `L` | Now playing / up next / lyrics |
| | `F` | Full screen player |
| | `Shift+F` or `F11` | Fill the screen |
| | `E` | Sound and sleep timer |
| | `Tab`, then `←` / `→` | Move the edge of the sidebar |
| | `Ctrl+,` | Settings |
| | `?` | This list |
| | `Esc` | Close what is on top |

## Commands

These act on the app that is already running, for scripts and for the keys of your desktop:

| Command | Action |
| --- | --- |
| `ytmusic --toggle-window` | Bring the window to the front, or put it away if it is there |
| `ytmusic --miniplayer` | Open the miniplayer, or put it away |
| `ytmusic --like` | Like the current song, or take the like back |
| `ytmusic --play-pause`, `--next`, `--previous` | Control playback without opening a window |
| `ytmusic --start-hidden` | Start in the tray, without a window (Linux and Windows) |

If YTMusic is not running, the window and miniplayer commands start it, and those for the song end with an error.

Wayland does not let apps have global hotkeys of their own. On KDE Plasma 6.1 or later, open **System Settings → Keyboard → Shortcuts**, add a command such as `ytmusic --toggle-window`, and give it a key.

## License

YTMusic is open-source software licensed under the [MIT License](LICENSE).

Copyright © 2026 Ryan Barlow.
