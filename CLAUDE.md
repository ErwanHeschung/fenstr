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
  app.rs               // AppState: Vec<TerminalSession>, active index, sidebar visibility
  terminal/
    session.rs         // TerminalSession: PTY + alacritty Term + metadata + status
    pty.rs             // spawn shell, reader/writer threads, resize
    view.rs            // full-size terminal rendering (grid -> GPUI elements)
    view/miniature.rs  // the same rendering scaled down, for thumbnails
    cursor.rs          // cursor interpolation + trail
    glyphs.rs          // box-drawing / block / Powerline chars as vector shapes
  shell/
    integration.rs     // build env + injected rc files per shell (zsh/bash/fish)
    rc/                // embedded rc templates (include_str!)
  status/
    mod.rs             // Status enum + reducer
    socket.rs          // Unix socket server receiving hook events
    osc.rs             // OSC 133 / OSC 7 / OSC 9 / OSC 99 parsing
    fg_process.rs      // process_group_leader() + /proc inspection
  persist/
    snapshot.rs        // save/restore SessionSnapshot
    restore.rs         // relaunch policy (auto vs "press Enter to rerun")
  config/
    kitty_conf.rs      // parser for `key value` lines + `include`
    theme.rs           // colors, kitty theme loading
    model.rs           // typed Config struct with defaults
  sidebar/
    mod.rs             // sidebar view, thumbnails list, + button
    thumbnail.rs       // Thumbnail entity: throttled refresh + canvas paint
    badge.rs
assets/
  fonts/               // bundled JetBrainsMono Nerd Font Mono (+ OFL.txt)
  starship.toml        // embedded default prompt config
  default.conf         // embedded full default config (theme, font, padding, borders)
```

### Threading
- One PTY reader thread per session pushes bytes into `alacritty_terminal::Term`
  (behind a mutex / channel), then notifies the GPUI entity to re-render.
- Never block the UI thread on PTY I/O.
- Coalesce renders: at most one repaint per frame per session; thumbnails can refresh at
  a lower rate (e.g. 10 fps) to save GPU.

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
(spinner / bell / ✘ code / ✔). Awaiting/Error tint the entry's border (and the terminal's
own border when it is the visible one). When it happens off screen, a desktop notification
is sent via `notify-send` (`notify_desktop`, default yes).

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
`$XDG_DATA_HOME/fenstr/starship.toml` and used by default, so the prompt always looks good.
Override with `starship_config <path>`, or `starship_config user` to keep the user's own
config (no `STARSHIP_CONFIG` override).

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
- Restore on startup is an app option (`restore_on_startup yes|no|ask`).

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

### Thumbnails
The real rendering, scaled down: the live screen goes through the view's own shaping and
paint code (text, styles, custom glyphs, cursor, background image + tint), with cell size,
font size and image size multiplied by the fit scale. Keeps the terminal's aspect ratio.
(A colored-blocks version was tried first and looked too cheap.) Refreshes when its terminal gets output, at
most `thumbnail_fps` (default 10) times a second, and not at all while the sidebar is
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
font_size                 12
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
starship_config           builtin      # builtin | user | /path/to/starship.toml
import_kitty_config       no
sidebar_width             220
thumbnail_fps             10
notify_desktop            yes

# keys (only Fenstr actions)
map ctrl+shift+t          new_terminal
map ctrl+shift+w          close_terminal
map ctrl+shift+right      next_terminal
map ctrl+shift+left       prev_terminal
map ctrl+shift+c          copy
map ctrl+shift+v          paste
map ctrl+equal            font_increase
map ctrl+minus            font_decrease
```

- Lengths (padding, border): bare number or `Npx` = pixels, `Npt` = points (×4/3).
- `background_blur` (kitty, radius > 0) requests `WindowBackgroundAppearance::Blurred`.
- Unknown keys: log a warning, never crash.
- Optionally read colors/fonts from the user's `~/.config/kitty/kitty.conf` when
  `import_kitty_config yes`.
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
