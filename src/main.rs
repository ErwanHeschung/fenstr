mod app;
mod config;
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
    // The root surface behind everything stays clear: terminals paint their own
    // background, with `background_opacity`, and the window must not be opaque beneath.
    Theme::global_mut(cx).tokens.background = gpui::transparent_black().into();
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
    let session =
        app::spawn_session(&loaded.config, integration.as_ref()).context("starting the shell")?;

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
        let app = cx.new(|cx| FenstrApp::new(loaded, paths, integration, session, window, cx));
        cx.new(|cx| Root::new(app, window, cx))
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

fn run_app() {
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
