//! Themes: the colours, lengths and fonts of everything tiler draws. Two are built in; each theme may
//! have a style sheet of its own, %APPDATA%\\tiler\\themes\\<name>.css, which the settings window writes.
//!
//! A CSS theme engine for the GDI overlay: the usual selectors, but
//! only the properties that have a GDI equivalent.

use std::path::PathBuf;

use std::sync::LazyLock;

use regex_lite::Regex;

use crate::settings::Settings;

/// The palette in use, for what is painted without a theme at hand (the settings window, the icon),
/// and the terminal look's own: near-black, greys, and one warm accent. 0xRRGGBB.
pub mod ink {
    use std::sync::{PoisonError, RwLock};

    use super::Palette;

    pub const ACCENT: u32 = 0xFAB283;
    pub const TERMINAL: Palette = Palette { background: 0x0A0A0A, surface: 0x131313, hover: 0x181818, border: 0x262626, text: 0xE4E4E4, muted: 0x8C8C8C, dim: 0x5A5A5A, accent: ACCENT };

    static CURRENT: RwLock<Palette> = RwLock::new(TERMINAL);

    /// Makes this the palette in use, with an accent that can be read on its background.
    pub fn set(palette: &Palette) {
        *CURRENT.write().unwrap_or_else(PoisonError::into_inner) = Palette { accent: readable(palette.accent, palette.background), ..*palette };
    }

