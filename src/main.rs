mod app;
mod audio;
mod chrome;
mod config;
mod gpu;
mod persist;
mod shell;
mod sidebar;
mod status;
mod terminal;

use std::borrow::Cow;
use std::process::ExitCode;

use anyhow::Context as _;
use gpui::prelude::*;
use gpui::{App, Bounds, WindowBounds, WindowDecorations, WindowOptions, px, size};
use gpui_component::theme::{Theme, ThemeMode};
use gpui_component::{Root, TitleBar};

use crate::app::FenstrApp;
use crate::config::load::{self, ConfigPaths, Loaded};
use crate::config::model::BUNDLED_FONT_FAMILY;

const BUNDLED_FONTS: [&[u8]; 4] = [
    include_bytes!("../assets/fonts/JetBrainsMonoNerdFontMono-Regular.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMonoNerdFontMono-Bold.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMonoNerdFontMono-Italic.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMonoNerdFontMono-BoldItalic.ttf"),
];

const USAGE: &str = "\
Usage: fenstr [COMMAND]

Commands:
  (none)        Open a terminal window
  config init   Write the commented default configuration to
                $XDG_CONFIG_HOME/fenstr/fenstr.conf (never overwrites)
  config path   Print the configuration file path
  config import-kitty
                Copy kitty.conf's font, colors and window settings into
                fenstr.conf (replaces an earlier import)
  hooks install Add Fenstr's hooks to Claude Code's settings.json (backed up
                first; other hooks are kept), for status badges
  hook          Run by those hooks inside Fenstr terminals (reads stdin)

