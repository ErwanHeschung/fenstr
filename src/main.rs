mod app;
mod config;
mod terminal;

use std::borrow::Cow;

use anyhow::Context as _;
use gpui::prelude::*;
use gpui::{App, Bounds, WindowBounds, WindowDecorations, WindowOptions, px, size};
use gpui_component::theme::{Theme, ThemeMode};
use gpui_component::{Root, TitleBar};

use crate::app::FenstrApp;
use crate::config::Config;
use crate::terminal::pty::ShellCommand;
use crate::terminal::session::{GridSize, SessionOptions, TerminalSession};
use crate::terminal::view::TerminalView;

const BUNDLED_FONTS: [&[u8]; 4] = [
    include_bytes!("../assets/fonts/JetBrainsMonoNerdFontMono-Regular.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMonoNerdFontMono-Bold.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMonoNerdFontMono-Italic.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMonoNerdFontMono-BoldItalic.ttf"),
];

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_env("FENSTR_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

fn start(cx: &mut App) -> anyhow::Result<()> {
    let config = Config::default();

    cx.text_system()
        .add_fonts(BUNDLED_FONTS.iter().map(|f| Cow::Borrowed(*f)).collect())
        .context("registering bundled fonts")?;
    gpui_component::init(cx);
    Theme::change(ThemeMode::Dark, None, cx);
    // Widgets that use the theme's monospace font get the bundled one too.
    Theme::global_mut(cx).mono_font_family = config.font_family.clone().into();
    terminal::view::init(cx);

    // Real size is set on first paint, from the window bounds.
    let session = TerminalSession::spawn(SessionOptions {
        command: ShellCommand::user_shell(config.shell.as_deref()),
        cwd: None,
        env: Vec::new(),
        size: GridSize {
            cols: 80,
            rows: 24,
            cell_width: 8,
            cell_height: 16,
        },
        scrollback_lines: config.scrollback_lines,
        palette: config.palette.clone(),
    })
    .context("starting the shell")?;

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
        let terminal = cx.new(|cx| TerminalView::new(session, &config, cx));
        let app = cx.new(|cx| FenstrApp::new(terminal, window, cx));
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

fn main() {
    init_tracing();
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
