//! The window's look around the terminals: one translucent surface (title bar and
//! sidebar) derived from the terminal palette, on which each terminal sits as a card.
//! Also themes gpui-component (dialogs, notifications, buttons) to match.

use alacritty_terminal::vte::ansi::Rgb;
use gpui::prelude::*;
use gpui::{
    App, Bounds, BoxShadow, Corners, Edges, Hsla, PathBuilder, Pixels, Point, Rgba, SharedString,
    canvas, point, px,
};
use gpui_component::theme::Theme;

use crate::config::Config;

/// UI fonts in order of preference; the first one installed wins.
const UI_FONTS: &[&str] = &[
    "Inter",
    "Inter Variable",
    "Ubuntu Sans",
    "Cantarell",
    "Noto Sans",
    "DejaVu Sans",
];

/// Rounded window corners (GNOME's are 12px); square when maximized or tiled.
pub const WINDOW_RADIUS: f32 = 12.0;
/// Space between the window edge, the sidebar and the terminal card.
pub const GUTTER: f32 = 6.0;

pub fn hsla(c: Rgb, alpha: f32) -> Hsla {
    Rgba {
        r: f32::from(c.r) / 255.0,
        g: f32::from(c.g) / 255.0,
        b: f32::from(c.b) / 255.0,
        a: alpha,
    }
    .into()
}

/// `a` moved toward `b` by `t` (0..1).
fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let m = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Rgb {
        r: m(a.r, b.r),
        g: m(a.g, b.g),
        b: m(a.b, b.b),
    }
}

const BLACK: Rgb = Rgb { r: 0, g: 0, b: 0 };
const WHITE: Rgb = Rgb {
    r: 255,
    g: 255,
    b: 255,
};

#[derive(Debug, Clone)]
pub struct Chrome {
    /// Behind the title bar and sidebar.
    pub surface: Hsla,
    /// Dialogs, popovers, notifications (opaque).
    pub raised: Hsla,
    pub text: Hsla,
    /// Secondary text (subtitles, window title).
    pub muted: Hsla,
    /// Thin separations and resting outlines.
    pub hairline: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    /// Focus and selection (`active_border_color`).
    pub accent: Hsla,
    pub font: SharedString,
}

impl Chrome {
    pub fn new(config: &Config, cx: &App) -> Self {
        let p = &config.palette;
        let (bg, fg) = (p.background, p.foreground);
        let opacity = config.background.opacity.clamp(0.0, 1.0);
        let installed = cx.text_system().all_font_names();
        let font = UI_FONTS
            .iter()
            .find(|f| installed.iter().any(|i| i == *f))
            .map_or_else(|| SharedString::from(".SystemUIFont"), |f| (*f).into());
        Self {
            // A step darker than the terminal, so the card reads as raised.
            surface: hsla(mix(bg, BLACK, 0.32), opacity),
            raised: hsla(mix(bg, WHITE, 0.035), 1.0),
            text: hsla(fg, 0.92),
            muted: hsla(fg, 0.58),
            hairline: hsla(fg, 0.09),
            hover: hsla(fg, 0.05),
            selected: hsla(fg, 0.085),
            accent: hsla(config.border.active, 1.0),
            font,
        }
    }
}

