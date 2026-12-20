//! The few colours and sizes the app uses. Dark, like Nuvio: posters carry the colour.

use gpui::{Hsla, Rgba};

const fn c(hex: u32) -> Rgba {
    Rgba { r: ((hex >> 16) & 0xff) as f32 / 255., g: ((hex >> 8) & 0xff) as f32 / 255., b: (hex & 0xff) as f32 / 255., a: 1. }
}

const fn ca(hex: u32, a: f32) -> Rgba {
    let mut rgba = c(hex);
    rgba.a = a;
    rgba
}

pub const BG: Rgba = c(0x000000);
pub const SIDEBAR: Rgba = c(0x000000);
pub const FIELD: Rgba = c(0x1c1c1e);
pub const CHIP: Rgba = c(0x1c1c1e);
pub const CHIP_HOVER: Rgba = c(0x2a2a2d);
pub const MENU: Rgba = c(0x232325);
pub const MENU_HOVER: Rgba = c(0x333336);
pub const PLACEHOLDER_TILE: Rgba = c(0x161618);
pub const LINE: Rgba = c(0x2c2c2e);

pub const TEXT: Rgba = c(0xffffff);
pub const TEXT2: Rgba = c(0xa1a1a6);
pub const TEXT3: Rgba = c(0x6e6e73);

pub const ACCENT: Rgba = c(0xffffff);
pub const ON_ACCENT: Rgba = c(0x000000);
pub const DANGER: Rgba = c(0xff453a);
pub const SCRIM: Rgba = ca(0x000000, 0.55);

pub const CARET: Hsla = Hsla { h: 0., s: 0., l: 1., a: 1. };
pub const SELECTION: Rgba = ca(0x0a84ff, 0.35);

pub const FONT: &str = if cfg!(target_os = "windows") { "Segoe UI" } else { ".SystemUIFont" };
/// Nothing beside the content since the top bar replaced the sidebar.
pub const SIDEBAR_WIDTH: f32 = 0.;