    fn current() -> Palette {
        *CURRENT.read().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn bg() -> u32 {
        current().background
    }

    pub fn surface() -> u32 {
        current().surface
    }

    pub fn hover() -> u32 {
        current().hover
    }

    pub fn rule() -> u32 {
        current().border
    }

    pub fn text() -> u32 {
        current().text
    }

    pub fn muted() -> u32 {
        current().muted
    }

    pub fn dim() -> u32 {
        current().dim
    }

    /// The system's, a custom one or `ACCENT`, or the theme's own: one that can be read on `bg`.
    pub fn accent() -> u32 {
        current().accent
    }

    /// Whether dark text goes on this colour.
    pub fn light(color: u32) -> bool {
        luma(color) > 127
    }

    /// A colour that stands out on `background`: darkened on a light one, lightened on a dark one.
    pub fn readable(color: u32, background: u32) -> u32 {
        if light(background) { on_light(color) } else { legible(color) }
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

/// The preset looks of everything tiler draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// A terminal's: dark, monospace, the warm accent.
    Terminal,
    /// As the system itself looks: its greys, its font, its accent colour, light or dark mode.
    System,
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
pub const LOOKS: &[(Look, &str, &str)] = &[(Look::Terminal, "Terminal", "Terminal"), (Look::System, "System", "System")];

/// What everything tiler draws besides the outlines is painted with: the pop-up, the settings
/// window. 0xRRGGBB.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Palette {
    pub background: u32,
    /// What stands on the background: buttons, text fields.
    pub surface: u32,
    /// What is under the cursor.
    pub hover: u32,
    /// Rules and borders.
    pub border: u32,
    pub text: u32,
    pub muted: u32,
    pub dim: u32,
    pub accent: u32,
}

type Role = fn(&mut Palette) -> &mut u32;

/// The colours of the palette by the names a style sheet gives them: `:root { --text: #eee }`.
pub const PALETTE: [(&str, Role); 8] = [
    ("--background", |p| &mut p.background),
    ("--surface", |p| &mut p.surface),
    ("--hover", |p| &mut p.hover),
    ("--border", |p| &mut p.border),
    ("--text", |p| &mut p.text),
    ("--text-muted", |p| &mut p.muted),
    ("--text-dim", |p| &mut p.dim),
    ("--accent", |p| &mut p.accent),
];

/// Colours are 0xRRGGBB; lengths are unscaled pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    /// The terminal look: monospace text everywhere.
    pub mono: bool,
    pub focus_border: u32,
    pub focus_border_width: i32,
    /// `None`: the outline takes after the window it goes around.
    pub focus_radius: Option<i32>,
    /// Where a dragged window would land.
    pub preview_border: u32,
    pub palette: Palette,
    /// The font of the pop-up and the settings window; `None` is the look's own.
    pub text_font: Option<String>,
    /// The pop-up's own colours, where a style sheet gives it some (see `hint`), and its edge.
    pub hint_background: Option<u32>,
    pub hint_text: Option<u32>,
    pub hint_border: Option<u32>,
    /// Its border's thickness, 0 for none: at most `THICKEST_HINT_BORDER`.
    pub hint_border_width: i32,
    pub hint_radius: i32,
}

/// The thickest border the pop-up takes: more would crowd its text.
pub const THICKEST_HINT_BORDER: i32 = 16;

/// The accent colour the settings ask for; `system` is the system's, if it tells.
pub fn accent_of(settings: &Settings, system: Option<u32>) -> u32 {
    // The custom colour if one is set, else the system's (the Windows look always asks for it), else our own.
    let system = system.filter(|_| settings.system_accent_color || settings.look() == Look::System);
    if settings.override_accent_color { settings.custom_accent_color } else { system.unwrap_or(ink::ACCENT) }
}

/// Whether what tiler draws around tiles has round corners: where the system rounds windows, unless
/// the tiles are to look like windows it has snapped, which are square (see `Settings::native_snap`).
/// A style sheet's own radius still wins.
pub fn rounded(settings: &Settings, system: bool) -> bool {
    system && !settings.native_snap
}

impl Theme {
    /// `rounded`: whether tiler draws round corners (see `rounded`). `dark` only matters to the
    /// system look; the terminal look is always dark.
    pub fn new(look: Look, accent: u32, dark: bool, rounded: bool) -> Self {
        let terminal = look == Look::Terminal;
        // The system's neutral greys: its backdrop, a raised layer, what is under the cursor, its
        // hairlines, and its primary, secondary and disabled text.
        let palette = match (terminal, dark) {
            (true, _) => Palette { accent, ..ink::TERMINAL },
            (false, true) => Palette { background: 0x202020, surface: 0x2C2C2C, hover: 0x2D2D2D, border: 0x363636, text: 0xFFFFFF, muted: 0xC8C8C8, dim: 0x878787, accent },
            (false, false) => Palette { background: 0xF3F3F3, surface: 0xFBFBFB, hover: 0xE9E9E9, border: 0xC4C4C4, text: 0x1A1A1A, muted: 0x5C5C5C, dim: 0x8F8F8F, accent },
        };
        Theme {
            mono: terminal,
            focus_border: accent,
            focus_border_width: 2,
            focus_radius: None,
            preview_border: accent,
            palette,
            text_font: None,
            hint_background: None,
            hint_text: None,
            hint_border: None,
            hint_border_width: 1,
            hint_radius: if rounded { 4 } else { 0 },
        }
    }

    /// The pop-up's background, text and border colours, corner radius and border thickness: its
    /// own colours where the style sheet gives them, else the palette's.
    pub fn hint(&self) -> (u32, u32, u32, i32, i32) {
        (self.hint_background.unwrap_or(self.palette.background), self.hint_text.unwrap_or(self.palette.text), self.hint_border.unwrap_or(self.palette.border), self.hint_radius, self.hint_border_width)
    }

    /// The theme the settings describe, before its style sheet is applied: the look that is its
    /// base, with the accent (see `accent_of`) and the outline chosen there.
    pub fn from_settings(settings: &Settings, accent: u32, dark: bool, rounded: bool) -> Theme {
        let look = settings.look();
        // The terminal look is dark whatever the system is: there the accent has to be legible.
        let mut theme = Theme::new(look, if look == Look::Terminal { ink::legible(accent) } else { accent }, dark, rounded);
        theme.focus_border_width = settings.outline_width;
        theme.focus_radius = match settings.outline_corners {
            Corners::Window => None,
            Corners::Square => Some(0),
            Corners::Round => Some(8),
        };
        if settings.override_outline_color {
            (theme.focus_border, theme.preview_border) = (settings.outline_color, settings.outline_color);
        }
        theme
    }

