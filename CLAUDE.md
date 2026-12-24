# Fenstr — project guide for coding agents

Fenstr is a lightweight, GPU-rendered terminal app for Linux, written in Rust with GPUI.
It opens as a single plain terminal. As soon as a second terminal is opened, a left
sidebar appears with a **live thumbnail per terminal**, each carrying a **status badge**
(processing / awaiting input / error / done). Clicking a thumbnail shows that terminal.
Sessions can be **saved and restored after a reboot** (cwd, running command, Claude Code
session).

Binary name: `fenstr`. Crate name: `fenstr`.

---

## 1. Goals and non-goals

### Goals (v1)
- Single window. One terminal by default, sidebar hidden.
- `+` button and shortcut (`ctrl+shift+t`) add a terminal; the sidebar appears with ≥2 terminals.
- Sidebar: live thumbnails (scaled-down render of each terminal grid) + status badge.
- Click / keyboard to switch terminals.
- Status detection: Claude Code hooks + OSC 133 exit codes + foreground-process inspection.
- Optional "restore on startup": snapshot terminals on quit, relaunch them on start.
- kitty-like customization: subset of `kitty.conf` syntax, kitty themes compatible.
- Visuals: background color + background image with independent opacities, customizable
  borders, smooth (interpolated) cursor, starship prompt by default.

### Non-goals (do NOT build)
- Splits / tiling layouts, tabs inside terminals.
- kitty kittens, kitty graphics protocol, Python scripting, ligatures beyond what the
  font renderer gives for free.
- Restoring process memory (no CRIU). We restore by *relaunching*, never by checkpointing.
- Windows/macOS support in v1 (keep code portable where cheap, but Linux is the target:
  Wayland first, X11 second).

---

## 2. Stack

| Concern | Choice |
|---|---|
| UI | `gpui` 0.3 + `gpui_platform` 0.3 (boot with `gpui_platform::application()`; **must enable features `wayland`, `x11`**, otherwise GPUI silently runs headless and no window appears) + `gpui-component` 1.0 (title bar, window border, sidebar widgets) |
| Terminal engine | `alacritty_terminal` 0.26 (VT parsing, grid, scrollback, selection) |
| Terminal view | Our own renderer (grid → `canvas`). `gpui-terminal` was evaluated and rejected: it targets gpui 0.2 / alacritty 0.25 |
| OSC 7/133/9/99 | alacritty only handles titles: run a second `alacritty_terminal::vte::Parser` over the same bytes with our own `osc_dispatch` |
| PTY | `portable-pty` 0.9 — foreground pgid via `MasterPty::process_group_leader()` |
| Low-level Unix | `nix` (features: `process`, `signal`) — only for signals (`killpg` on close) |
| Config watch | `notify` |
| Serialization | `serde` + `serde_json` (state), custom parser for `kitty.conf` syntax |
| IPC | Unix domain socket (`tokio` or `std::os::unix::net`) |

**Licensing:** Zed's `terminal` / `terminal_view` crates are GPL. Study the architecture,
**never copy code from them**. GPUI itself is Apache-2.0 and fine to depend on.

Reference projects worth reading (architecture only): Paneflow (GPUI + alacritty_terminal,
session restore), gpui-terminal, seemux / cmux (sidebar + agent notifications).

### System dependencies (Ubuntu/Debian)
```
sudo apt install libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-xcb-dev libvulkan-dev
```
Also needed (usually present): `pkg-config`, `gcc`, `libfontconfig-dev`, `libfreetype-dev`,
`libxcb1-dev`, a Vulkan driver (`mesa-vulkan-drivers`). Rust stable via rustup.

### Window decorations
GNOME on Wayland provides no server-side decorations. Fenstr always uses
`WindowDecorations::Client` with gpui-component's `TitleBar` + `WindowBorder` (drag, resize,
close/minimize/maximize). Blurred background only works where the compositor supports it
(KDE); elsewhere fall back to `Transparent`.

---

## 3. Architecture

