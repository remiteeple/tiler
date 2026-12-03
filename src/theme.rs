//! Colours of the overlay, optionally overridden by %APPDATA%\\tiler\\themes\\custom.css.
//!
//! A CSS theme engine for the GDI overlay: the usual selectors, but
//! only the properties that have a GDI equivalent.

use std::path::PathBuf;

use std::sync::LazyLock;

use regex_lite::Regex;

/// The application's own colours (settings window, toasts, icon, the terminal look of the bars):
/// near-black, greys, and one warm accent. 0xRRGGBB.
pub mod ink {
    pub const BG: u32 = 0x0A0A0A;
    pub const PANEL: u32 = 0x131313;
    pub const HOVER: u32 = 0x181818;
    pub const RULE: u32 = 0x262626;
    pub const TEXT: u32 = 0xE4E4E4;
    pub const MUTED: u32 = 0x8C8C8C;
    pub const DIM: u32 = 0x5A5A5A;
    pub const ACCENT: u32 = 0xFAB283;

    static CURRENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(ACCENT);

    /// The accent in use: the system's, a custom one or `ACCENT`, light enough to read on `BG`.
    pub fn accent() -> u32 {
        CURRENT.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn set_accent(color: u32) {
        CURRENT.store(legible(color), std::sync::atomic::Ordering::Relaxed);
    }

    fn luma(c: u32) -> u32 {
        (2126 * (c >> 16 & 0xFF) + 7152 * (c >> 8 & 0xFF) + 722 * (c & 0xFF)) / 10000
    }

    /// Darkens a colour, a fifth of the way to black at a time, until it stands out on a light background.
    pub fn on_light(mut color: u32) -> u32 {
        while luma(color) > 150 {
            color = [16, 8, 0].iter().fold(0, |out, shift| out | ((color >> shift & 0xFF) * 4 / 5) << shift);
        }
        color
    }

    /// Lightens a colour, a fifth of the way to white at a time, until it can be read on the dark background.
    pub fn legible(mut color: u32) -> u32 {
        while luma(color) < 110 {
            color = [16, 8, 0].iter().fold(0, |out, shift| {
                let channel = color >> shift & 0xFF;
                out | (channel + (255 - channel) / 5 + 1).min(255) << shift
            });
        }
        color
    }
}

/// The preset looks of panel bars and outlines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// Like the settings window: dark, monospace, the warm accent.
    Terminal,
    /// Native Windows 11: Mica, the system font, accent colour, light or dark mode and text size.
    Windows,
}

/// The corners of the outline around the focused window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corners {
    /// Those of the window it goes around.
    Window,
    Square,
    Round,
}

/// Every choice of corners with its settings.json name and its label.
pub const CORNERS: &[(Corners, &str, &str)] = &[(Corners::Window, "Window", "Match the window"), (Corners::Square, "Square", "Square"), (Corners::Round, "Round", "Rounded")];

/// Every look with its settings.json name and its label.
pub const LOOKS: &[(Look, &str, &str)] = &[(Look::Terminal, "Terminal", "Terminal"), (Look::Windows, "Windows", "Windows 11")];

/// Colours are 0xRRGGBB; lengths are unscaled pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    /// Monospace text on the bars.
    pub mono: bool,
    /// Used where the system has no backdrop, or once a style sheet sets a background.
    pub bar_background: u32,
    /// Draw the bars on the system backdrop (Mica) where there is one.
    pub bar_backdrop: bool,
    pub bar_border: u32,
    pub bar_border_width: i32,
    pub bar_radius: i32,
    pub tab_text: u32,
    /// The tab of the focused window.
    pub active_tab_background: u32,
    pub active_tab_text: u32,
    pub focus_border: u32,
    pub focus_border_width: i32,
    /// `None`: the outline takes after the window it goes around.
    pub focus_radius: Option<i32>,
    /// Where a dragged window would land.
    pub preview_border: u32,
}

