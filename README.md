# Rotium

A lightweight, pixel-styled terminal music client written in Rust for Linux.

Rotium plays audio through a headless `mpv` instance controlled over a Unix
socket JSON IPC, searches and imports media with `yt-dlp`, fetches synchronized
lyrics from LRCLIB, and optionally scrobbles to Last.fm.

## Features

- Retro TUI built with Ratatui and `tui-big-text` (Unicode half-block / pixel art)
- Catppuccin Mocha palette by default, with automatic Kitty theme synchronization
  (including transparent backgrounds when Kitty uses `background_opacity < 1`)
- Tabs: Library/Queue, Search, Lyrics, Import, Settings
- YouTube search (`yt-dlp ytsearch15:`) and YouTube playlist import
- Spotify public playlist import and CSV playlist import
- Background audio caching to `~/.cache/rotium/audio/<video_id>.opus`
- Synchronized LRC lyrics from [LRCLIB](https://lrclib.net)
- Last.fm `track.updateNowPlaying` and scrobbling at 50% duration or 4 minutes
- Persistent library, playlists, lyrics, and history in SQLite

## Dependencies

Runtime:

- `mpv`
- `yt-dlp`
- `ffmpeg` (required by `yt-dlp` for Opus extraction)

Build:

- Rust (edition 2024) and Cargo

## Installation (Arch Linux / AUR)

Once published on the AUR:

```bash
paru -S rotium
# or
yay -S rotium
```

## Build from source

```bash
git clone https://github.com/maslokaputt/rotium.git
cd rotium
cargo build --release --locked
./target/release/rotium
```

## Configuration

Rotium follows the XDG Base Directory specification:

- Config: `~/.config/rotium/config.toml` (created when saving settings in the TUI)
- Data: `~/.local/share/rotium/rotium.db`
- Cache: `~/.cache/rotium/audio/`

Kitty theme synchronization is enabled by default (`kitty_theme_sync = true`).
When `~/.config/kitty/kitty.conf` exists, Rotium reads colors (`foreground`,
`background`, `selection_background`, `color0`-`color15`, including `include`
directives). If Kitty defines `background_opacity` below `1.0` or a transparent
background, Rotium uses the terminal background (`Color::Reset`).

Last.fm credentials can be entered in the Settings tab:

```toml
[lastfm]
api_key = "..."
api_secret = "..."
session_key = "..."
```

## Keybindings

Global:

- `1`-`5` / `Tab` / `Shift+Tab` — switch tabs
- `Space` — pause/resume
- `Left` / `Right` — seek ±5 seconds
- `+` / `-` — volume up/down
- `q` — quit

Library/Queue (`1`):

- `h` / `l` — focus queue / library
- `j` / `k` — move selection
- `Enter` — play
- `a` — add to queue
- `d` — remove from queue (queue focused)
- `r` — reload library

Search (`2`):

- `i` — edit query
- `Enter` — search (while editing) or play selected result
- `j` / `k` — move selection
- `a` — add to queue

Lyrics (`3`):

- `j` / `k` — scroll
- `c` — center on active line
- `r` — refetch lyrics

Import (`4`):

- `m` — switch mode (YouTube / Spotify / CSV)
- `i` — edit source
- `Enter` — import or play selected
- `j` / `k` — move selection
- `a` — add to queue

Settings (`5`):

- `j` / `k` — move selection
- `Enter` / `Space` — edit or toggle
- `Esc` — cancel editing

## License

MIT — see [LICENSE](LICENSE).