```
src/
  main.rs              // app bootstrap, window, global keymap
  gpu.rs               // trims GPU drivers in Fenstr's process: sleeping/absent GPUs, GL
  chrome.rs            // window look: translucent surface, terminal card, theme for widgets
  app.rs               // AppState: Vec<TerminalSession>, active index, sidebar visibility
  terminal/
    session.rs         // TerminalSession: PTY + alacritty Term + metadata + status
    pty.rs             // spawn shell, reader/writer threads, resize, /proc process info
    view.rs            // full-size terminal rendering (grid -> GPUI elements)
    view/miniature.rs  // the same rendering scaled down, for thumbnails
    view/cell_text.rs  // glyph cache: each distinct cell text shaped once, painted per cell
    prompts.rs         // prompt marks in the cells: jump between commands, copy output
    search.rs          // find text in the history: matches, current one, count
    resize.rs          // when a new window size reaches the grid (debounced drags)
    links.rs           // URLs, existing file paths (:line:col), OSC 8 links; how to open
    view/link_hover.rs // hover underline + hint, ctrl+click opens
    view/search_bar.rs // ctrl+shift+f bar at the card's top right
    cursor.rs          // cursor interpolation + trail
    glyphs.rs          // box-drawing / block / Powerline chars as vector shapes
  shell/
    integration.rs     // build env + injected rc files per shell (zsh/bash/fish)
    rc/                // embedded rc templates (include_str!)
  status/
    mod.rs             // Status enum + reducer, next terminal needing you
    socket.rs          // Unix socket server receiving hook events
    osc.rs             // OSC 133 / OSC 7 / OSC 9 / OSC 99 parsing
  persist/
    snapshot.rs        // save/restore SessionSnapshot
    restore.rs         // relaunch policy (auto vs "press Enter to rerun")
  app/
    persist.rs         // save loop, restore (+ "ask" dialog), close confirmation
    settings.rs        // title bar settings menu, kitty import question
    attention.rs       // title bar pill + shortcut to the terminal that needs you
    overview.rs        // ctrl+tab: every terminal as a large live preview in a grid
    shutdown.rs        // SIGTERM/SIGHUP/SIGINT: quit without saving again
  config/
    kitty_conf.rs      // parser for `key value` lines + `include`
    kitty_import.rs    // one-time copy of kitty.conf's appearance into fenstr.conf
    theme.rs           // colors, kitty theme loading
    model.rs           // typed Config struct with defaults
  audio/               // opt-in visualizer behind the text (not in the original milestones)
    capture.rs         // pw-record subprocess + reader thread (no GPUI types)
    spectrum.rs        // two FFTs (4096 bass, 2048 rest) -> log-spaced band loudness
    meter.rs           // autosens, gravity, memory, monstercat smoothing -> 0..1
    eval.rs            // ignored test: old vs new on a sound file, images + numbers
    visualizer.rs      // GPUI view drawing the bars
  sidebar/
    mod.rs             // sidebar view, thumbnails list, + button
    thumbnail.rs       // Thumbnail entity: throttled refresh + canvas paint
    badge.rs
assets/
  fonts/               // bundled JetBrainsMono Nerd Font Mono (+ OFL.txt)
  starship.toml        // embedded default prompt config
  default.conf         // embedded full default config (theme, font, padding, borders)
  fenstr.desktop       // desktop entry (Exec rewritten by the installer)
  logo/                // fenstr.svg (app icon), fenstr-small.svg (solid, <= 32 px),
                       // fenstr-symbol.svg (no background), png/fenstr-<size>.png
scripts/
  install.sh           // per-user install (~/.local/bin + desktop entry + icons), --uninstall;
                       // builds from a checkout, uses the binary next to it in a release tarball
.github/workflows/
  ci.yml               // push/PR: fmt, clippy -D warnings, tests (--locked), shellcheck
  release.yml          // tag vX.Y.Z (= Cargo.toml version): tests, tarball, .deb, SHA256SUMS,
                       // GitHub release. Built on ubuntu-22.04 (glibc 2.35) for older distros
docs/images/           // README visuals (real captures, see "README visuals" below)
docs/media/            // fenstr-trailer.mp4 (48 s), linked from the README through docs/images/trailer.webp
```

**Release:** bump `version` in `Cargo.toml`, commit, push a tag `v<version>`. The `.deb`
comes from `[package.metadata.deb]` (cargo-deb): `$auto` misses what is dlopened at
runtime, so `libvulkan1` and `libwayland-client0` are listed by hand (fonts need no
system library: cosmic-text parses them itself).