    /// Everything a style sheet can set, as (selector, property, value), the palette first; no value
    /// where the theme leaves the matter to the system.
    fn declarations(&self) -> Vec<(&'static str, &'static str, Option<String>)> {
        let (color, pixels) = (|c: u32| Some(format!("#{c:06x}")), |v: i32| Some(format!("{v}px")));
        let family = |font: &Option<String>| font.as_ref().map(|font| format!("\"{font}\""));
        let mut palette = self.palette;
        let mut out: Vec<_> = PALETTE.iter().map(|&(name, role)| (":root", name, color(*role(&mut palette)))).collect();
        out.extend([
            (":root", "font-family", family(&self.text_font)),
            ("window:focus", "border-color", color(self.focus_border)),
            ("window:focus", "border-width", pixels(self.focus_border_width)),
            ("window:focus", "border-radius", self.focus_radius.and_then(pixels)),
            ("window.preview", "border-color", color(self.preview_border)),
            ("hint", "background", self.hint_background.and_then(color)),
            ("hint", "color", self.hint_text.and_then(color)),
            ("hint", "border-color", self.hint_border.and_then(color)),
            ("hint", "border-width", pixels(self.hint_border_width)),
            ("hint", "border-radius", pixels(self.hint_radius)),
        ]);
        out
    }

    /// The theme as a style sheet: all of it, or only what it changes about `base`. Applied to that
    /// base (or, all of it, to any theme) it gives this theme again.
    pub fn to_css(&self, base: Option<&Theme>) -> String {
        let ours = self.declarations();
        let split = ours.iter().take_while(|(selector, ..)| *selector == ":root").count();
        let root = blocks(&ours[..split], base.map(Theme::declarations).as_deref());
        // What the outlines take from the palette is compared with what they would take from this one.
        let theirs = base.map(|base| {
            let mut base = base.clone();
            base.apply_css(&root);
            base.declarations().split_off(split)
        });
        let rest = blocks(&ours[split..], theirs.as_deref());
        if root.is_empty() || rest.is_empty() { root + &rest } else { root + "\n" + &rest }
    }

    /// Applies the rules of a style sheet. Unknown selectors and properties are ignored.
    /// shortcut: gradients collapse to their first colour and drop shadows are ignored, GDI has
    /// neither; switch the overlay to Direct2D to support them.
    pub fn apply_css(&mut self, css: &str) {
        static COMMENTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)/\*.*?\*/").expect("regex"));
        let css = COMMENTS.replace_all(css, "");
        // The palette first, wherever it is in the sheet: what the outlines take from it, their own rules override.
        for root in [true, false] {
            for rule in css.split('}') {
                let Some((selectors, declarations)) = rule.split_once('{') else { continue };
                let selectors = selectors.split(',').map(str::trim).map(|selector| OLD_SELECTORS.iter().find(|old| old.0 == selector).map_or(selector, |old| old.1));
                for selector in selectors.filter(|&selector| (selector == ":root") == root) {
                    for (property, value) in declarations.split(';').filter_map(|d| d.split_once(':')) {
                        self.set(selector, property.trim(), value.trim());
                    }
                }
            }
        }
    }

