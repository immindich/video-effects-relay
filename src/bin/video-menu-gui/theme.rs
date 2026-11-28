//! The look of the quickshell bar's menus (`~/.config/quickshell/Theme.qml`
//! with its Graphite scheme), so the window sits alongside them.

use gpui::{Hsla, Pixels, px, rgb_to_hsla};

/// `hex` (0xRRGGBB) at opacity `alpha`.
fn rgba(hex: u32, alpha: f32) -> Hsla {
    rgb_to_hsla(gpui::rgba(hex << 8 | (alpha * 255.0).round() as u32))
}

/// The panel behind everything: Graphite's menu colour at the menus'
/// opacity, so the compositor's blur shows through like it does for them.
pub fn menu() -> Hsla {
    rgba(0x1e1e1e, 0.85)
}
/// Buttons, fields, slider tracks and unselected options.
pub fn surface() -> Hsla {
    rgba(0x262626, 1.0)
}
/// Hovered buttons and entries.
pub fn highlight() -> Hsla {
    rgba(0x363636, 1.0)
}
pub fn border() -> Hsla {
    rgba(0x3c3c3c, 1.0)
}
pub fn text() -> Hsla {
    rgba(0xe6e6e6, 1.0)
}
/// Labels and secondary text.
pub fn dim() -> Hsla {
    rgba(0x9a9a9a, 1.0)
}
pub fn accent() -> Hsla {
    rgba(0xffffff, 1.0)
}
pub fn bad() -> Hsla {
    rgba(0xff6b6b, 1.0)
}
/// A selected option or a switch that's on: Graphite's "tint" fill style,
/// a faint accent with accent text, since solid white glares.
pub fn control_fill() -> Hsla {
    rgba(0xffffff, 0.32)
}
pub fn control_text() -> Hsla {
    accent()
}
/// Slider left of the handle.
pub fn slider_fill() -> Hsla {
    rgba(0x8a8a8a, 1.0)
}
pub fn slider_knob() -> Hsla {
    accent()
}

/// The font the menus end up in (Qt's default here).
pub const FONT: &str = "Noto Sans";

/// Sizes, as Theme.qml has them at its default font size of 14.
pub const FONT_SIZE: Pixels = px(14.);
pub const SMALL_FONT_SIZE: Pixels = px(12.);
/// Widest the content gets, about a menu's width.
pub const MAX_WIDTH: Pixels = px(420.);
pub const PADDING: Pixels = px(12.);
pub const SPACING: Pixels = px(8.);
pub const BUTTON_RADIUS: Pixels = px(8.);
pub const PILL_HEIGHT: Pixels = px(28.);
pub const SLIDER_HEIGHT: Pixels = px(20.);
pub const SLIDER_TRACK: Pixels = px(6.);
pub const SLIDER_KNOB: Pixels = px(16.);
pub const SWITCH_WIDTH: Pixels = px(36.);
pub const SWITCH_HEIGHT: Pixels = px(20.);