**README visuals** are real windows, never mockups: a scratch `HOME` (neutral user,
projects, `.bashrc`), scratch XDG dirs, a session file whose commands are in
`restore_auto` so each terminal runs a real command, `notify_desktop no`. X11 at
`GPUI_X11_SCALE_FACTOR=1.5` (2× makes the window too small in logical pixels), unmaximized
through `_NET_WM_STATE` and resized with `XMoveResizeWindow` (no input injection), then
`xwd -id`: the window is 32-bit with **premultiplied** alpha, so it is laid on a backdrop
with `out = P + B·(1−A)` (glass, rounded corners and gpui's shadow come out right). An
occluded window presents late: wait several seconds before a capture. States that need
keys (search, hover, overview) were driven by temporary env-var hooks, removed after.
The visualizer animation is `ffmpeg -f x11grab -window_id … -draw_mouse 0` saved as raw
(the alpha byte survives), composed per frame, encoded with `libwebp_anim`; the sound is
a synthesized song piped in place of `pw-record`, nothing is played.
The trailer (`docs/media`) uses the same real windows, filmed in a hidden Xephyr (`-noreset`,
`_GTK_FRAME_EXTENTS` advertised on its root so gpui draws its decorations) where XTEST input
is safe; a demo `agent` script drives the badges through `fenstr hook`. The footage is laid
out in 3D by an HTML/CSS timeline rendered frame by frame in headless Chrome, never enlarged
past its own pixels.

**Logo:** two glassy terminal cards, the front one with `>_` (Catppuccin blue → mauve →
pink), on a dark rounded square like GNOME icons; the front card is opaque so depth reads
at small sizes. Below 32 px a solid variant is used (outlines vanish). PNGs are rendered
from the SVGs with headless Chrome; the window's `app_id` `fenstr` matches the desktop
entry, which is how GNOME (Wayland) finds the icon.

### Threading
- One PTY reader thread per session pushes bytes into `alacritty_terminal::Term`
  (behind a mutex / channel), then notifies the GPUI entity to re-render.
- Never block the UI thread on PTY I/O.
- Coalesce renders: at most one repaint per frame per session; thumbnails can refresh at
  a lower rate (e.g. 10 fps) to save GPU.


### Performance (measured; keep it that way)
- **Idle costs nothing:** 0 frames and ~0% CPU with nothing changing. Never animate
  continuously (a spinner redraws the whole window every frame: 13% CPU for as long as
  a dev server runs). The visible terminal and each thumbnail are `cached` views:
  a frame drawn for something else reuses their last paint.
- **Startup:** GPUI enumerates every Vulkan device; on a laptop that wakes a suspended
  discrete GPU (~1.5 s, 2 s → 0.24 s without it). `gpu.rs` sets
  `VK_LOADER_DRIVERS_DISABLE` for sleeping, non-boot GPUs in Fenstr's own process only
  (stripped from terminals; a value the user set is left alone). The same variable
  leaves out the Vulkan drivers of hardware that isn't there (asahi, radeon, virtio…
  on an Intel laptop; llvmpipe is kept as a fallback), and when every awake GPU is
  Intel/AMD/NVIDIA-proprietary with its Vulkan driver installed, EGL gets no vendor
  (`__EGL_VENDOR_LIBRARY_FILENAMES=/dev/null`): GPUI asks wgpu for Vulkan *and* GL and
  would initialize GL for nothing. Together: 143 → 118 MB resident, GPU chosen 21 ms
  sooner. nouveau keeps GL (NVK doesn't drive pre-Turing cards).
- **Cursor trail** costs ~34 ms of CPU per jump (~40 frames, each mostly GPUI's own
  frame work: the grid is ~0.35 ms of it). Splitting the cursor into its own layer
  would need bg / cursor / text as three cached views (the cursor goes between
  backgrounds and text): not worth it.
- **OSC scanner:** skips chunks without `ESC ]` (otherwise it costs 40% of alacritty's
  parsing on escape-heavy output); a test checks every split of a stream gives the same
  events.
- **Text is painted per cell, never shaped per row** (`view/cell_text.rs`). Shaping a
  row costs ~115 µs and GPUI keeps only the previous frame's lines: a full-screen TUI
  redrawing at 60 fps (1800×1000 window) spent 6–7 ms per frame shaping, 53% of a core
  on the UI thread. Now each distinct cell text (char + combining marks, bold/italic) is
  shaped once alone (font fallback, emoji still work) and cached (ASCII: plain array);
  cells paint their glyphs at grid positions on the primary font's baseline. Same
  workload: 17% (kitty: 28%). Text and explicit backgrounds are painted **inside
  `window.paint_layer`**: outside a layer GPUI orders every primitive one by one in a
  bounds tree, which cost 4× the painting itself (2.6 → 1.1 ms per frame).
- **Latency** (internal, PTY write → painted, median): Wayland 1.1 ms (GPUI draws at
  once when no frame is pending); X11 8 ms (GPUI draws on a fixed refresh timer, half a
  period on average; would need a GPUI patch). Measure with a probe writing to the PTY,
  not with simulated keys.
- **Throughput** is bounded by alacritty_terminal's per-char `Term::input` (~100 MB/s
  on plain text: 50 MB in 0.55 s vs kitty's 0.42 s); colored output is 2.4× faster than
  kitty (0.28 s vs 0.67 s for 30 MB). Going further needs a fork with a bulk ASCII path.
- **Resizing is debounced** (`terminal/resize.rs`, like kitty's
  `resize_debounce_time`): a resize reflows the whole history (3–14 ms under the lock
  with 10 000 lines) and makes the program redraw (SIGWINCH). A lone resize applies at
  once; during a drag the grid keeps its size, cut at the padding, until the size has
  been still 60 ms or at most every 250 ms (a 2 s drag: 99 → 9 resizes).
- **Presentation:** GPUI already uses `Mailbox` on Wayland (no queued frame), `Fifo`
  on X11.
- **Where parsing time goes** (50 MB plain text): vte decoding 15 ms,
  `Term::input` per char 398 ms, glue ~70 ms. A bulk ASCII path needs patched vte +
  alacritty_terminal (vendored): estimated 0.48 → ~0.15 s.
- Frame measurements need a visible window: a locked screen or hidden window makes GPUI
  draw at 1 fps.
- Benchmarks (ignored tests): `PERF_FILE=big.txt cargo test --release perf_ -- --ignored
  --nocapture` (parsing alone; PTY path). End to end: a script as `shell` in a scratch
  config that times `cat` of big files, compared with kitty in the same session (battery
  and heat change absolute numbers a lot).
---

## 4. Status model

```rust
enum Status { Idle, Processing, Awaiting, Error(i32), Done }
```

Sources, in priority order:
1. **Claude Code hooks** → Unix socket at `$XDG_RUNTIME_DIR/fenstr-<pid>.sock` (one per
   Fenstr process, so several windows coexist; stale sockets of dead pids are removed).
   Each PTY gets `FENSTR_SESSION_ID=<uuid>`, `FENSTR_SOCKET=<path>` and `FENSTR_BIN` (the
   running binary) in its env. Claude runs `$XDG_DATA_HOME/fenstr/claude-hook.sh`, which does
   nothing outside Fenstr and otherwise runs `fenstr hook`: it reads Claude's stdin JSON and
   sends one line `{"session","event","claude_session_id","cwd","notification_type","message"}`.
   The hook never prints (stdout of `UserPromptSubmit`/`SessionStart` hooks becomes Claude
   context) and always exits 0. Event names checked against code.claude.com/docs/en/hooks:
   - `SessionStart` → Idle (`claude` itself ran as a command, 133;C made it Processing) and
     store `claude_session_id` for restore (fires on resume and `/clear` too)
   - `UserPromptSubmit` → Processing
   - `PermissionRequest`, `Notification` with `notification_type` `permission_prompt`,
     `elicitation_dialog`, `elicitation_url_dialog`, `agent_needs_input`, and `StopFailure`
     → Awaiting (`idle_prompt` is ignored: nothing new to show)
   - `PostToolUse` → back to Processing if Awaiting (the permission was answered)
   - `Stop`, `Interrupt` → `Done` if the terminal is not the one on screen, `Idle` if it is
   - `SessionEnd` → clear `claude_session_id`
2. **OSC 133** (emitted by our injected rc files): command start / end + exit code.
   Non-zero exit → `Error(code)`.
3. **OSC 9 / OSC 99** desktop notifications → Awaiting badge.
4. **Fallback heuristics** for any program: output activity → Processing, silence > N s
   with a foreground process → possibly Awaiting. Keep these clearly marked as heuristics.

Reducer rules: `Done` becomes `Idle` when the user switches to that terminal. OSC 133 exit
code 0 follows the same rule as `Stop` (Done if not on screen, else Idle). `Error` stays until
the next command starts (OSC 133;C or `UserPromptSubmit`).

"On screen" = the active terminal in a focused window. Badges show on the sidebar entry
(dot / bell / exit code / check; no animated spinner, see Performance). Awaiting/Error tint the entry's border (and the terminal's
own border when it is the visible one). When it happens off screen, a desktop notification
is sent via `notify-send` (`notify_desktop`, default yes).