    /// `value` with the colour of the palette put in for each `var(--name)`; for one the palette
    /// has no colour of, `var(--name, fallback)` is its fallback.
    fn resolve(&self, value: &str) -> String {
        static VAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"var\(\s*(--[\w-]+)\s*(?:,([^)]*))?\)").expect("regex"));
        let mut palette = self.palette;
        VAR.replace_all(value, |found: &regex_lite::Captures| match PALETTE.iter().find(|p| p.0 == &found[1]) {
            Some((_, role)) => format!("#{:06x}", role(&mut palette)),
            None => found.get(2).map_or("", |fallback| fallback.as_str()).trim().to_string(),
        })
        .into_owned()
    }

    fn set(&mut self, selector: &str, property: &str, value: &str) {
        let value = &self.resolve(value);
        let (color, length) = (parse_color(value), parse_length(value));
        if let (":root", Some((_, role)), Some(color)) = (selector, PALETTE.iter().find(|p| p.0 == property), color) {
            *role(&mut self.palette) = color;
            // The outlines take the accent (see `apply_css`).
            if property == "--accent" {
                (self.focus_border, self.preview_border) = (color, color);
            }
        }
        let hint: Option<&mut Option<u32>> = match (selector, property) {
            ("hint", "background-color" | "background") => Some(&mut self.hint_background),
            ("hint", "color") => Some(&mut self.hint_text),
            ("hint", "border-color") => Some(&mut self.hint_border),
            _ => None,
        };
        if let (Some(target), Some(color)) = (hint, color) {
            *target = Some(color);
        }
        let target: Option<&mut u32> = match (selector, property) {
            ("window:focus", "border-color") => Some(&mut self.focus_border),
            ("window.preview", "border-color") => Some(&mut self.preview_border),
            _ => None,
        };
        if let (Some(target), Some(color)) = (target, color) {
            *target = color;
        }
        // The first of the families listed, without its quotes.
        let family = value.split(',').next().map(|font| font.trim().trim_matches(['"', '\'']).to_string()).filter(|font| !font.is_empty());
        match (selector, property) {
            ("window:focus", "border-width") => self.focus_border_width = length.unwrap_or(self.focus_border_width),
            ("window:focus", "border-radius") => self.focus_radius = length.or(self.focus_radius),
            ("hint", "border-width") => self.hint_border_width = length.map_or(self.hint_border_width, |length| length.min(THICKEST_HINT_BORDER)),
            ("hint", "border-radius") => self.hint_radius = length.unwrap_or(self.hint_radius),
            (":root", "font-family") => self.text_font = family.or(self.text_font.take()),
            // The tab bars are gone; the font a sheet gave them is everything's, unless it names one for that.
            ("tab-bar", "font-family") => self.text_font = self.text_font.take().or(family),
            _ => {}
        }
    }
}

/// Declarations as rules, one for each selector in turn; with `theirs` (at the same places), only
/// those that differ from them.
fn blocks(ours: &[(&str, &str, Option<String>)], theirs: Option<&[(&str, &str, Option<String>)]>) -> String {
    let (mut css, mut open) = (String::new(), "");
    for (i, (selector, property, value)) in ours.iter().enumerate() {
        let Some(value) = value.as_ref().filter(|&value| theirs.is_none_or(|theirs| theirs[i].2.as_ref() != Some(value))) else { continue };
        if *selector != open {
            css += &format!("{}{selector} {{\n", if open.is_empty() { "" } else { "}\n\n" });
            open = *selector;
        }
        css += &format!("    {property}: {value};\n");
    }
    css + if open.is_empty() { "" } else { "}\n" }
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

/// Where the style sheets of the themes are, one file each.
pub fn dir() -> PathBuf {
    crate::settings::path().with_file_name("themes")
}

/// What a theme can be called: letters, digits, spaces, dashes and underscores, so that its name is a file name and nothing else.
pub fn is_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 64 && name.chars().all(|c| c.is_ascii_alphanumeric() || " -_".contains(c))
}

/// The style sheet of a theme: what was changed about a theme that is built in, or all of one that was made.
pub fn path(name: &str) -> PathBuf {
    dir().join(format!("{name}.css"))
}

/// Looks that are built in by the names they had before, and their names now: the system look was
/// called after one system once.
pub const OLD_NAMES: [(&str, &str); 1] = [("Windows", "System")];

/// Selectors by the names they had before, and their names now: a sheet that uses them still reads.
const OLD_SELECTORS: [(&str, &str); 2] = [("panel-bar", "tab-bar"), ("panel.preview", "window.preview")];

/// A style sheet that was written for a look under the name it had before is its style sheet, and
/// not a theme of the user's own.
pub fn keep_old_sheet() {
    for (old, new) in OLD_NAMES.map(|(old, new)| (path(old), path(new))) {
        if old.exists() && !new.exists() {
            let _ = std::fs::rename(old, new);
        }
    }
}