Environment:
  FENSTR_LOG    Log filter, e.g. debug or fenstr=debug,warn";

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_env("FENSTR_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

fn start(cx: &mut App) -> anyhow::Result<()> {
    cx.text_system()
        .add_fonts(BUNDLED_FONTS.iter().map(|f| Cow::Borrowed(*f)).collect())
        .context("registering bundled fonts")?;
    gpui_component::init(cx);
    Theme::change(ThemeMode::Dark, None, cx);
    // Widgets that use the theme's monospace font get the bundled one too.
    Theme::global_mut(cx).mono_font_family = BUNDLED_FONT_FAMILY.into();
    terminal::view::init(cx);

    let paths = ConfigPaths::detect();
    let mut loaded = match &paths {
        Some(p) => load::load(p),
        None => {
            tracing::warn!("no home directory: using the built-in configuration");
            Loaded {
                config: Default::default(),
                warnings: Vec::new(),
                files: Vec::new(),
            }
        }
    };
    if let Some(w) = app::check_font(&mut loaded.config, cx) {
        loaded.warnings.push(w);
    }

    let integration = match shell::integration::default_dir() {
        Some(dir) => shell::integration::install(&dir)
            .inspect_err(|e| {
                loaded.warnings.push(config::kitty_conf::Warning {
                    location: None,
                    message: format!(
                        "shell integration disabled: cannot write {}: {e}",
                        dir.display()
                    ),
                });
            })
            .ok(),
        None => None,
    };
    app::shutdown::install(cx);
    let saved = load_saved_session(&mut loaded);
    let socket = start_hook_socket();
    let first_id = app::new_session_id();
    let session = app::spawn_session(
        &loaded.config,
        integration.as_ref(),
        &first_id,
        socket.as_ref().map(|s| s.server.path()),
        None,
        &Default::default(),
    )
    .context("starting the shell")?;

    let kitty_import = paths
        .as_ref()
        .filter(|p| config::kitty_import::should_offer(p))
        .and_then(config::kitty_import::collect);

    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(960.0), px(600.0)),
            cx,
        ))),
        window_min_size: Some(size(px(320.0), px(200.0))),
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some("fenstr".to_owned()),
        ..TitleBar::window_options()
    };
    let window = cx.open_window(options, move |window, cx| {
        let app = cx.new(|cx| {
            let startup = app::Startup {
                loaded,
                paths,
                integration,
                socket,
                first: (session, first_id),
                saved,
                kitty_import,
            };
            FenstrApp::new(startup, window, cx)
        });
        // The root surface behind everything stays clear: terminals paint their own
        // background, with `background_opacity`, and the window must not be opaque
        // beneath. Only the surface: dialogs keep the theme's opaque background.
        cx.new(|cx| Root::new(app, window, cx).bg(gpui::transparent_black()))
    });
    cx.spawn(async move |cx| {
        if let Err(e) = window.await {
            tracing::error!("could not open the window: {e:#}");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
    Ok(())
}

/// The session saved last time, unless restoring is off. A broken file is reported and
/// left alone (it's overwritten by the next save).
fn load_saved_session(loaded: &mut Loaded) -> Option<persist::snapshot::SavedSession> {
    if loaded.config.restore_on_startup == config::model::RestoreOnStartup::No {
        return None;
    }
    let path = persist::snapshot::default_path()?;
    match persist::snapshot::load(&path) {
        Ok(saved) => saved,
        Err(e) => {
            loaded.warnings.push(config::kitty_conf::Warning {
                location: None,
                message: format!("previous session not restored: {e}"),
            });
            None
        }
    }
}

/// Socket for Claude Code hooks; without it Fenstr still works, minus Claude badges.
fn start_hook_socket() -> Option<app::HookSocket> {
    let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) else {
        tracing::warn!("XDG_RUNTIME_DIR is not set: Claude Code status disabled");
        return None;
    };
    let (tx, messages) = async_channel::unbounded();
    match status::socket::SocketServer::start(std::path::Path::new(&dir), tx) {
        Ok(server) => Some(app::HookSocket { server, messages }),
        Err(e) => {
            tracing::warn!("cannot open the hook socket: {e}; Claude Code status disabled");
            None
        }
    }
}

fn run_app() {
    gpu::keep_sleeping_gpus_asleep();
    gpui_platform::application()
        .with_assets(gpui_kit_assets::Assets)
        .run(|cx: &mut App| {
            if let Err(e) = start(cx) {
                tracing::error!("{e:#}");
                eprintln!("fenstr: {e:#}");
                cx.quit();
            }
        });
}

enum ConfigCommand {
    Init,
    Path,
    ImportKitty,
}

fn config_command(command: ConfigCommand) -> ExitCode {
    let Some(paths) = ConfigPaths::detect() else {
        eprintln!("fenstr: cannot determine the configuration directory");
        return ExitCode::FAILURE;
    };
    match command {
        ConfigCommand::Path => {
            println!("{}", paths.config_file.display());
            ExitCode::SUCCESS
        }
        ConfigCommand::ImportKitty => {
            let Some(import) = config::kitty_import::collect(&paths) else {
                eprintln!(
                    "fenstr: nothing to import from {}",
                    paths.kitty_file.display()
                );
                return ExitCode::FAILURE;
            };
            for w in &import.skipped {
                eprintln!("fenstr: skipped: {w}");
            }
            match config::kitty_import::write(&paths, &import) {
                Ok(path) => {
                    println!(
                        "Copied {} settings into {}",
                        import.settings.len(),
                        path.display()
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("fenstr: cannot write {}: {e}", paths.config_file.display());
                    ExitCode::FAILURE
                }
            }
        }
        ConfigCommand::Init => match load::init_config_file(&paths) {
            Ok(path) => {
                println!("Wrote {}", path.display());
                ExitCode::SUCCESS
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                eprintln!(
                    "fenstr: {} already exists, not overwriting it",
                    paths.config_file.display()
                );
                ExitCode::FAILURE
            }
            Err(e) => {
                eprintln!("fenstr: cannot write {}: {e}", paths.config_file.display());
                ExitCode::FAILURE
            }
        },
    }
}

fn hooks_install() -> ExitCode {
    let (Some(dir), Some(settings)) = (
        shell::integration::default_dir(),
        status::hooks::settings_path(),
    ) else {
        eprintln!("fenstr: cannot determine the home directory");
        return ExitCode::FAILURE;
    };
    let integration = match shell::integration::install(&dir) {
        Ok(i) => i,
        Err(e) => {
            eprintln!("fenstr: cannot write {}: {e}", dir.display());
            return ExitCode::FAILURE;
        }
    };
    match status::hooks::install(&settings, &integration.hook_script()) {
        Ok(report) if report.added.is_empty() => {
            println!(
                "Fenstr's hooks are already in {}",
                report.settings.display()
            );
            ExitCode::SUCCESS
        }
        Ok(report) => {
            if let Some(backup) = &report.backup {
                println!(
                    "Backed up {} to {}",
                    report.settings.display(),
                    backup.display()
                );
            }
            println!(
                "Added Fenstr's hook to {} for: {}",
                report.settings.display(),
                report.added.join(", ")
            );
            println!("Restart running Claude Code sessions to use it.");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("fenstr: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    init_tracing();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] => {
            run_app();
            ExitCode::SUCCESS
        }
        ["config", "init"] => config_command(ConfigCommand::Init),
        ["config", "path"] => config_command(ConfigCommand::Path),
        ["config", "import-kitty"] => config_command(ConfigCommand::ImportKitty),
        ["hooks", "install"] => hooks_install(),
        ["hook"] => {
            status::hooks::run_hook();
            ExitCode::SUCCESS
        }
        ["-h" | "--help" | "help"] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}