/// The chrome surface: the whole window except a hole where the terminal card sits
/// (`hole`: insets from the window edges, and the card's corner radius). Painting it
/// under the card instead would stack two translucent layers and make the terminal
/// less transparent than `background_opacity` says.
pub fn surface(
    color: Hsla,
    window_radii: Corners<Pixels>,
    hole: Option<(Edges<Pixels>, Pixels)>,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let mut path = PathBuilder::fill();
            rounded_rect(&mut path, bounds, window_radii);
            if let Some((inset, radius)) = hole {
                let card = Bounds::from_corners(
                    point(bounds.left() + inset.left, bounds.top() + inset.top),
                    point(bounds.right() - inset.right, bounds.bottom() - inset.bottom),
                );
                if card.size.width > px(0.0) && card.size.height > px(0.0) {
                    // Even-odd fill: a second contour inside the first is a hole.
                    rounded_rect(&mut path, card, Corners::all(radius));
                }
            }
            match path.build() {
                Ok(path) => window.paint_path(path, color),
                Err(e) => tracing::warn!("chrome surface path: {e}"),
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Adds a closed rounded rectangle contour (cubic Bézier quarter circles).
fn rounded_rect(path: &mut PathBuilder, b: Bounds<Pixels>, radii: Corners<Pixels>) {
    const K: f32 = 0.552_284_8; // control point distance for a circular arc
    let (l, t, r, btm) = (b.left(), b.top(), b.right(), b.bottom());
    let max = b.size.width.min(b.size.height) / 2.0;
    let [tl, tr, br, bl] = [
        radii.top_left,
        radii.top_right,
        radii.bottom_right,
        radii.bottom_left,
    ]
    .map(|r| r.min(max));
    let p = |x: Pixels, y: Pixels| Point::new(x, y);
    path.move_to(p(l + tl, t));
    path.line_to(p(r - tr, t));
    path.cubic_bezier_to(p(r, t + tr), p(r - tr + tr * K, t), p(r, t + tr - tr * K));
    path.line_to(p(r, btm - br));
    path.cubic_bezier_to(
        p(r - br, btm),
        p(r, btm - br + br * K),
        p(r - br + br * K, btm),
    );
    path.line_to(p(l + bl, btm));
    path.cubic_bezier_to(
        p(l, btm - bl),
        p(l + bl - bl * K, btm),
        p(l, btm - bl + bl * K),
    );
    path.line_to(p(l, t + tl));
    path.cubic_bezier_to(p(l + tl, t), p(l, t + tl - tl * K), p(l + tl - tl * K, t));
    path.close();
}

/// Glass edge: a faint highlight along the card's top inner edge, plus a soft drop
/// shadow when the card is opaque (under a translucent card it would show through).
pub fn card_shadow(opaque: bool) -> Vec<BoxShadow> {
    let mut shadows = vec![BoxShadow {
        color: hsla(WHITE, 0.06),
        offset: point(px(0.0), px(1.0)),
        blur_radius: px(0.0),
        spread_radius: px(0.0),
        inset: true,
    }];
    if opaque {
        shadows.push(BoxShadow {
            color: hsla(BLACK, 0.32),
            offset: point(px(0.0), px(6.0)),
            blur_radius: px(18.0),
            spread_radius: px(-6.0),
            inset: false,
        });
    }
    shadows
}

/// Makes gpui-component's widgets (dialogs, notifications, buttons, title bar) match.
pub fn apply_theme(config: &Config, chrome: &Chrome, cx: &mut App) {
    let p = &config.palette;
    let on_accent = hsla(mix(p.background, BLACK, 0.4), 1.0);
    let red = hsla(p.color(1), 1.0);
    let fg = |alpha| hsla(p.foreground, alpha);
    let clear = gpui::transparent_black();
    let (accent, raised, text) = (chrome.accent, chrome.raised, chrome.text);
    let font = chrome.font.clone();
    let (hairline, hover, selected, muted) =
        (chrome.hairline, chrome.hover, chrome.selected, chrome.muted);
    // `update` keeps the theme's solid colors and its tokens (what most widgets
    // read) in step.
    Theme::update(cx, |t| {
        t.font_family = font;
        t.window_radius = px(WINDOW_RADIUS);
        // Dialogs paint the background; the window surface itself is made clear on
        // the root view, not through the theme.
        t.background = raised;
        t.foreground = text;
        t.border = fg(0.14);
        t.muted = hover;
        t.muted_foreground = muted;
        t.accent = selected;
        t.accent_foreground = text;
        t.popover = raised;
        t.popover_foreground = text;
        t.primary = accent;
        t.danger = red;
        t.primary_hover = accent.opacity(0.88);
        t.primary_active = accent.opacity(0.76);
        t.primary_foreground = on_accent;
        t.button_primary = accent;
        t.button_primary_hover = accent.opacity(0.88);
        t.button_primary_active = accent.opacity(0.76);
        t.button_primary_foreground = on_accent;
        t.danger_hover = red.opacity(0.88);
        t.danger_active = red.opacity(0.76);
        t.danger_foreground = on_accent;
        t.button_danger = red;
        t.button_danger_hover = red.opacity(0.88);
        t.button_danger_active = red.opacity(0.76);
        t.button_danger_foreground = on_accent;
        t.secondary = selected;
        t.secondary_hover = fg(0.12);
        t.secondary_active = fg(0.16);
        t.secondary_foreground = text;
        t.button = selected;
        t.button_hover = fg(0.12);
        t.button_active = fg(0.16);
        t.button_foreground = text;
        t.ring = accent;
        t.selection = accent.opacity(0.3);
        t.overlay = hsla(BLACK, 0.45);
        t.list_hover = hover;
        t.window_border = hairline;
        t.title_bar = clear;
        t.title_bar_border = clear;
        t.sidebar = clear;
        t.sidebar_border = clear;
        t.sidebar_foreground = text;
        t.sidebar_accent = selected;
        t.sidebar_accent_foreground = text;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixing() {
        let a = Rgb {
            r: 0,
            g: 100,
            b: 200,
        };
        assert_eq!(mix(a, WHITE, 0.0), a);
        assert_eq!(mix(a, WHITE, 1.0), WHITE);
        assert_eq!(
            mix(a, BLACK, 0.5),
            Rgb {
                r: 0,
                g: 50,
                b: 100
            }
        );
    }
}
