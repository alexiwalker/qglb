//! The colour themes, and the colours made from them.

use gpui_kit::{
    App, Global, Hsla, Rgba,
    component::{Theme, ThemeMode},
    px, rgb,
};
use serde::{Deserialize, Serialize};

pub struct ThemeColors {
    pub name: &'static str,
    /// Background, surface, text, muted text, border, accent.
    dark: [u32; 6],
    light: [u32; 6],
}

impl ThemeColors {
    pub fn colors(&self, light: bool) -> [u32; 6] {
        if light { self.light } else { self.dark }
    }
}

macro_rules! themes {
    ($($name:literal $dark:expr, $light:expr;)*) => {
        pub const THEMES: &[ThemeColors] = &[$(ThemeColors { name: $name, dark: $dark, light: $light }),*];
    };
}

themes! {
    "Graphite" [0x13161b, 0x181b21, 0xe9ebf0, 0x98a1b0, 0x2a303a, 0x4cc79a], [0xffffff, 0xffffff, 0x12161d, 0x5b6474, 0xd6dbe3, 0x186a4d];
    "Harbour" [0x111c22, 0x15222a, 0xe2ecf0, 0x8fa6b1, 0x263843, 0xf0b84c], [0xffffff, 0xf7fafb, 0x10222b, 0x526a76, 0xcbd8de, 0x0a6684];
    "Ink" [0x20242c, 0x1b1e25, 0xe4e7ee, 0x969fb0, 0x2f343f, 0x8fb0ff], [0xffffff, 0xf6f7fa, 0x1a1d26, 0x5c6475, 0xd0d5df, 0x2b56d6];
    "Mono" [0x0c0c0d, 0x161617, 0xd9d9dc, 0x8d8d93, 0x29292b, 0xf2f2f3], [0xffffff, 0xf6f6f6, 0x19191b, 0x6a6a70, 0xdedee0, 0x19191b];
    "Clay" [0x2f2f2f, 0x3a3a3a, 0xefefef, 0xb0b0b0, 0x4c4c4c, 0xff9a3d], [0xc6c6c6, 0xd6d6d6, 0x141414, 0x484848, 0xadadad, 0x9c3f00];
    "Blueprint" [0x0d2350, 0x12295c, 0xe6eeff, 0x9db3e0, 0x2a4480, 0xffd84d], [0xe6edfd, 0xf6f8ff, 0x12295c, 0x4a5f98, 0xb9c8ec, 0x1c49c9];
    "Oxide" [0x22303a, 0x2a3944, 0xedf2f5, 0xa1b3bf, 0x3c4e5b, 0xff8258], [0xe1e7eb, 0xf2f5f6, 0x1b262d, 0x50606a, 0xc0cad0, 0xb83610];
    "Moss" [0x171d17, 0x1e271f, 0xe5ebdf, 0x9aa894, 0x313d31, 0xb7d65a], [0xeff3e8, 0xfbfcf8, 0x1b241b, 0x566450, 0xd0d9c5, 0x47680f];
    "Plum" [0x1f1724, 0x281e30, 0xf0e8f3, 0xad9cb5, 0x3f3148, 0xff9ab8], [0xf6eff8, 0xffffff, 0x2a1b31, 0x6f5d78, 0xdfd2e4, 0xa3246a];
    "Contrast" [0x000000, 0x000000, 0xffffff, 0xd0d0d0, 0x808080, 0xffe100], [0xffffff, 0xffffff, 0x000000, 0x333333, 0x666666, 0x0000d6];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Backdrop {
    #[default]
    Theme,
    Light,
    Grey,
    Dark,
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Hsla,
    pub surface: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub line: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    pub well: Hsla,
    pub pill: Hsla,
    pub wave: Hsla,
    pub grip: Hsla,
    /// Behind the model: the middle and the edge.
    pub stage: [Rgba; 2],
    /// Lines on the floor.
    pub grid: Rgba,
    pub accent_rgb: Rgba,
    /// For bones that differ: a colour far from the accent.
    pub odd: Hsla,
    pub odd_rgb: Rgba,
}

impl Global for Palette {}

fn linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn encode(c: f32) -> f32 {
    let c = c.clamp(0., 1.);
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1. / 2.4) - 0.055
    }
}