**Needing you** (added after M8): while another terminal waits for an answer or failed, a
pill in the title bar counts them (`1 waiting`, `2 failed`, `3 need you`), colored like
the most urgent. Clicking it or `ctrl+shift+a` (`next_needing_you`) shows the next one:
Awaiting first, then Error, then Done, nearest after the current one, wrapping around.

Ship the hook script + a `fenstr hooks install` subcommand that merges the hook entries
into `~/.claude/settings.json` (merge, never overwrite existing hooks; back up first).
Unit-test the merge against a settings file that already has an unrelated hook (e.g.
`PreToolUse` → `rtk hook claude` with matcher `Bash`): it must survive untouched.

---

## 5. Shell integration

Default shell: user's `$SHELL`, fallback `/bin/bash`. Configurable via `shell`.
Never modify the user's dotfiles. Inject via:

- **zsh**: `ZDOTDIR=$XDG_DATA_HOME/fenstr/zsh`. That dir contains `.zshenv`, `.zprofile`,
  `.zshrc` that each source the user's original file first (respect the original
  `ZDOTDIR` if set, else `$HOME`), then add Fenstr hooks.
- **bash**: `bash --rcfile $XDG_DATA_HOME/fenstr/bashrc -i` (sources `~/.bashrc`;
  don't use login mode).
- **fish**: `fish -C 'source $XDG_DATA_HOME/fenstr/init.fish'`.
- Anything else: launch as-is, no integration (terminal still works, fewer features).

Injected rc files do, in order:
1. Source user config.
2. Emit OSC 7 (cwd) and OSC 133 (prompt start, command start, command end + exit code)
   via `precmd`/`preexec`.
3. Send the typed command line for the snapshot on `preexec`, as a private OSC
   (`ESC ] 6973 ; cmd=<base64> BEL`), parsed by our OSC scanner. No files are written.
4. If `starship` is on PATH, `use_starship yes`, and starship isn't already initialized
   (`STARSHIP_SHELL` unset — the user's rc may already run it): `eval "$(starship init <shell>)"`.
5. Export `STARSHIP_CONFIG` (see below) *after* the user's rc, so it wins.

**bash specifics — no `DEBUG` trap** (it clashes with starship's own trap and bash-preexec):
- precmd: *prepend* `__fenstr_precmd` to `PROMPT_COMMAND`. It reads `$?` first, emits
  OSC 133;D;code, OSC 7, OSC 133;A, then `return $code` so later hooks (starship) still see
  the real exit status.
- preexec: append `$(__fenstr_preexec)` to `PS0` (bash ≥ 4.4). It emits OSC 133;C and the
  command line from `history 1`.

**Starship config:** Fenstr ships an embedded `starship.toml`, written to
`$XDG_DATA_HOME/fenstr/starship.toml`, so the prompt always looks good. Default
`starship_config auto`: the user's own config when they have one (`$STARSHIP_CONFIG` names
a file, or `~/.config/starship.toml` exists), so the prompt matches their other
terminals; the embedded one otherwise. `builtin` / `user` force one or the other; a path
uses that file.

**Prompt navigation** (added after M8): `ctrl+shift+up/down` scroll to the previous/next
command's prompt, `ctrl+shift+g` copies what the last command (or the one jumped to)
printed. alacritty has no stable line numbers (a full scrollback drops lines silently),
so the cells carry the mark: between OSC 133;A and 133;C the cursor template holds an
invisible hyperlink (`fenstr:prompt`, one id per prompt), so the prompt and the typed
command are marked and move with the text (scroll, reflow); erased text loses it. The
reader stops the parser right after each A/C (`OscScanner::advance_at` gives where
events end). A bar in the left padding shows the prompt jumped to (it may not scroll
when it is already on screen); typing or scrolling ends the navigation.

PTY env always includes: `TERM=xterm-256color`, `COLORTERM=truecolor`,
`STARSHIP_CONFIG` (per above), `FENSTR_SESSION_ID`, `FENSTR_SOCKET`.

---

## 6. Persistence / restore

```rust
struct SessionSnapshot {
    title: String,
    cwd: PathBuf,
    shell: String,
    command: Option<String>,        // typed command line still running (from preexec)
    fg_cmdline: Option<Vec<String>>,// actual foreground process (from tcgetpgrp + /proc)
    claude_session_id: Option<String>,
    env_overrides: BTreeMap<String, String>, // optional, opt-in
    pinned_restart: bool,
}
```

- Snapshot periodically (every ~2 s, only when something changed) and on quit, to
  `$XDG_STATE_HOME/fenstr/session.json` (write to temp file + atomic rename).
- "Is a command running?" = `master.process_group_leader() != shell_pid`
  (portable-pty wraps `tcgetpgrp` on the master fd). Builtins like `cd`
  never appear as running. Read `/proc/<pgid>/cmdline` and `/proc/<pgid>/cwd`.
- Restore policy:
  - `claude_session_id` present → spawn shell in `cwd`, then write
    `claude --resume <id>\r` into the PTY (so quitting Claude drops back to the shell).
  - Command in auto-restart whitelist (config `restore_auto`, defaults: `npm run dev`,
    `pnpm dev`, `vite`, `docker compose up`, `tail -f`) or `pinned_restart` → run it.
    Whitelist entries match as a word-boundary prefix of the command line
    (`tail -f` matches `tail -f x.log`, `vite` matches `vite --port 3000` but not `vitest`).
  - Anything else → pre-fill the command line without executing ("press Enter to rerun").
  - Never auto-run commands that weren't whitelisted or pinned.
- Restore on startup is an app option (`restore_on_startup yes|no|ask`, default `ask`:
  a dialog lists each terminal and what will happen; saving pauses until answered).
  No question when there's nothing to bring back: every saved terminal was a plain
  shell (no command, no Claude session) → start fresh.

Implementation notes (M8):
- Saved every 2 s when changed, on window close (button, Alt+F4) and when the last
  terminal is closed (empty session). **Never after SIGTERM/SIGHUP/SIGINT**: at logout or
  reboot the shells die with the session, and saving then would record them as closed.
  The file is 0600 (it holds command lines); commands typed with a leading space are
  not saved.
- `cwd` comes from `/proc/<shell>/cwd`, falling back to OSC 7 (ignored for other hosts).
- Auto-run also requires no shell operators (`; & | $ ( ) < >` backquote, newline):
  `npm run dev && rm -rf x` is only pre-filled, even if pinned. Control characters are
  stripped; Claude session ids must look like ids.
- Input is typed once the shell's line editor is ready, i.e. when it turns bracketed
  paste on (fallback: 1.5 s after the first prompt; 30 s without a prompt for integrated
  shells, slow rc files; 5 s otherwise). Pre-filling uses bracketed paste, so it never
  runs; without it, a multi-line command is not pre-filled.
- `confirm_os_window_close` (default yes; kitty's numbers: 0 = never): asks before
  closing when a terminal's foreground process isn't its shell.
- `env_overrides` and `pinned_restart` are only set by editing the session file.

---

## 7. Rendering

### Layer order (back to front)
1. Transparent window (`WindowBackgroundAppearance::Transparent`; blur if compositor supports).
2. Background color with `background_opacity`.
3. Background image with `background_image_opacity`, layout `scaled|tiled|centered`, optional tint.
4. Terminal grid. **Cells with the default background color paint nothing**; only cells with
   an explicit bg draw a rect. Otherwise the image is hidden.
5. Selection, cursor, borders, badges.

### Borders
Per terminal view: `window_border_width`, `window_border_radius`, `active_border_color`,
`inactive_border_color`, `window_padding_width`. Status can tint the border
(Awaiting → warning color, Error → error color).

### Cursor interpolation
Framerate-independent exponential smoothing:
```rust
let t = 1.0 - (-dt * cfg.cursor_animation_speed).exp(); // speed ~25–30
self.cursor_draw_pos += (target - self.cursor_draw_pos) * t;
if (target - self.cursor_draw_pos).length() > 0.5 { window.request_animation_frame(); }
```
- Snap (no animation) for single-cell moves while typing.
- Animate jumps (newline, line start/end, vim mode changes).
- Optional trail (`cursor_trail yes`).

### Smooth scroll (optional, default off)
Offset grid by one line on scroll and animate to 0. Disable automatically when more than
N lines arrive per frame (bulk output must stay fast).

### Fonts and glyphs
- Bundle **JetBrainsMono Nerd Font Mono** (the NFM variant: Regular/Bold/Italic/BoldItalic +
  `OFL.txt`), registered with `cx.text_system().add_fonts`; default `font_family` to it.
  The non-Mono NF variant has double-width icons that break grid alignment.
- Handle wide glyphs (2 cells) correctly.
- Draw Powerline separators and box-drawing characters as vector shapes, not font glyphs
  (avoids seams between prompt segments).

### Window chrome
One translucent surface (title bar, sidebar, gutters) derived from the palette (background
darkened, at `background_opacity`); the terminal sits on it as a rounded card with a
softened border and a faint top highlight. The surface is painted as one path **with a
hole under the card**: painting it under the card would stack two translucent layers and
make the terminal more opaque than configured. UI text uses the system sans (Inter,
Ubuntu Sans… first installed). gpui-component is themed through `Theme::update` (direct
edits miss the tokens that buttons and dialogs read). Sidebar entries: thumbnail with a
status pill (Lucide icon + word), title, and a second line with the running command;
close button only on hover.

### Search
`ctrl+shift+f` (`search`) opens a field at the top right of the terminal. The query is
plain text (punctuation is escaped for alacritty's regex search, except `<` `>` which
are word boundaries there); the case is ignored unless it has a capital (alacritty's
rule). The newest match is shown first; enter / up go to older ones, shift+enter /
down to newer ones, wrapping; escape closes. Every match on screen gets a wash in
palette color 3, the current one color 11 with an outline; the bar shows `3/17`
(counted up to 1000). The search lives in the session (`RefCell`, UI thread) and
highlights are computed into each snapshot, for the visible rows only. Keys typed in
the field bubble up to the terminal element: it ignores them unless it has the focus.
Copy/paste shortcuts act on the field while it has the focus.

### Links
Like VS Code: hovering a link underlines it softly with a "Ctrl+click to open" hint
under it; with ctrl held the underline takes the accent color and the pointer becomes a
hand; ctrl+click opens it, even in programs that take the mouse. (Ctrl-only hover was
tried first: nothing showed on plain hover, so the feature looked broken.) Links are
looked up only when the pointer enters another cell, or when output arrives. Links: OSC 8 hyperlinks (not Fenstr's
own `fenstr:prompt` marks), URLs (http, https, file, ftp, mailto only: others could
launch anything; trailing punctuation dropped, balanced `(...)` kept), and file paths
that **exist** (relative to the shell's directory from `/proc`, `~/` expanded) with an
optional `:line:col`. The word is taken from the logical (unwrapped) line, so a wrapped
URL is one link. URLs go to `xdg-open`; files to the first installed of code, cursor,
zed, subl at the line (`open_file_with auto`), else `xdg-open`; folders to the file
manager. No shell is involved (arguments are passed as is). Output arriving while a
link is underlined recomputes it.

### Dropped files
Files dropped on the terminal (gpui `ExternalPaths`) are pasted as their paths, like
GNOME Terminal and kitty: shell-quoted only when needed, separated and followed by a
space, through the normal paste (bracketed: never run). Claude Code turns a pasted image
path into an attached image. gpui's X11 backend takes the drop position from the real
pointer, not from the XDND message: a scripted drop must put the window under it.

### Overview
`ctrl+tab` (`overview`) or the title bar button (shown with ≥ 2 terminals): every
terminal as a large live thumbnail in a grid over the window, with its status, title,
number and a close button on hover. Arrows / tab choose, enter or a click opens, 1–9
open directly (read from the typed character: layouts differ), escape closes;
`ctrl+tab` again selects the next one. The grid picks the column count that makes
previews largest, preferring a full grid (4 → 2×2), and its width is fixed to that
count (wrapping alone would pack 3 + 1). The window's shadow inset is inside
`viewport_size` (client-side decorations): subtract it.
The terminal stays laid out underneath at opacity 0, so the shells are never resized.
**Not `invisible()`**: a cached view that is laid out but not painted makes GPUI replay
a stale paint range later (it panicked in `reuse_paint` on closing). The sidebar is not
drawn meanwhile (its room is kept): the same thumbnail views are drawn in the grid.

### Thumbnails
The real rendering, scaled down: the live screen goes through the view's own shaping and
paint code (text, styles, custom glyphs, cursor, background image + tint), with cell size,
font size and image size multiplied by the fit scale. Keeps the terminal's aspect ratio.
(A colored-blocks version was tried first and looked too cheap.) Refreshes when its terminal gets output, at
most `thumbnail_fps` (default 4: each refresh redraws the window, ~2–3 ms of CPU) times a second, and not at all while the sidebar is
hidden. Always shows the live screen, even if that terminal's view is scrolled back.

---

## 8. Configuration

File: `$XDG_CONFIG_HOME/fenstr/fenstr.conf`, **kitty.conf syntax** (`key value`, `#` comments,
`include other.conf`). Hot-reload with `notify`.

**Zero-config first:** an embedded `assets/default.conf` holds complete, good-looking
defaults (theme, font, padding, borders). Fenstr works and looks right with no config file;
`fenstr.conf` only overrides keys. `fenstr config init` (opt-in) writes the commented default
file to `$XDG_CONFIG_HOME/fenstr/fenstr.conf` for editing (never overwrites an existing one).

Must support:
```
# appearance
font_family               JetBrainsMono Nerd Font Mono
font_size                 12           # points, like kitty (12pt = 16px)
foreground                #cdd6f4
background                #1e1e2e
color0 … color15
cursor_shape              block|beam|underline
background_opacity        0.85
background_image          ~/Pictures/bg.png
background_image_layout   scaled       # kitty names: tiled (default) | scaled | centered | cscaled
background_image_opacity  0.25
background_tint           0.0
window_padding_width      8
window_border_width       1
window_border_radius      8
active_border_color       #89b4fa
inactive_border_color     #45475a

# behavior
shell                     zsh
scrollback_lines          10000
copy_on_select            no
confirm_os_window_close   yes
cursor_animation          yes
cursor_animation_speed    28
cursor_trail              no
smooth_scroll             no

# fenstr-specific
restore_on_startup        ask
restore_auto              npm run dev; pnpm dev; vite; docker compose up; tail -f
use_starship              yes
starship_config           auto         # auto | builtin | user | /path/to/starship.toml
sidebar_width             220
thumbnail_fps             4
notify_desktop            yes
open_file_with            auto         # or a command with {file} {line} {col}
audio_visualizer          no           # opt-in, also in the settings menu
audio_visualizer_fps      30

# keys (only Fenstr actions)
map ctrl+shift+t          new_terminal
map ctrl+shift+w          close_terminal
map ctrl+shift+right      next_terminal
map ctrl+shift+left       prev_terminal
map ctrl+shift+c          copy
map ctrl+shift+v          paste
map ctrl+equal            font_increase
map ctrl+minus            font_decrease
map ctrl+shift+a          next_needing_you
map ctrl+shift+up         previous_prompt      # kitty: scroll_to_prompt -1
map ctrl+shift+down       next_prompt
map ctrl+shift+g          copy_last_command_output
map ctrl+tab              overview
map ctrl+shift+f          search
```

- Lengths (padding, border): bare number or `Npx` = pixels, `Npt` = points (×4/3).
- `background_blur` (kitty, radius > 0) requests `WindowBackgroundAppearance::Blurred`.
- Unknown keys: log a warning, never crash.
- **Standalone:** Fenstr never reads `kitty.conf` (nor any other app's config, except
  starship's, which isn't Fenstr's). Instead, on first start, when a kitty.conf exists and
  Fenstr has no config yet, a dialog offers to import it: font, colors, cursor,
  transparency, padding, borders, background image are *copied* as a marked block at the
  top of `fenstr.conf` (followed by the commented defaults for a new file). "Keep
  Fenstr's defaults" is remembered (`$XDG_STATE_HOME/fenstr/kitty-import-declined`).
  Importing again (settings menu, or `fenstr config import-kitty`) replaces the block.
  An old `import_kitty_config` line is ignored, triggers the question, and is removed by
  the import.
- Settings are reachable from the title bar (⚙): edit the settings file (created with
  the commented defaults if missing, opened with `xdg-open`; hot reload applies it),
  toggle the audio visualizer (rewrites its line in `fenstr.conf`), import kitty
  settings.
- **Audio visualizer** (opt-in, added after M8 at the user's request): faint bars behind
  the terminal text that follow the sound the computer plays. `pw-record` (ships with
  PipeWire) records the default output's monitor as a *passive* stream, so it never
  keeps the output awake. When nothing plays PipeWire stops sending at once (no
  trailing silence): the capture thread waits with `poll` and makes the bars fall
  itself. It does the FFT and the bar motion and only sends frames while a bar moves;
  the view has no timer. The recorder gets `PR_SET_PDEATHSIG` (GPUI quits without
  dropping entities, and a silent recorder never sees the closed pipe).
  Layering: with it on, the app draws the card's background (color, image, tint, from
  `TerminalView::backdrop`), then the bars, then the terminal view with a transparent
  card. The bars are a *sibling* view: a notified child would invalidate the cached
  terminal and reshape it at every audio frame. Measured at 30 fps: ~6% CPU while
  sound plays (+ ~1% for pw-record), 0% when silent.
  The analysis follows cava's (cavacore.c): mean magnitude per log-spaced band,
  weighted by `f^0.85`, a longer FFT for the bass; sensitivity that adapts to the
  volume (drops on overshoot, creeps up otherwise, never on silence or hiss);
  accelerating fall; a short memory; monstercat smoothing across bars. All in seconds,
  so the frame rate doesn't change the look. Compared with the first version (fixed
  dB range, loudest bin): a quiet song looks like a loud one, the spectrum has a
  shape instead of a flat wall (`src/audio/eval.rs`).
  **Reactivity beats smoothness:** with cava's sizes (8192 bass FFT, 45 ms memory,
  0.55 s fall, strong monstercat) bars lagged a kick by 133 ms and took 0.6 s to fall:
  "not going with the music". Now 4096/2048 FFTs, 25 ms memory, 0.3 s fall, mild
  monstercat: up in 33–67 ms, down in 0.3 s (`audio_reaction` ignored test). Bars
  have a brighter 2 px top edge: it's the part that moves.
- kitty theme files (`foreground`, `background`, `color0-15`, `cursor`, `selection_*`)
  must load unchanged via `include`.

---

## 9. Milestones

1. **M1 — Terminal:** window (client-side title bar + border) + one PTY + alacritty grid
   rendered + keyboard input + resize + wheel scrollback.
2. **M2 — Multi-terminal:** `+` / shortcut, sidebar appears at ≥2, click to switch, close.
3. **M3 — Config:** kitty.conf parser, themes, fonts, hot reload.
4. **M4 — Visuals:** bg layers + opacities, borders, cursor interpolation.
5. **M5 — Shell integration:** injected rc files, OSC 7/133, starship default.
6. **M6 — Status:** Unix socket, Claude hooks, `fenstr hooks install`, badges, notifications.
7. **M7 — Thumbnails:** live scaled previews.
8. **M8 — Persistence:** snapshot, restore policy, `restore_on_startup`.

Finish and verify each milestone before starting the next. Don't add features outside
this list without asking.

---

## 10. Conventions

- Rust stable, edition 2024. `cargo fmt` + `cargo clippy -- -D warnings` must pass.
- No `unwrap()` / `expect()` outside tests and `main` startup; use `anyhow` in the app,
  `thiserror` for module errors.
- Logging with `tracing`; `FENSTR_LOG=debug` enables verbose logs.
- Unit tests for: kitty.conf parser, snapshot (de)serialization, restore policy,
  status reducer, OSC parsing.
- Keep the PTY/terminal core free of GPUI types so it can be tested headless.
- Commits: conventional commits (`feat:`, `fix:`, `refactor:` …).
- Paths: always via XDG dirs (`dirs` / `directories` crate), never hard-coded `~`.

## 11. Security / safety

- The Unix socket is created with `0600` perms in `$XDG_RUNTIME_DIR`; reject messages
  whose `session` id is unknown.
- Never execute anything received over the socket; it only updates status/metadata.
- Restore never auto-runs non-whitelisted, non-pinned commands.
- `fenstr hooks install` backs up `~/.claude/settings.json` before editing and merges entries.