impl Theme {
    /// `rounded`: whether windows have rounded corners on this system. `dark` only matters to the
    /// Windows look; the terminal look is always dark.
    pub fn new(look: Look, accent: u32, dark: bool, rounded: bool) -> Self {
        if look == Look::Terminal {
            return Theme {
                mono: true,
                bar_background: ink::BG,
                bar_backdrop: false,
                bar_border: ink::RULE,
                bar_border_width: 0,
                bar_radius: if rounded { 4 } else { 0 },
                tab_text: ink::MUTED,
                active_tab_background: 0x1E1E1E,
                active_tab_text: ink::TEXT,
                focus_border: accent,
                focus_border_width: 2,
                focus_radius: None,
                preview_border: accent,
            };
        }
        Theme {
            mono: false,
            bar_background: if dark { 0x202020 } else { 0xF3F3F3 },
            bar_backdrop: true,
            bar_border: if dark { 0x000000 } else { 0xFFFFFF },
            bar_border_width: 0,
            bar_radius: if rounded { 4 } else { 0 },
            // Windows' secondary and primary text, and the layer a selected tab is made of.
            tab_text: if dark { 0xC8C8C8 } else { 0x5C5C5C },
            active_tab_background: if dark { 0x2C2C2C } else { 0xFBFBFB },
            active_tab_text: if dark { 0xFFFFFF } else { 0x000000 },
            focus_border: accent,
            focus_border_width: 2,
            focus_radius: None,
            preview_border: accent,
        }
    }

    /// Applies the rules of a style sheet. Unknown selectors and properties are ignored.
    /// shortcut: gradients collapse to their first colour and drop shadows are ignored, GDI has
    /// neither; switch the overlay to Direct2D to support them.
    pub fn apply_css(&mut self, css: &str) {
        static COMMENTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)/\*.*?\*/").expect("regex"));
        for rule in COMMENTS.replace_all(css, "").split('}') {
            let Some((selectors, declarations)) = rule.split_once('{') else { continue };
            for selector in selectors.split(',').map(str::trim) {
                for (property, value) in declarations.split(';').filter_map(|d| d.split_once(':')) {
                    self.set(selector, property.trim(), value.trim());
                }
            }
        }
    }

    fn set(&mut self, selector: &str, property: &str, value: &str) {
        let (color, length) = (parse_color(value), parse_length(value));
        let target: Option<&mut u32> = match (selector, property) {
            ("panel-bar", "background-color" | "background" | "background-image") => Some(&mut self.bar_background),
            ("panel-bar", "border-color") => Some(&mut self.bar_border),
            ("panel-bar-tab", "color") => Some(&mut self.tab_text),
            ("panel-bar-handle" | "panel-bar-button", "background-color") => Some(&mut self.active_tab_background),
            ("panel-bar-handle" | "panel-bar-button", "color") => Some(&mut self.active_tab_text),
            ("window:focus", "border-color") => Some(&mut self.focus_border),
            ("window.preview" | "panel.preview", "border-color") => Some(&mut self.preview_border),
            _ => None,
        };
        if let (Some(target), Some(color)) = (target, color) {
            *target = color;
            self.bar_backdrop &= !(selector == "panel-bar" && property.starts_with("background"));
        }
        let target: Option<&mut i32> = match (selector, property) {
            ("panel-bar", "border-width") => Some(&mut self.bar_border_width),
            ("panel-bar", "border-radius") => Some(&mut self.bar_radius),
            ("window:focus", "border-width") => Some(&mut self.focus_border_width),
            _ => None,
        };
        if let (Some(target), Some(length)) = (target, length) {
            *target = length;
        }
        if (selector, property) == ("window:focus", "border-radius") {
            self.focus_radius = length.or(self.focus_radius);
        }
    }
}

/// The first colour mentioned in a CSS value.
fn parse_color(value: &str) -> Option<u32> {
    static COLOR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)#[0-9a-f]{3,8}\b|rgba?\(([^)]*)\)|\b(white|black|red|green|blue|orange|yellow|gr[ae]y|purple)\b").expect("regex"));
    let found = COLOR.captures(value)?;
    let text = found.get(0)?.as_str().to_ascii_lowercase();
    if let Some(hex) = text.strip_prefix('#') {
        let digit = |i: usize| u32::from_str_radix(&hex[i..=i], 16).ok();
        return match hex.len() {
            3 => Some((digit(0)? * 17) << 16 | (digit(1)? * 17) << 8 | (digit(2)? * 17)),
            6 | 8 => u32::from_str_radix(&hex[..6], 16).ok(),
            _ => None,
        };
    }
    if let Some(arguments) = found.get(1) {
        let mut channels = arguments.as_str().split(',').map(|c| c.trim().parse::<f32>().ok().map(|v| v.clamp(0.0, 255.0) as u32));
        return Some(channels.next()?? << 16 | channels.next()?? << 8 | channels.next()??);
    }
    Some(match text.as_str() {
        "white" => 0xFFFFFF,
        "black" => 0x000000,
        "red" => 0xFF0000,
        "green" => 0x008000,
        "blue" => 0x0000FF,
        "orange" => 0xFFA500,
        "yellow" => 0xFFFF00,
        "purple" => 0x800080,
        _ => 0x808080,
    })
}

