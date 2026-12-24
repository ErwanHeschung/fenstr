<a id="readme-top"></a>

<div align="center">

<img src="assets/logo/png/fenstr-256.png" alt="Fenstr logo" width="120" />

# Fenstr

**A light, GPU-rendered terminal for Linux that shows you every terminal at once.**

Open a second terminal and a sidebar appears with a live preview of each one,<br>
and a badge that says which one is working, waiting for you, failed or is done.

[![CI](https://github.com/ErwanHeschung/fenstr/actions/workflows/ci.yml/badge.svg)](https://github.com/ErwanHeschung/fenstr/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/ErwanHeschung/fenstr?logo=github)](https://github.com/ErwanHeschung/fenstr/releases/latest)
[![Rust](https://img.shields.io/badge/Rust-2024-000000?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![gpui](https://img.shields.io/badge/UI-gpui%200.3-8B5CF6)](https://crates.io/crates/gpui)
[![Platform](https://img.shields.io/badge/platform-Linux%20(Wayland%20%7C%20X11)-FCC624?logo=linux&logoColor=black)](#getting-started)
[![Status: experimental](https://img.shields.io/badge/status-experimental-orange)](#readme-top)
[![License: MIT](https://img.shields.io/badge/License-MIT-A374F5.svg)](LICENSE)

[Trailer](#why-fenstr) · [Features](#features) · [Performance](#performance) · [Getting Started](#getting-started) · [Usage](#usage) · [Configuration](#configuration) · [Architecture](#architecture)

<br />

<img src="docs/images/hero.webp" alt="Fenstr with five terminals: the sidebar shows live previews with badges (waiting for an answer, exit 128, done), the visible terminal shows fastfetch, and the title bar says 2 need you" width="100%" />

</div>

> [!NOTE]
> **Fenstr is experimental.** It is developed and tested on Ubuntu (GNOME, Wayland and X11), and it is
> young: Linux only, no tabs or splits on purpose, rough edges expected. Issues and ideas are welcome.

## Why Fenstr

When an AI agent writes code in one terminal, a dev server runs in another and a deploy waits in a third,
the question is always the same: *which one needs me?* Tabs hide the answer, and tiling makes every
terminal too small to read.

Fenstr keeps one terminal on screen, full size. The others live in a sidebar as small live copies of
their screens, each with a badge fed by Claude Code's hooks and by the shell itself. The title bar counts
what needs you, and one shortcut takes you there. Close the laptop, reboot, and your terminals come back
where they were.

<p align="center">
  <a href="docs/media/fenstr-trailer.mp4"><img src="docs/images/trailer.webp" alt="Fenstr trailer, 48 seconds: four agents in four windows, one silently waiting for an answer, then all of them live in one Fenstr window" width="100%" /></a>
  <br />
  <sub>▶ <a href="docs/media/fenstr-trailer.mp4">Watch the 48-second trailer</a></sub>
</p>

## Features

- **Live previews.** With two terminals or more, the sidebar shows each one as it is right now: the real
  rendering scaled down (text, colors, prompt, cursor, background image), not an icon.
- **Status badges.** *Running*, *Waiting*, *Exit 128*, *Done*. They come from
  [Claude Code hooks](#claude-code) (a permission prompt, a finished answer), from the shell (each
  command's exit code), and from programs' desktop notifications (OSC 9 / OSC 99). A failing or waiting
  terminal tints its border; one you are not looking at can send a desktop notification.
- **Needing you.** The title bar shows `1 waiting`, `2 failed` or `3 need you`; click it or press
  `ctrl+shift+a` to jump to the next one.
- **Overview.** `ctrl+tab` shows every terminal as a large live preview, with its number and status.
- **Restore after a reboot.** Each terminal comes back in its folder. A Claude Code session is resumed,
  a dev server from your list runs again, and any other command is typed at the prompt for you to rerun
  with Enter. Nothing runs that you did not allow.
- **Looks good with no config.** Catppuccin Mocha, JetBrains Mono Nerd Font (bundled), a smooth cursor,
  a [starship](https://starship.rs) prompt (bundled config) if starship is installed, and a window that
  turns translucent with one line (`background_opacity 0.85`, as in these screenshots).
- **Background image** with its own opacity and tint, behind the text.
- **Audio visualizer** (opt-in). Faint bars behind the text follow the music your computer plays.
- **Search** the history (`ctrl+shift+f`), with every match highlighted and a `3/17` counter.
- **Links.** URLs, OSC 8 hyperlinks and file paths that exist (with `:line:col`). Hover to see them,
  ctrl+click to open: files open in your editor at the line.
- **Drag and drop.** Drop files from the file manager onto the terminal to paste their paths
  (quoted when needed). In Claude Code, a dropped image becomes an attachment.
- **Prompt navigation.** Jump between commands (`ctrl+shift+up/down`) and copy what the last one printed
  (`ctrl+shift+g`).
- **kitty-style configuration.** The same `key value` syntax, and kitty themes load unchanged. On first
  start Fenstr offers to copy your kitty font, colors and window settings. It never reads kitty's files
  after that.
- **Light.** Idle costs nothing: no timers, no redraws. See [Performance](#performance).

<table>
  <tr>
    <td width="50%"><img src="docs/images/overview.webp" alt="The overview: five terminals as large live previews in a grid, with their status, title and number" /></td>
    <td width="50%"><img src="docs/images/bgimage.webp" alt="A terminal with a moonlit mountain image behind the text, showing a git log" /></td>
  </tr>
  <tr>
    <td align="center"><sub><b>Overview</b> (<code>ctrl+tab</code>): every terminal, live, with its status</sub></td>
    <td align="center"><sub><b>Background image</b> with opacity and tint, text stays readable</sub></td>
  </tr>
</table>

<div align="center">
  <img src="docs/images/visualizer.webp" alt="The audio visualizer: bars behind the terminal text rising and falling with the music" width="100%" />
  <sub><b>Audio visualizer</b> (opt-in): bars behind the text that move with the sound, and cost nothing when it is silent</sub>
</div>

<br />

<table>
  <tr>
    <td width="58%"><img src="docs/images/search-detail.webp" alt="The search bar at the top right of the terminal with 9/9 matches of session highlighted in the test output" /></td>
    <td width="42%">
      <img src="docs/images/links-detail.webp" alt="A URL in the terminal underlined on hover, with a Ctrl+click to open hint under it" /><br /><br />
      <img src="docs/images/restore-detail.webp" alt="The restore dialog: Claude Code resumed, npm run dev runs again, ./deploy.sh typed for you to rerun" />
    </td>
  </tr>
  <tr>
    <td align="center"><sub><b>Search</b> the whole history, matches highlighted</sub></td>
    <td align="center"><sub><b>Links</b> on hover · <b>restore</b> at startup, nothing runs unasked</sub></td>
  </tr>
</table>

<p align="right">(<a href="#readme-top">back to top</a>)</p>

## Performance

Measured on an Intel Core Ultra 7 155H laptop, Ubuntu 24.04, GNOME, release build, against kitty with its
default settings (`kitty --config NONE`) in the same session.

| | Fenstr | kitty |
|:-|:-|:-|
| Idle, nothing changing | **0 frames, ~0 % CPU** | |
| Full-screen TUI redrawing at 60 fps (1800×1000) | **18 %** of a core | 28 % |
| Key to pixels (PTY write → painted, median, Wayland) | **1.1 ms** | |
| `cat` of 30 MB of colored output | **0.28 s** | 0.67 s |
| `cat` of 50 MB of plain text | 0.55 s | **0.42 s** |
| Memory (private, one terminal) | **29 MB** | 50 MB |
| Live previews in the sidebar | **0.2 %** of the UI thread | |
| Audio visualizer while music plays (30 fps) | ~6 % CPU, **0 %** when silent | |

How it gets there:

- **Text is painted per cell from a glyph cache.** Each distinct character is shaped once; the UI thread
  never shapes a whole row (that alone was 6–7 ms per frame for a busy TUI).
- **Nothing animates for nothing.** The terminal and each preview are cached views: a frame drawn for
  something else reuses their last paint. Previews refresh only when their terminal prints, a few times a
  second at most.
- **Resizes are debounced while you drag** the window edge, so the history is not reflowed 60 times a
  second (99 → 9 reflows for a 2 s drag).
- **Startup loads only the GPU drivers that matter**: a sleeping discrete GPU is not woken up (1.5 s saved
  on hybrid laptops), and GL is skipped when Vulkan is certain (143 → 118 MB resident).

Plain-text throughput is bounded by `alacritty_terminal`'s per-character parser; colored output, which is
most of what real programs print, is 2.4× faster than kitty.

<p align="right">(<a href="#readme-top">back to top</a>)</p>

## Getting Started

### Install a release

Download the latest build from the [releases page](https://github.com/ErwanHeschung/fenstr/releases/latest).
It runs on any x86_64 Linux with glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36 and later).

**Debian, Ubuntu** — the `.deb` installs `fenstr`, its desktop entry and its icons:

```bash
sudo apt install ./fenstr_*_amd64.deb
```

**Any distribution** — the tarball installs for your user only, no sudo:

```bash
tar xzf fenstr-*-x86_64-linux.tar.gz
cd fenstr-*-x86_64-linux
./scripts/install.sh            # ~/.local/bin/fenstr + app grid entry; --uninstall removes it
```

Optional, picked up when present: [starship](https://starship.rs) for the prompt, PipeWire's `pw-record`
for the audio visualizer, `notify-send` for desktop notifications.

### Build from source

Prerequisites: [Rust](https://www.rust-lang.org/tools/install) stable (edition 2024) and the libraries gpui
links against:

```bash
sudo apt install pkg-config libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
  libx11-xcb-dev libxcb1-dev libvulkan-dev libfontconfig-dev libfreetype-dev
```

A Vulkan driver is needed at runtime (`mesa-vulkan-drivers` on Intel and AMD).

```bash
git clone https://github.com/ErwanHeschung/fenstr.git
cd fenstr
./scripts/install.sh            # builds in release mode and installs for your user
```

Or run it in place with `cargo run --release`.

<p align="right">(<a href="#readme-top">back to top</a>)</p>

## Usage

Fenstr opens as one plain terminal. Everything else appears when you need it.

| Keys | Action |
|:-|:-|
| `ctrl+shift+t` / `ctrl+shift+w` | New terminal / close the terminal |
| `ctrl+shift+right` / `ctrl+shift+left` | Next / previous terminal |
| `ctrl+tab` | Overview of every terminal (again to move, `1`–`9` to open, `esc` to close) |
| `ctrl+shift+a` | The next terminal that needs you: waiting first, then failed, then done |
| `ctrl+shift+f` | Search the history (`enter` older, `shift+enter` newer) |
| `ctrl+shift+up` / `ctrl+shift+down` | Previous / next command prompt |
| `ctrl+shift+g` | Copy what the last command printed |
| `ctrl+shift+c` / `ctrl+shift+v` | Copy / paste |
| `ctrl+equal` / `ctrl+minus` | Bigger / smaller text |
| ctrl+click | Open the link, file or folder under the pointer |

The ⚙ button in the title bar opens the settings file, turns the audio visualizer on or off, and imports
kitty settings.

### Claude Code

```bash
fenstr hooks install
```

adds Fenstr's hooks to `~/.claude/settings.json` (backed up first; your other hooks are kept). Inside
Fenstr, Claude Code then tells each terminal's badge when it is working, when it asks for a permission
and when it is done; outside Fenstr the hooks do nothing. Its session id is saved too, so a restore runs
`claude --resume` in the right folder.

### Shell integration

bash, zsh and fish get it automatically, without touching your dotfiles: Fenstr starts them with its own rc
files, which load yours first. That is what reports the current folder, each command and its exit code
(OSC 7 and OSC 133). Other shells work, with fewer features.

<p align="right">(<a href="#readme-top">back to top</a>)</p>

## Configuration

Fenstr needs no configuration. To change something, `fenstr config init` writes the commented defaults to
`~/.config/fenstr/fenstr.conf` (or use ⚙ → *Edit settings file*). The file uses kitty's syntax, is
reloaded when saved, and only needs the lines you change:

```conf
# Appearance
font_family               JetBrainsMono Nerd Font Mono
font_size                 12
background_opacity        0.85
background_image          ~/Pictures/dusk.png
background_image_layout   cscaled          # tiled | scaled | centered | cscaled
background_tint           0.35
window_border_radius      8
cursor_trail              yes
include                   themes/tokyo-night.conf   # kitty themes load unchanged

# Behavior
restore_on_startup        ask              # yes | no | ask
restore_auto              npm run dev; pnpm dev; vite; docker compose up; tail -f
notify_desktop            yes
open_file_with            auto             # or: code --goto {file}:{line}:{col}
audio_visualizer          no

# Keys (Fenstr actions; everything else goes to the terminal)
map ctrl+shift+t          new_terminal
map ctrl+tab              overview
```

Other commands: `fenstr config path` prints where the file is, and `fenstr config import-kitty` copies your
kitty font, colors and window settings again.

Saved sessions live in `~/.local/state/fenstr/session.json` (mode 0600). Commands typed with a leading
space are not saved, and chained commands (`;`, `&&`, `|`, `$(…)`) never rerun by themselves.

<p align="right">(<a href="#readme-top">back to top</a>)</p>

## Architecture

```
src/
├── main.rs              startup, window, CLI (config, hooks)
├── gpu.rs               which GPU drivers Fenstr's process loads
├── chrome.rs            the translucent window surface and the terminal card
├── app/                 terminals, sidebar, overview, settings, restore, "needing you"
├── terminal/            the terminal itself, free of UI types where it can be
│   ├── session.rs       PTY + alacritty_terminal grid + status
│   ├── pty.rs           shell process, reader thread, /proc info
│   ├── view.rs          the grid painted with gpui (view/miniature.rs: the same, scaled down)
│   ├── view/cell_text.rs  glyph cache: each character shaped once
│   ├── search.rs · links.rs · prompts.rs · cursor.rs · glyphs.rs · resize.rs
├── status/              status model, hook socket, OSC 7 / 133 / 9 / 99 parsing
├── shell/               injected rc files for bash, zsh and fish
├── persist/             session snapshots and the restore policy
├── config/              kitty-syntax parser, themes, keymap, kitty import
└── audio/               pw-record capture, FFT bands, bar motion, the bars view
```

- **Rendering.** [`alacritty_terminal`](https://crates.io/crates/alacritty_terminal) parses and keeps the
  grid; Fenstr paints it with [gpui](https://crates.io/crates/gpui) (Vulkan, through wgpu). Box-drawing
  and Powerline characters are drawn as shapes, so prompt segments join without seams.
- **Threads.** One reader thread per terminal feeds the grid and wakes the UI at most once per frame. The
  UI thread never waits on a PTY.
- **Status.** Claude Code's hooks run `fenstr hook`, which sends one line to a Unix socket owned by the
  window (mode 0600, unknown sessions rejected). Nothing received is ever executed.

### Development

```bash
cargo test                       # 160+ tests: parser, restore policy, status, OSC, search, links…
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

CI runs these on every push and pull request. Pushing a tag such as `v0.2.0` (matching `Cargo.toml`)
builds the release: tests, the binary, a tarball, a `.deb` and checksums, published on GitHub. The
working notes for contributors and coding agents, with measurements, are in [CLAUDE.md](CLAUDE.md).

<p align="right">(<a href="#readme-top">back to top</a>)</p>

## Known Limitations

- Linux only (Wayland first, X11 second). The terminal core is portable, the rest is not tested elsewhere.
- No tabs or splits, by design: one terminal on screen, the others in the sidebar.
- No kitty graphics protocol, no ligatures beyond what the font renderer does.
- A blurred background needs a compositor that offers it (KDE); GNOME gets plain transparency.
- On X11, gpui draws on a fixed timer, so input latency is ~8 ms instead of ~1 ms on Wayland.

## License

Distributed under the MIT License. See [LICENSE](LICENSE). The bundled JetBrains Mono Nerd Font is under
the SIL Open Font License ([assets/fonts/OFL.txt](assets/fonts/OFL.txt)).

## Acknowledgments

- [alacritty_terminal](https://github.com/alacritty/alacritty) for the terminal emulation.
- [gpui](https://crates.io/crates/gpui) by Zed Industries, and [gpui-component](https://github.com/longbridge/gpui-component).
- [Catppuccin](https://catppuccin.com) for the palette, [JetBrains Mono](https://www.jetbrains.com/lp/mono/)
  and [Nerd Fonts](https://www.nerdfonts.com) for the font, [starship](https://starship.rs) for the prompt.
- [kitty](https://sw.kovidgoyal.net/kitty/) for the configuration format, and
  [cava](https://github.com/karlstav/cava) for the way the visualizer reads music.

<p align="right">(<a href="#readme-top">back to top</a>)</p>