/// `part` of `a` and the rest of `b`, mixed the way the eye sees them (Oklab).
fn mix(a: Rgba, part: f32, b: Rgba) -> Rgba {
    let lab = |c: Rgba| {
        let (r, g, b) = (linear(c.r), linear(c.g), linear(c.b));
        let l = (0.4122215 * r + 0.5363325 * g + 0.0514460 * b).cbrt();
        let m = (0.2119035 * r + 0.6806995 * g + 0.107397 * b).cbrt();
        let s = (0.0883025 * r + 0.2817188 * g + 0.6299787 * b).cbrt();
        [l, m, s]
    };
    // L, a and b are linear in l, m and s, so those can be mixed directly.
    let (a, b) = (lab(a), lab(b));
    let [l, m, s] = [0, 1, 2].map(|i| (a[i] * part + b[i] * (1. - part)).powi(3));
    Rgba {
        r: encode(4.0767417 * l - 3.3077116 * m + 0.2309699 * s),
        g: encode(-1.268438 * l + 2.6097574 * m - 0.3413194 * s),
        b: encode(-0.0041961 * l - 0.7034186 * m + 1.7076147 * s),
        a: 1.,
    }
}

impl Palette {
    pub fn new(theme: &str, light: bool, backdrop: Backdrop) -> Self {
        let colors = THEMES
            .iter()
            .find(|t| t.name == theme)
            .unwrap_or(&THEMES[0]);
        let [bg, surface, text, muted, line, accent] = colors.colors(light).map(rgb);
        let (white, black) = (rgb(0xffffff), rgb(0x000000));
        let brightness =
            0.2126 * linear(accent.r) + 0.7152 * linear(accent.g) + 0.0722 * linear(accent.b);
        let stage = match backdrop {
            Backdrop::Theme if light => [mix(bg, 0.93, white), mix(bg, 0.9, text)],
            Backdrop::Theme => [mix(bg, 0.86, white), mix(bg, 0.84, black)],
            Backdrop::Light => [rgb(0xf4f4f3), rgb(0xcfcfcd)],
            Backdrop::Grey => [rgb(0x8a8a8a), rgb(0x666666)],
            Backdrop::Dark => [rgb(0x2c2c2e), rgb(0x0b0b0c)],
        };
        let bright = linear(stage[0].g) > 0.18;
        let warm = rgb(if light { 0xb45309 } else { 0xffa94d });
        let cool = rgb(if light { 0x0b63c4 } else { 0x5cb8ff });
        let hue = Hsla::from(accent);
        // Reds, oranges and yellows lie at both ends of the circle.
        let odd = if hue.s > 0.1 && (hue.h < 0.2 || hue.h > 0.9) {
            cool
        } else {
            warm
        };
        Self {
            bg: bg.into(),
            surface: surface.into(),
            text: text.into(),
            muted: muted.into(),
            line: line.into(),
            accent: accent.into(),
            on_accent: if brightness > 0.3 {
                rgb(0x111111)
            } else {
                white
            }
            .into(),
            hover: Hsla::from(text).opacity(0.08),
            selected: mix(accent, if light { 0.18 } else { 0.24 }, surface).into(),
            well: if light {
                mix(bg, 0.95, text)
            } else {
                mix(bg, 0.84, black)
            }
            .into(),
            pill: Hsla::from(text).opacity(0.28),
            wave: mix(text, 0.38, surface).into(),
            grip: mix(muted, 0.7, surface).into(),
            stage,
            grid: mix(if bright { black } else { white }, 0.4, stage[0]),
            accent_rgb: accent,
            odd: odd.into(),
            odd_rgb: odd,
        }
    }

    /// Makes these the colours of the whole window, the ready-made parts included.
    pub fn apply(self, light: bool, cx: &mut App) {
        let mode = if light {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        Theme::change(mode, None, cx);
        Theme::update(cx, |theme| {
            theme.radius = px(7.);
            let c = &mut theme.colors;
            c.background = self.bg;
            c.foreground = self.text;
            c.border = self.line;
            c.window_border = self.line;
            c.muted = self.well;
            c.muted_foreground = self.muted;
            c.accent = self.hover;
            c.accent_foreground = self.text;
            c.primary = self.accent;
            c.primary_hover = self.accent;
            c.primary_active = self.accent;
            c.primary_foreground = self.on_accent;
            c.secondary = self.surface;
            c.secondary_hover = self.selected;
            c.secondary_active = self.selected;
            c.secondary_foreground = self.text;
            c.input = self.line;
            c.ring = self.accent;
            c.caret = self.text;
            c.selection = self.accent.opacity(0.35);
            c.popover = self.surface;
            c.popover_foreground = self.text;
            c.title_bar = self.surface;
            c.title_bar_border = self.line;
            c.slider_bar = self.accent;
            c.slider_thumb = self.text;
            c.scrollbar = self.surface.opacity(0.);
            c.scrollbar_thumb = self.pill;
            c.scrollbar_thumb_hover = self.muted;
        });
        cx.set_global(self);
    }
}