/// Every theme there is to choose from: the ones built in, then those with a style sheet of their own.
pub fn names() -> Vec<String> {
    let built_in = |name: &str| LOOKS.iter().any(|look| look.1.eq_ignore_ascii_case(name));
    let files = std::fs::read_dir(dir()).into_iter().flatten().flatten().map(|entry| entry.path());
    let mut own: Vec<String> = files.filter(|path| path.extension().is_some_and(|e| e.eq_ignore_ascii_case("css"))).filter_map(|path| Some(path.file_stem()?.to_str()?.to_string())).filter(|name| is_name(name) && !built_in(name)).collect();
    own.sort_by_key(|name| name.to_lowercase());
    LOOKS.iter().map(|look| look.1.to_string()).chain(own).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A style sheet is the user's to write, typos and all: whatever is in it, applying it does not
    /// fail, and leaves colours that are colours and lengths the overlay can draw. And any accent
    /// colour is made one that can be read, on the dark background and on a light taskbar.
    #[test]
    fn any_style_sheet_and_any_accent_will_do() {
        const WORDS: &[&str] = &["tab-bar", "window:focus", "tab", "tab:active", "hint", ":root", "--background", "--accent", "--text-muted", "var(", "--nothing", "{", "}", ":", ";", ",", "#", "fff", "1e", "rgb(", "rgba(1,2", ")", "border-radius", "border-width", "border-color", "background", "color", "font-family", "-", "9999px", "0.5px", "nan", "inf", "/*", "*/", " ", "\n", "é"];
        crate::prop::check(3000, |rng| {
            let css: String = (0..rng.below(40)).map(|_| WORDS[rng.below(WORDS.len())]).collect();
            let mut theme = Theme::new(Look::Terminal, 0x0064FF, true, true);
            theme.apply_css(&css);
            let hint = theme.hint();
            for length in [theme.focus_border_width, theme.focus_radius.unwrap_or(0), hint.3] {
                assert!((0..=64).contains(&length), "{length} from {css:?}");
            }
            assert!((0..=THICKEST_HINT_BORDER).contains(&hint.4), "{} from {css:?}", hint.4);
            let p = theme.palette;
            for color in [theme.focus_border, theme.preview_border, hint.0, hint.1, hint.2, p.background, p.surface, p.hover, p.border, p.text, p.muted, p.dim, p.accent] {
                assert!(color <= 0xFFFFFF, "{color:x} from {css:?}");
            }
            let accent = rng.below(0x100_0000) as u32;
            let (light, dark) = (ink::legible(accent), ink::on_light(accent));
            assert_eq!((light, dark), (ink::legible(light), ink::on_light(dark)), "{accent:06x}");
            assert!(light <= 0xFFFFFF && dark <= 0xFFFFFF);
        });
    }

    /// Any theme can be written down and read back: all of it onto any theme, or what it changes
    /// about a base onto that base. The settings window stores themes this way.
    #[test]
    fn any_theme_survives_being_written_as_a_style_sheet() {
        fn any(rng: &mut crate::prop::Rng, base: Option<&Theme>) -> Theme {
            let mut theme = Theme::new([Look::Terminal, Look::System][rng.below(2)], 0, rng.flip(), rng.flip());
            let p = &mut theme.palette;
            for color in [&mut theme.focus_border, &mut theme.preview_border, &mut p.background, &mut p.surface, &mut p.hover, &mut p.border, &mut p.text, &mut p.muted, &mut p.dim, &mut p.accent] {
                *color = rng.below(0x100_0000) as u32;
            }
            (theme.focus_border_width, theme.hint_radius, theme.hint_border_width) = (rng.range(0, 64), rng.range(0, 64), rng.range(0, THICKEST_HINT_BORDER));
            // What a base settles, a style sheet can change but not take back: it has no word for "none".
            let settled = |by: fn(&Theme) -> bool| base.is_some_and(by);
            theme.focus_radius = (rng.flip() || settled(|b| b.focus_radius.is_some())).then(|| rng.range(0, 64));
            theme.text_font = (rng.flip() || settled(|b| b.text_font.is_some())).then(|| ["Consolas", "Segoe UI Variable Text", "Comic Sans MS"][rng.below(3)].to_string());
            theme.hint_background = (rng.flip() || settled(|b| b.hint_background.is_some())).then(|| rng.below(0x100_0000) as u32);
            theme.hint_text = (rng.flip() || settled(|b| b.hint_text.is_some())).then(|| rng.below(0x100_0000) as u32);
            theme.hint_border = (rng.flip() || settled(|b| b.hint_border.is_some())).then(|| rng.below(0x100_0000) as u32);
            // Monospace or not belongs to the look.
            theme.mono = base.map_or(theme.mono, |b| b.mono);
            theme
        }
        crate::prop::check(2000, |rng| {
            let base = any(rng, None);
            let theme = any(rng, Some(&base));
            for sheet in [theme.to_css(None), theme.to_css(Some(&base))] {
                let mut read = base.clone();
                read.apply_css(&sheet);
                assert_eq!(theme, read, "from {base:?} by way of\n{sheet}");
            }
            assert_eq!("", base.to_css(Some(&base)));
        });
    }

    /// Text and muted text can be read in every look that is built in, light and dark: at least 4.5 to 1
    /// against the background and the raised surface, as WCAG measures contrast.
    #[test]
    fn the_built_in_looks_are_legible() {
        let luminance = |color: u32| {
            let linear = |channel: u32| {
                let c = channel as f64 / 255.0;
                if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * linear(color >> 16 & 0xFF) + 0.7152 * linear(color >> 8 & 0xFF) + 0.0722 * linear(color & 0xFF)
        };
        let contrast = |a: u32, b: u32| (luminance(a).max(luminance(b)) + 0.05) / (luminance(a).min(luminance(b)) + 0.05);
        for (look, dark) in [(Look::Terminal, true), (Look::System, true), (Look::System, false)] {
            let p = Theme::new(look, ink::ACCENT, dark, true).palette;
            for (ink, on) in [(p.text, p.background), (p.text, p.surface), (p.muted, p.background), (p.muted, p.surface)] {
                assert!(contrast(ink, on) >= 4.5, "{look:?} {dark}: #{ink:06x} on #{on:06x} is {:.2} to 1", contrast(ink, on));
            }
        }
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
        assert!(terminal.mono && terminal.palette.background == ink::TERMINAL.background && terminal.focus_border == ink::ACCENT);
        let mut theme = Theme::new(Look::System, 0x0064FF, true, true);
        let before = theme.clone();
        theme.apply_css(
            "/* the README example */
            window:focus, window.preview { border-color: rgb(255,128,0); border-width: 0.5px; filter: drop-shadow(0px 0px 8px white); }
            hint { background: linear-gradient(30deg, red 0%, blue 20%, green 40%); border-radius: 12px }
            unknown-thing { color: red }",
        );
        let expected = Theme { focus_border: 0xFF8000, focus_border_width: 1, preview_border: 0xFF8000, hint_background: Some(0xFF0000), hint_radius: 12, ..before.clone() };
        assert_eq!(expected, theme);
        // Until a style sheet says otherwise, the outline has the corners of its window.
        theme.apply_css("window:focus { border-radius: 3px }");
        assert_eq!(Some(3), theme.focus_radius);
    }

    /// The pop-up's border is a pixel thick until a sheet says otherwise, as it was before sheets could;
    /// none at all for 0, and never thicker than `THICKEST_HINT_BORDER`.
    #[test]
    fn the_pop_up_border_is_one_pixel_unless_a_sheet_says_otherwise() {
        let read = |css: &str| {
            let mut theme = Theme::new(Look::System, 0x0064FF, true, true);
            theme.apply_css(css);
            theme.hint_border_width
        };
        assert_eq!([1, 1, 0, 3, THICKEST_HINT_BORDER], ["", "hint { border-color: #123456; border-radius: 8px }", "hint { border-width: 0 }", "hint { border-width: 3px }", "hint { border-width: 99px }"].map(read));
        // The looks that are built in print it, as they do the outline's.
        assert!(Theme::new(Look::Terminal, ink::ACCENT, true, false).to_css(None).contains("hint {\n    border-width: 1px;\n    border-radius: 0px;\n}"));
    }

    /// A sheet from before: what it says of tab bars and tabs, by any name they had, reads without a
    /// word and changes nothing, and is not written back. Only the font it gave the tab bars stays,
    /// as the font of everything, written back under `:root`; one the palette names wins.
    #[test]
    fn old_sheets_keep_only_the_font_of_their_tab_bars() {
        let read = |css: &str| {
            let mut theme = Theme::new(Look::System, 0x0064FF, true, true);
            theme.apply_css(css);
            theme
        };
        let plain = read("");
        for old in [
            "tab-bar { background: #102030; border-color: #405060; border-width: 2px; border-radius: 6px; font-family: 'Fira Code', monospace; font-size: 13px }
            tab { color: #abc }
            tab:active { background-color: #010203; color: #112233 }",
            "panel-bar { background: #102030; border-color: #405060; border-width: 2px; border-radius: 6px; font-family: 'Fira Code'; font-size: 13px }
            panel-bar-tab { color: #abc }
            panel-bar-handle { background-color: #010203 }
            panel-bar-button { color: #112233 }",
        ] {
            let theme = read(old);
            assert_eq!(Theme { text_font: Some("Fira Code".into()), ..plain.clone() }, theme, "{old}");
            assert_eq!(":root {\n    font-family: \"Fira Code\";\n}\n", theme.to_css(Some(&plain)));
            assert!(!theme.to_css(None).contains("tab") && !theme.to_css(None).contains("panel"), "{}", theme.to_css(None));
        }
        assert_eq!(Some("Fira Sans"), read("tab-bar { font-family: 'Fira Code' }\n:root { font-family: 'Fira Sans' }").text_font.as_deref());
        let both = read("panel.preview { border-color: #ff8000 }\npanel-bar { font-size: 20px; font-family: 'Fira Code' }");
        assert_eq!((0xFF8000, Some("Fira Code")), (both.preview_border, both.text_font.as_deref()));
    }

    /// The palette is written once and everything takes it: the outlines, the pop-up and the
    /// settings window. Whatever a sheet says of an outline or of the pop-up itself wins, wherever it says it.
    #[test]
    fn a_palette_is_written_once_for_everything() {
        let mut theme = Theme::new(Look::System, 0x0078D4, true, true);
        theme.apply_css(
            "window:focus { border-color: var(--text-dim) }
            hint { border-color: var(--accent); border-radius: 0px }
            :root { --background: #1e2430; --surface: #283040; --border: #3b4252; --text: #eceff4; --text-muted: #9aa5b8; --text-dim: #6b7487; --accent: #88c0d0; font-family: 'Fira Sans' }
            window.preview { border-color: var(--nothing, #ff0000) }",
        );
        let palette = Palette { background: 0x1E2430, surface: 0x283040, hover: 0x2D2D2D, border: 0x3B4252, text: 0xECEFF4, muted: 0x9AA5B8, dim: 0x6B7487, accent: 0x88C0D0 };
        assert_eq!(palette, theme.palette);
        // The outlines' own rules win, though the palette came after them; `var()` is the palette's colour, or the fallback.
        assert_eq!((0x6B7487, 0xFF0000), (theme.focus_border, theme.preview_border));
        // The pop-up, square, with its own border.
        assert_eq!((0x1E2430, 0xECEFF4, 0x88C0D0, 0, 1), theme.hint());
        assert_eq!(Some("Fira Sans"), theme.text_font.as_deref());
        // The settings window shows it, its accent legible on a light background too.
        assert_eq!(ink::legible(0x88C0D0), ink::readable(0x88C0D0, palette.background));
        assert!(ink::readable(0x88C0D0, 0xF3F3F3) < 0x88C0D0 && ink::light(0xF3F3F3) && !ink::light(palette.background));
        // A theme written with it starts with it, and is read back the same.
        let sheet = theme.to_css(None);
        assert!(sheet.starts_with(":root {\n    --background: #1e2430;\n"), "{sheet}");
        let mut read = Theme::new(Look::Terminal, 0, true, false);
        read.apply_css(&sheet);
        assert_eq!(Theme { mono: true, ..theme }, read);
    }
}