/// "2px" or "0.5px"; anything above zero is at least one pixel.
fn parse_length(value: &str) -> Option<i32> {
    let number: f32 = value.trim_end_matches("px").trim().parse().ok()?;
    Some(if number > 0.0 { number.round().clamp(1.0, 64.0) as i32 } else { 0 })
}

pub fn path() -> PathBuf {
    crate::settings::path().with_file_name("themes").join("custom.css")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A style sheet is the user's to write, typos and all: whatever is in it, applying it does not
    /// fail, and leaves colours that are colours and lengths the overlay can draw. And any accent
    /// colour is made one that can be read, on the dark background and on a light taskbar.
    #[test]
    fn any_style_sheet_and_any_accent_will_do() {
        const WORDS: &[&str] = &["panel-bar", "window:focus", "panel-bar-tab", "{", "}", ":", ";", ",", "#", "fff", "1e", "rgb(", "rgba(1,2", ")", "border-radius", "border-width", "border-color", "background", "color", "-", "9999px", "0.5px", "nan", "inf", "/*", "*/", " ", "\n", "é"];
        crate::prop::check(3000, |rng| {
            let css: String = (0..rng.below(40)).map(|_| WORDS[rng.below(WORDS.len())]).collect();
            let mut theme = Theme::new(Look::Terminal, 0x0064FF, true, true);
            theme.apply_css(&css);
            for length in [theme.bar_border_width, theme.bar_radius, theme.focus_border_width, theme.focus_radius.unwrap_or(0)] {
                assert!((0..=64).contains(&length), "{length} from {css:?}");
            }
            for color in [theme.bar_background, theme.bar_border, theme.tab_text, theme.active_tab_background, theme.active_tab_text, theme.focus_border, theme.preview_border] {
                assert!(color <= 0xFFFFFF, "{color:x} from {css:?}");
            }
            let accent = rng.below(0x100_0000) as u32;
            let (light, dark) = (ink::legible(accent), ink::on_light(accent));
            assert_eq!((light, dark), (ink::legible(light), ink::on_light(dark)), "{accent:06x}");
            assert!(light <= 0xFFFFFF && dark <= 0xFFFFFF);
        });
    }

    #[test]
    fn css_overrides_defaults() {
        // An accent too dark for the dark background is lightened; one that is not is left alone.
        assert_eq!(ink::ACCENT, ink::legible(ink::ACCENT));
        // On a light taskbar it is the other way round: a pale accent is darkened, a dark one left alone.
        assert_eq!(0x000080, ink::on_light(0x000080));
        assert!(ink::on_light(ink::ACCENT) != ink::ACCENT && ink::on_light(0xFFFFFF) < 0xA0A0A0);
        let navy = ink::legible(0x000080);
        assert!(navy & 0xFF > navy >> 16 && navy >> 8 & 0xFF >= 0x60, "{navy:06X}");
        let terminal = Theme::new(Look::Terminal, ink::ACCENT, false, true);
        assert!(terminal.mono && !terminal.bar_backdrop && terminal.bar_background == ink::BG && terminal.focus_border == ink::ACCENT);
        let mut theme = Theme::new(Look::Windows, 0x0064FF, true, true);
        assert!(theme.bar_backdrop && theme.bar_background == 0x202020);
        theme.apply_css(
            "/* the README example */
            panel-bar {
                border-color: white;
                border-width: 1px;
                border-radius: 12px;
                filter: drop-shadow(0px 0px 8px white);
                background-image: linear-gradient(30deg, red 0%, blue 20%, green 40%);
            }
            panel-bar-tab { color: #abc }
            panel-bar-handle, panel-bar-button { background-color: rgba(1, 2, 3, 0.5); color: #11223344; }
            window:focus, window.preview, panel.preview { border-color: rgb(255,128,0); border-width: 0.5px; }
            unknown-thing { color: red }",
        );
        let expected = Theme {
            mono: false,
            bar_background: 0xFF0000,
            bar_backdrop: false,
            bar_border: 0xFFFFFF,
            bar_border_width: 1,
            bar_radius: 12,
            tab_text: 0xAABBCC,
            active_tab_background: 0x010203,
            active_tab_text: 0x112233,
            focus_border: 0xFF8000,
            focus_border_width: 1,
            focus_radius: None,
            preview_border: 0xFF8000,
        };
        assert_eq!(expected, theme);
        // Until a style sheet says otherwise, the outline has the corners of its window.
        theme.apply_css("window:focus { border-radius: 3px }");
        assert_eq!(Some(3), theme.focus_radius);
    }
}
