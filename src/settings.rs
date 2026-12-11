//! settings.json (%APPDATA%\\tiler\\settings.json on Windows).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::LazyLock;

use regex_lite::Regex;
use serde_json::{Map, Value};

use crate::keys::{self, Action, Hotkey, Key, LALT, LCTRL, LSHIFT, LWIN};
use crate::grid::{Grid, Wide, WIDE};
use crate::layout::{self, LAYOUTS};
use crate::theme::{self, Corners, Look, CORNERS, LOOKS};

#[derive(Clone, Debug, PartialEq)]
pub struct Keybinding {
    pub keys: BTreeSet<Key>,
    /// Triggers without the activation hotkey.
    pub is_direct_mode: bool,
}

/// What tiler does with the windows a rule matches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Does {
    NeverTile,
    /// Floating to begin with, as dialogs and games are: the float command tiles it.
    OpenFloating,
    /// Tiled where tiler would float it or leave it out for what it takes it to be.
    AlwaysTile,
}

/// What a rule can say: JSON name, and what the settings window calls it.
pub const DOES: [(Does, &str, &str); 3] = [(Does::NeverTile, "NeverTile", "never tile"), (Does::OpenFloating, "OpenFloating", "open floating"), (Does::AlwaysTile, "AlwaysTile", "always tile")];

/// A rule about the windows of an app (its process name) and of a window class: each a name or a
/// regular expression, case-insensitive, and empty for any. One with neither matches nothing.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub app: String,
    pub class: String,
    pub does: Does,
    pub on: bool,
}

/// A pattern of a rule, ready to match: the name itself, or the regular expression it is, if it is one.
pub struct Matcher {
    pattern: String,
    regex: Option<Regex>,
}

impl Matcher {
    pub fn new(pattern: &str) -> Self {
        let regex = if pattern.is_empty() { None } else { Regex::new(&format!("(?i){pattern}")).ok() };
        Matcher { pattern: pattern.to_string(), regex }
    }

    /// Empty, it matches any name.
    pub fn matches(&self, name: &str) -> bool {
        self.pattern.is_empty() || name.eq_ignore_ascii_case(&self.pattern) || self.regex.as_ref().is_some_and(|r| r.is_match(name))
    }

    /// It is not a valid regular expression, and matches that name alone.
    pub fn is_plain(&self) -> bool {
        !self.pattern.is_empty() && self.regex.is_none()
    }
}

/// The rules that are on, in order, ready to be asked about windows.
pub struct Matchers(Vec<(Matcher, Matcher, Does)>);

impl Matchers {
    pub fn new(rules: &[Rule]) -> Self {
        let usable = rules.iter().filter(|rule| rule.on && !(rule.app.is_empty() && rule.class.is_empty()));
        Matchers(usable.map(|rule| (Matcher::new(&rule.app), Matcher::new(&rule.class), rule.does)).collect())
    }

    /// What the first rule that matches a window of this app and window class says of it.
    pub fn first(&self, app: &str, class: &str) -> Option<Does> {
        self.0.iter().find(|(a, c, _)| a.matches(app) && c.matches(class)).map(|rule| rule.2)
    }
}

/// Rules that never tile these apps, then these window classes, as the two lists did.
fn never_tiled(apps: Vec<String>, classes: Vec<String>) -> Vec<Rule> {
    let rule = |(app, class)| Rule { app, class, does: Does::NeverTile, on: true };
    apps.into_iter().map(|app| (app, String::new())).chain(classes.into_iter().map(|class| (String::new(), class))).map(rule).collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// The keys of the activation hotkey, modifiers by their left-hand codes; `None` when disabled.
    pub activation_hotkey: Option<BTreeSet<Key>>,
    pub activate_on_caps_lock: bool,
    pub show_startup_window: bool,
    pub notify_virtual_desktop_service_incompatibility: bool,
    pub auto_split_count: i32,
    /// How new windows are placed.
    pub layout: String,
    /// The theme of outlines, drop previews and tiler's own windows: one that is built in (see `look`) or
    /// one of the user's, by name.
    pub theme: String,
    pub delay_reposition: bool,
    pub auto_float_new_windows: bool,
    /// Games and programs that render in 3D start untiled.
    pub float_games: bool,
    pub animate_window_movement: bool,
    /// The keys that, held down, let a window be dragged from anywhere in it: modifiers only, by their
    /// left-hand codes; none when that is off.
    pub drag_modifier: BTreeSet<Key>,
    pub modifier_move_window_auto_focus: bool,
    pub window_padding: i32,
    /// Of the focus outline and the drop preview, in unscaled pixels.
    pub outline_width: i32,
    pub outline_corners: Corners,
    /// The outline in a colour of its own rather than the accent colour.
    pub override_outline_color: bool,
    /// 0xRRGGBB
    pub outline_color: u32,
    pub show_focus: bool,
    pub show_focus_during_action: bool,
    pub override_accent_color: bool,
    /// Take the accent colour from the system rather than use the application's own.
    pub system_accent_color: bool,
    /// While dragging: outline where the other windows would end up, and every tile as it is.
    pub show_affected_windows: bool,
    pub show_tiles: bool,
    /// A new window is tiled beside a tiled window of the same program.
    pub group_similar_windows: bool,
    /// 0xRRGGBB
    pub custom_accent_color: u32,
    pub keybindings: Vec<(Action, Option<Keybinding>)>,
    /// What tiler does with the windows of an app or a window class: the first rule that is on and matches decides.
    pub window_rules: Vec<Rule>,
    /// After the hotkey: the line that asks for a command key, and the list of commands under it.
    pub show_command_prompt: bool,
    pub show_context_hints: bool,
    pub multi_monitor_support: bool,
    pub sound_on_failure: bool,
    /// The grids a display can be split up into, and the one a display uses unless it has a choice of
    /// its own: 0 for none (tiles are made as windows come), else counted from 1.
    pub grids: Vec<Grid>,
    pub grid: i32,
    /// The grid each display chose, by its lasting id (see `platform::Display::id`). This machine's own,
    /// so a code for sharing leaves it out.
    pub display_grids: BTreeMap<String, i32>,
    /// Tiles look and act like windows the system has snapped: square corners, no gaps, and its snap
    /// keys (super + left and right) put the focused window on that half of its display.
    pub native_snap: bool,
}

type Flag = fn(&mut Settings) -> &mut bool;
type FlagGet = fn(&Settings) -> bool;
type Number = fn(&mut Settings) -> &mut i32;
type NumberGet = fn(&Settings) -> i32;
type Color = fn(&mut Settings) -> &mut u32;
type ColorGet = fn(&Settings) -> u32;

/// The boolean settings: JSON name, label in the settings window, mutable accessor, read accessor.
pub const FLAGS: &[(&str, &str, Flag, FlagGet)] = &[
    ("ActivateOnCapsLock", "Caps Lock works as the hotkey too", |s| &mut s.activate_on_caps_lock, |s| s.activate_on_caps_lock),
    ("ShowStartupWindow", "Show the hotkey when tiler starts", |s| &mut s.show_startup_window, |s| s.show_startup_window),
    ("NotifyVirtualDesktopServiceIncompatibility", "Warn if desktop switching won't work", |s| &mut s.notify_virtual_desktop_service_incompatibility, |s| s.notify_virtual_desktop_service_incompatibility),
    ("DelayReposition", "Show a preview while dragging", |s| &mut s.delay_reposition, |s| s.delay_reposition),
    ("AutoFloatNewWindows", "Open new windows floating", |s| &mut s.auto_float_new_windows, |s| s.auto_float_new_windows),
    ("FloatGames", "Open games and 3D apps floating", |s| &mut s.float_games, |s| s.float_games),
    ("AnimateWindowMovement", "Animations", |s| &mut s.animate_window_movement, |s| s.animate_window_movement),
    ("ModifierMoveWindowAutoFocus", "Focus the window you drag from anywhere", |s| &mut s.modifier_move_window_auto_focus, |s| s.modifier_move_window_auto_focus),
    ("ShowFocus", "Outline the focused window", |s| &mut s.show_focus, |s| s.show_focus),
    ("ShowFocusDuringAction", "Outline it while waiting for a command", |s| &mut s.show_focus_during_action, |s| s.show_focus_during_action),
    ("ShowAffectedWindows", "Show where other windows will move", |s| &mut s.show_affected_windows, |s| s.show_affected_windows),
    ("ShowTiles", "Show all tiles while dragging", |s| &mut s.show_tiles, |s| s.show_tiles),
    ("SystemAccentColor", "Use the system accent color", |s| &mut s.system_accent_color, |s| s.system_accent_color),
    ("OverrideAccentColor", "Use a custom accent color", |s| &mut s.override_accent_color, |s| s.override_accent_color),
    ("OverrideOutlineColor", "Use a custom outline color", |s| &mut s.override_outline_color, |s| s.override_outline_color),
    ("GroupSimilarWindows", "Group windows of the same app", |s| &mut s.group_similar_windows, |s| s.group_similar_windows),
    ("ShowCommandPrompt", "Show the command prompt after the hotkey", |s| &mut s.show_command_prompt, |s| s.show_command_prompt),
    ("ShowContextHints", "Show the command list after the hotkey", |s| &mut s.show_context_hints, |s| s.show_context_hints),
    ("MultiMonitorSupport", "Tile on every display", |s| &mut s.multi_monitor_support, |s| s.multi_monitor_support),
    ("SoundOnFailure", "Beep when a command fails", |s| &mut s.sound_on_failure, |s| s.sound_on_failure),
    ("NativeSnap", "Tile like snapped windows", |s| &mut s.native_snap, |s| s.native_snap),
];

/// The colours (0xRRGGBB, written as "#RRGGBBAA"): JSON name, label, mutable accessor, read accessor.
pub const COLORS: &[(&str, &str, Color, ColorGet)] = &[
    ("CustomAccentColor", "Custom accent color", |s| &mut s.custom_accent_color, |s| s.custom_accent_color),
    ("OutlineColor", "Custom outline color", |s| &mut s.outline_color, |s| s.outline_color),
];

/// The numeric settings: JSON name, label, mutable accessor, read accessor, minimum, maximum, step.
pub const NUMBERS: &[(&str, &str, Number, NumberGet, i32, i32, i32)] = &[
    ("WindowPadding", "Gap between windows (px)", |s| &mut s.window_padding, |s| s.window_padding, 0, 200, 1),
    ("OutlineWidth", "Outline thickness (px)", |s| &mut s.outline_width, |s| s.outline_width, 1, 16, 1),
    ("AutoSplitCount", "Windows per row or column (Classic)", |s| &mut s.auto_split_count, |s| s.auto_split_count, 1, 100, 1),
];

const ACTIVATION_DISABLED: &str = "None_None";
/// More grids than anyone goes through with a key.
pub const MOST_GRIDS: usize = 12;

impl Default for Settings {
    fn default() -> Self {
        Settings {
            activation_hotkey: Some(BTreeSet::from([LSHIFT, LWIN])),
            activate_on_caps_lock: false,
            show_startup_window: true,
            notify_virtual_desktop_service_incompatibility: true,
            auto_split_count: 2,
            layout: LAYOUTS[0].0.to_string(),
            theme: LOOKS[0].1.to_string(),
            delay_reposition: true,
            auto_float_new_windows: false,
            float_games: true,
            animate_window_movement: true,
            drag_modifier: BTreeSet::new(),
            modifier_move_window_auto_focus: false,
            window_padding: 4,
            outline_width: 2,
            outline_corners: Corners::Window,
            override_outline_color: false,
            outline_color: 0x0064FF,
            show_focus: false,
            show_focus_during_action: true,
            override_accent_color: false,
            system_accent_color: true,
            show_affected_windows: true,
            show_tiles: false,
            group_similar_windows: true,
            custom_accent_color: 0x0064FF,
            keybindings: default_keybindings(),
            window_rules: {
                let (apps, classes) = crate::platform::default_never_tiled();
                never_tiled(apps.iter().map(|name| name.to_string()).collect(), classes.iter().map(|name| name.to_string()).collect())
            },
            show_command_prompt: true,
            show_context_hints: true,
            multi_monitor_support: true,
            sound_on_failure: true,
            grids: vec![Grid::regular(3, 1, Wide::None, 50), Grid::regular(3, 1, Wide::Center, 50), Grid::regular(2, 1, Wide::Left, 60), Grid::regular(3, 2, Wide::None, 50)],
            grid: 0,
            display_grids: BTreeMap::new(),
            native_snap: false,
        }
    }
}

pub fn default_keybindings() -> Vec<(Action, Option<Keybinding>)> {
    let default = |a: &keys::ActionInfo| (a.action, Some(Keybinding { keys: a.default_keys.iter().copied().collect(), is_direct_mode: false }));
    Action::all().iter().map(default).collect()
}

/// Keys as another window manager has them: its name, what the settings window says of it, and the
/// commands it gives keys that work without the hotkey, each by its name and its keys as settings.json
/// writes them. `*` in a name is each of the four directions, and `<arrow>` or `<hjkl>` in its keys the
/// key that goes that way; `#` is each of 1 to 9. Every other command keeps the keys it comes with,
/// after the hotkey. All of them are on Alt: the super key's own shortcuts stay the system's.
pub struct Preset {
    pub name: &'static str,
    pub help: &'static str,
    keys: &'static [(&'static str, &'static str)],
}

pub const PRESETS: [Preset; 4] = [
    Preset { name: "tiler", help: "Every command comes after the hotkey, much as in FancyWM. No key is taken from your apps.", keys: &[] },
    Preset {
        name: "i3",
        help: "As in i3 and Sway, on Alt: Alt+arrows move the focus, and with Shift the window.",
        keys: &[
            ("MoveFocus*", "LeftAlt+<arrow>"),
            ("Move*", "LeftAlt+LeftShift+<arrow>"),
            ("OpenNextBeside", "LeftAlt+H"),
            ("OpenNextBelow", "LeftAlt+V"),
            ("ToggleFloating", "LeftAlt+LeftShift+Space"),
            ("RetileDesktop", "LeftAlt+LeftShift+R"),
            ("ToggleTiling", "LeftAlt+LeftShift+E"),
            ("SwitchToDesktop#", "LeftAlt+#"),
            ("MoveToDesktop#", "LeftAlt+LeftShift+#"),
        ],
    },
    Preset {
        name: "komorebi",
        help: "As komorebi's sample keys: Alt+H, J, K, L move the focus, and with Shift the window.",
        keys: &[
            ("MoveFocus*", "LeftAlt+<hjkl>"),
            ("Move*", "LeftAlt+LeftShift+<hjkl>"),
            ("IncreaseWidth", "LeftAlt+OemPlus"),
            ("DecreaseWidth", "LeftAlt+OemMinus"),
            ("IncreaseHeight", "LeftAlt+LeftShift+OemPlus"),
            ("DecreaseHeight", "LeftAlt+LeftShift+OemMinus"),
            ("ToggleFloating", "LeftAlt+T"),
            ("MoveOutOfGroup", "LeftAlt+OemSemicolon"),
            ("RetileDesktop", "LeftAlt+LeftShift+R"),
            ("ToggleTiling", "LeftAlt+P"),
            ("SwitchToDesktop#", "LeftAlt+#"),
            ("MoveToDesktop#", "LeftAlt+LeftShift+#"),
        ],
    },
    Preset {
        name: "GlazeWM",
        help: "As GlazeWM comes: Alt+H, J, K, L move the focus, and Alt+U, I, O, P resize the window.",
        keys: &[
            ("MoveFocus*", "LeftAlt+<hjkl>"),
            ("Move*", "LeftAlt+LeftShift+<hjkl>"),
            ("DecreaseWidth", "LeftAlt+U"),
            ("IncreaseWidth", "LeftAlt+P"),
            ("IncreaseHeight", "LeftAlt+O"),
            ("DecreaseHeight", "LeftAlt+I"),
            ("OpenNextBelow", "LeftAlt+V"),
            ("ToggleFloating", "LeftAlt+LeftShift+Space"),
            ("ToggleTiling", "LeftAlt+LeftShift+P"),
            ("RetileDesktop", "LeftAlt+LeftShift+W"),
            ("SwitchToLeftDesktop", "LeftAlt+A"),
            ("SwitchToRightDesktop", "LeftAlt+S"),
            ("SwitchToPreviousDesktop", "LeftAlt+D"),
            ("SwitchToDesktop#", "LeftAlt+#"),
            ("MoveToDesktop#", "LeftAlt+LeftShift+#"),
        ],
    },
];

impl Preset {
    /// The keys of every command with this preset.
    pub fn keybindings(&self) -> Vec<(Action, Option<Keybinding>)> {
        let mut bindings = default_keybindings();
        let mut set = |name: String, keys: String| {
            let (action, binding) = (Action::parse(&name).expect("command name"), parse_keybinding(&Value::from(keys)).expect("key names"));
            bindings.iter_mut().find(|(bound, _)| *bound == action).expect("every command has a binding").1 = Some(binding);
        };
        for &(name, keys) in self.keys {
            if name.contains('*') {
                for (way, letter) in [("Left", "H"), ("Down", "J"), ("Up", "K"), ("Right", "L")] {
                    set(name.replace('*', way), keys.replace("<arrow>", way).replace("<hjkl>", letter));
                }
            } else if name.contains('#') {
                (1..=9).for_each(|number| set(name.replace('#', &number.to_string()), keys.replace('#', &format!("D{number}"))));
            } else {
                set(name.to_string(), keys.to_string());
            }
        }
        bindings
    }
}

/// Cached keybindings for every built-in preset, built once on first use.
pub fn preset_keybindings() -> &'static [Vec<(Action, Option<Keybinding>)>] {
    static CACHED: LazyLock<Vec<Vec<(Action, Option<Keybinding>)>>> = LazyLock::new(|| PRESETS.iter().map(Preset::keybindings).collect());
    &CACHED
}

/// "LeftCtrl+Left": modifiers first.
pub fn keys_text(keys: &BTreeSet<Key>) -> String {
    let ordered = keys.iter().filter(|&&k| keys::is_modifier(k)).chain(keys.iter().filter(|&&k| !keys::is_modifier(k)));
    ordered.map(|&k| keys::key_name(k)).collect::<Vec<_>>().join("+")
}

/// Whether these keys can be the activation hotkey: a modifier or more, and at most one other key.
/// A modifier on its own will not do: it would activate all the time.
pub fn is_activation(keys: &BTreeSet<Key>) -> bool {
    let modifiers = keys.iter().filter(|&&k| keys::is_modifier(k)).count();
    modifiers >= 1 && keys.len() >= 2 && keys.len() - modifiers <= 1
}

/// Whether these keys can work without the hotkey first, as a direct keybinding: a modifier or more,
/// and exactly one other key, which is the one that is hidden from the program.
pub fn can_be_direct(keys: &BTreeSet<Key>) -> bool {
    keys.len() > 1 && keys.iter().filter(|&&k| !keys::is_modifier(k)).count() == 1
}

/// Whether these keys can be held to drag a window from anywhere in it: modifiers, one or more. Not
/// Shift, which already has a meaning while dragging (the whole row or column goes along).
pub fn is_drag_modifier(keys: &BTreeSet<Key>) -> bool {
    !keys.is_empty() && keys.iter().all(|&k| keys::is_modifier(k) && keys::normalize(k) != LSHIFT)
}

/// "LeftCtrl+Space" or, as it used to be written, "Shift_Win"; modifiers by their left-hand codes.
fn parse_keys(text: &str) -> Option<BTreeSet<Key>> {
    let key = |name: &str| match name.trim_start_matches("Left").trim_start_matches('L') {
        "Ctrl" => Some(LCTRL),
        "Alt" => Some(LALT),
        "Shift" => Some(LSHIFT),
        "Win" | "Super" => Some(LWIN),
        _ => keys::parse_key(name).map(keys::normalize),
    };
    text.split(['_', '+']).map(|name| key(name.trim())).collect()
}

/// An activation hotkey as `parse_keys` reads it; `Some(None)` is one that is turned off.
fn parse_activation(text: &str) -> Option<Option<BTreeSet<Key>>> {
    if text == ACTIVATION_DISABLED {
        return Some(None);
    }
    parse_keys(text).filter(is_activation).map(Some)
}

impl Settings {
    /// Parses settings.json; missing or malformed properties keep their defaults.
    pub fn parse(text: &str) -> Result<Settings, serde_json::Error> {
        let root: Map<String, Value> = serde_json::from_str(&strip_comments(text))?;
        // Property names are case-insensitive.
        let root: Map<String, Value> = root.into_iter().map(|(k, v)| (k.to_ascii_lowercase(), v)).collect();
        // A property under the name it had before is read as the one it has now, where that is not there.
        let renamed = |name: &str| RENAMED.iter().find(|(_, new)| new.eq_ignore_ascii_case(name)).and_then(|(old, _)| root.get(&old.to_ascii_lowercase()));
        let get = |name: &str| root.get(&name.to_ascii_lowercase()).or_else(|| renamed(name));
        let mut s = Settings::default();
        for (name, _, field, _) in FLAGS {
            if let Some(v) = get(name).and_then(Value::as_bool) {
                *field(&mut s) = v;
            }
        }
        for &(name, _, field, _, min, max, _) in NUMBERS {
            if let Some(v) = get(name).and_then(Value::as_i64) {
                *field(&mut s) = v.clamp(min as i64, max as i64) as i32;
            }
        }
        match get("WindowRules").and_then(Value::as_array) {
            // A rule that says nothing tiler knows to do (from a newer version, probably) is left out.
            Some(rules) => s.window_rules = rules.iter().filter_map(parse_rule).collect(),
            // A file from before the rules: its two lists, apps first, never tile what they name.
            None => {
                let (default_apps, default_classes) = crate::platform::default_never_tiled();
                let names = |name: &str, usual: &[&str]| get(name).and_then(Value::as_array).map_or(usual.iter().map(|name| name.to_string()).collect(), |list| list.iter().filter_map(|x| x.as_str().map(String::from)).collect());
                s.window_rules = never_tiled(names("ProcessIgnoreList", default_apps), names("ClassIgnoreList", default_classes));
            }
        }
        if let Some(name) = get("LayoutPolicy").and_then(Value::as_str).filter(|name| theme::is_name(name)) {
            let name = layout::current_name(name);
            s.layout = LAYOUTS.iter().find(|layout| layout.0.eq_ignore_ascii_case(name)).map_or(name, |layout| layout.0).to_string();
        }
        if let Some(name) = get("OutlineCorners").and_then(Value::as_str) {
            if let Some(&(corners, ..)) = CORNERS.iter().find(|(_, n, _)| n.eq_ignore_ascii_case(name)) {
                s.outline_corners = corners;
            }
        }
        if let Some(name) = get("Theme").and_then(Value::as_str).filter(|name| theme::is_name(name)) {
            // The themes that are built in go by their names however those are written, and by the names they had before.
            let name = theme::OLD_NAMES.iter().find(|old| old.0.eq_ignore_ascii_case(name)).map_or(name, |old| old.1);
            s.theme = LOOKS.iter().find(|look| look.1.eq_ignore_ascii_case(name)).map_or(name, |look| look.1).to_string();
        }
        for (name, _, field, _) in COLORS {
            if let Some(color) = get(name).and_then(Value::as_str).and_then(parse_color) {
                *field(&mut s) = color;
            }
        }
        // Anything that cannot be an activation hotkey leaves the default in place.
        if let Some(hotkey) = get("ActivationHotkey").and_then(Value::as_str).and_then(parse_activation) {
            s.activation_hotkey = hotkey;
        }
        // Before it could be other keys, dragging from anywhere was on or off, and Alt.
        s.drag_modifier = match (get("DragModifier"), get("ModifierMoveWindow").and_then(Value::as_bool)) {
            (Some(keys), _) => keys.as_str().and_then(parse_keys).filter(is_drag_modifier).unwrap_or_default(),
            (None, on) => on.filter(|&on| on).map_or_else(BTreeSet::new, |_| BTreeSet::from([LALT])),
        };
        if let Some(list) = get("Grids").and_then(Value::as_array) {
            let number = |of: &Value, name: &str, usual: i32| of.get(name).and_then(Value::as_i64).map_or(usual, |n| n.clamp(0, 100) as i32);
            // (However the middle is spelled.)
            let wide = |of: &Value| of.get("Wide").and_then(Value::as_str).and_then(|name| WIDE.iter().find(|wide| wide.1.eq_ignore_ascii_case(if name.eq_ignore_ascii_case("centre") { "center" } else { name }))).map_or(Wide::None, |wide| wide.0);
            let weights = |of: Option<&Value>| of.and_then(Value::as_array).map_or(Vec::new(), |list| list.iter().filter_map(Value::as_i64).collect());
            let grid = |of: &Value| match of.get("Columns") {
                // Each column with its width and the heights of its rows, all of them weights.
                Some(Value::Array(columns)) => Grid::of(&columns.iter().map(|column| (column.get("Width").and_then(Value::as_i64).unwrap_or(1), weights(column.get("Rows")))).collect::<Vec<_>>()),
                // Or, in short, a grid: so many columns and rows, and one column wider if that is wanted.
                _ => Grid::regular(number(of, "Columns", 3), number(of, "Rows", 1), wide(of), number(of, "Share", 50)),
            };
            s.grids = list.iter().filter(|of| of.is_object()).take(MOST_GRIDS).map(grid).collect();
        }
        let in_use = get("Grid").and_then(Value::as_i64).unwrap_or(s.grid as i64);
        s.grid = in_use.clamp(0, s.grids.len() as i64) as i32;
        if let Some(choices) = get("DisplayGrids").and_then(Value::as_object) {
            s.display_grids = choices.iter().filter_map(|(id, number)| Some((id.clone(), number.as_i64()?.clamp(0, s.grids.len() as i64) as i32))).collect();
        }
        if let Some(bindings) = get("Keybindings").and_then(Value::as_object) {
            for (name, value) in bindings {
                let Some(action) = Action::parse(name) else { continue }; // probably from a newer version
                let Some(entry) = s.keybindings.iter_mut().find(|(a, _)| *a == action) else { continue };
                if value.is_null() {
                    entry.1 = None;
                } else if let Some(binding) = parse_keybinding(value) {
                    entry.1 = Some(binding);
                }
            }
        }
        Ok(s)
    }

    /// Serialises on top of `base`, so that properties we do not know survive; those that are no more,
    /// or go by another name now, do not.
    fn to_json(&self, mut base: Map<String, Value>) -> String {
        base.retain(|k, _| !RETIRED.iter().chain(RENAMED.iter().map(|(old, _)| old)).any(|gone| k.eq_ignore_ascii_case(gone)));
        let mut set = |name: &str, value: Value| {
            base.retain(|k, _| !k.eq_ignore_ascii_case(name));
            base.insert(name.to_string(), value);
        };
        for (name, _, _, get) in FLAGS {
            set(name, Value::from(get(self)));
        }
        for (name, _, _, get, ..) in NUMBERS {
            set(name, Value::from(get(self)));
        }
        set("ActivationHotkey", Value::from(self.activation_hotkey.as_ref().map_or(ACTIVATION_DISABLED.to_string(), keys_text)));
        set("DragModifier", if self.drag_modifier.is_empty() { Value::Null } else { Value::from(keys_text(&self.drag_modifier)) });
        set("LayoutPolicy", Value::from(self.layout.clone()));
        set("Theme", Value::from(self.theme.clone()));
        set("OutlineCorners", Value::from(CORNERS.iter().find(|c| c.0 == self.outline_corners).map_or("Window", |c| c.1)));
        for (name, _, _, get) in COLORS {
            set(name, Value::from(format!("#{:06X}FF", get(self))));
        }
        set("Grid", Value::from(self.grid));
        set("DisplayGrids", Value::Object(self.display_grids.iter().map(|(id, &number)| (id.clone(), Value::from(number))).collect()));
        let grid = |s: &Grid| serde_json::json!({ "Columns": s.columns().iter().map(|column| serde_json::json!({ "Width": column.width, "Rows": column.rows() })).collect::<Vec<Value>>() });
        set("Grids", Value::from(self.grids.iter().map(grid).collect::<Vec<Value>>()));
        // Left out where it is as usual: any app, any window class, on.
        let rule = |rule: &Rule| {
            let mut out = Map::new();
            out.extend([("App", &rule.app), ("Class", &rule.class)].into_iter().filter(|(_, text)| !text.is_empty()).map(|(name, text)| (name.to_string(), Value::from(text.as_str()))));
            out.insert("Do".into(), Value::from(DOES.iter().find(|does| does.0 == rule.does).map_or("NeverTile", |does| does.1)));
            if !rule.on {
                out.insert("On".into(), Value::from(false));
            }
            Value::Object(out)
        };
        set("WindowRules", Value::from(self.window_rules.iter().map(rule).collect::<Vec<Value>>()));
        let bindings: Map<String, Value> = (self.keybindings.iter().zip(Action::all()))
            .map(|((_, binding), info)| {
                let text = binding.as_ref().map(|b| format!("{}{}", if b.is_direct_mode { "" } else { "Activation " }, keys_text(&b.keys)));
                (info.name.clone(), text.map_or(Value::Null, Value::from))
            })
            .collect();
        set("Keybindings", Value::Object(bindings));
        serde_json::to_string_pretty(&base).expect("serialisable")
    }

    /// Writes settings.json, keeping unknown properties.
    /// shortcut: comments in the file are lost on save; keep a copy, or leave the settings window alone, to keep them.
    pub fn save(&self) -> std::io::Result<()> {
        let text = std::fs::read_to_string(path()).ok();
        let existing = text.as_deref().and_then(|t| serde_json::from_str(&strip_comments(t)).ok());
        if text.is_some() && existing.is_none() {
            // A file we cannot read (a typo from editing by hand) is not ours to throw away.
            std::fs::copy(path(), path().with_extension("json.bak"))?;
        }
        std::fs::write(path(), self.to_json(existing.unwrap_or_default()))
    }

    /// A code that holds these settings, for another tiler to import: what differs from the defaults
    /// and, where they are the user's own, the style sheet of the theme and the layout as text.
    pub fn export(&self, theme: Option<&str>, layout: Option<&str>) -> String {
        let read = |settings: &Settings| serde_json::from_str::<Map<String, Value>>(&settings.to_json(Map::new())).unwrap_or_default();
        let (mut mine, usual) = (read(self), read(&Settings::default()));
        // The keybindings one by one, everything else whole.
        if let (Some(Value::Object(keys)), Some(Value::Object(usual))) = (mine.get_mut("Keybindings"), usual.get("Keybindings")) {
            keys.retain(|action, keys| usual.get(action) != Some(keys));
        }
        mine.retain(|name, value| usual.get(name) != Some(value) && value.as_object().is_none_or(|object| !object.is_empty()) && name != "DisplayGrids");
        for (name, text) in [("ThemeSheet", theme), ("LayoutRules", layout)] {
            mine.extend(text.map(|text| (name.to_string(), Value::from(text))));
        }
        format!("{CODE}{}", base64(serde_json::to_string(&mine).unwrap_or_default().as_bytes()))
    }

    /// The settings a code holds, with the style sheet and the layout that came with them. None for
    /// what is not such a code: it comes from somewhere else, and is read as carefully as a file.
    pub fn import(code: &str) -> Option<(Settings, Option<String>, Option<String>)> {
        let json = String::from_utf8(unbase64(code.trim().strip_prefix(CODE).filter(|code| code.len() < 200_000)?)?).ok()?;
        let all: Map<String, Value> = serde_json::from_str(&json).ok()?;
        let text = |name: &str| all.get(name).and_then(Value::as_str).map(String::from);
        // The displays of another machine are not this one's.
        let settings = Settings { display_grids: BTreeMap::new(), ..Settings::parse(&json).ok()? };
        Some((settings, text("ThemeSheet"), text("LayoutRules")))
    }

    /// The number of the grid a display uses (0 for none): its own choice, or else `grid`.
    pub fn grid_number(&self, display: &str) -> i32 {
        self.display_grids.get(display).copied().unwrap_or(self.grid)
    }

    /// The grid a display is split up into, if it is.
    pub fn grid_for(&self, display: &str) -> Option<Grid> {
        self.grids.get((self.grid_number(display) as usize).wrapping_sub(1)).copied()
    }

    /// Puts a display on a grid (0 for none). The main display's is also what a display tiler has not
    /// seen before starts with.
    pub fn choose_grid(&mut self, display: &str, main: bool, number: i32) {
        if !display.is_empty() {
            self.display_grids.insert(display.to_string(), number);
        }
        if main {
            self.grid = number;
        }
    }

    /// Takes a grid off the list (counted from 0): what used it uses none, and what used one after it
    /// follows it down the list.
    pub fn remove_grid(&mut self, at: usize) {
        if at >= self.grids.len() {
            return;
        }
        self.grids.remove(at);
        let gone = at as i32 + 1;
        for number in self.display_grids.values_mut().chain([&mut self.grid]) {
            *number = match (*number).cmp(&gone) {
                std::cmp::Ordering::Less => *number,
                std::cmp::Ordering::Equal => 0,
                std::cmp::Ordering::Greater => *number - 1,
            };
        }
    }

    /// The look the theme starts from: its own if it is built in, the terminal look for a theme of the user's.
    pub fn look(&self) -> Look {
        LOOKS.iter().find(|look| look.1 == self.theme).map_or(Look::Terminal, |look| look.0)
    }

    /// The hotkeys the keyboard hook has to watch for.
    pub fn hotkeys(&self) -> Vec<Hotkey> {
        let mut out = Vec::new();
        if let Some(keys) = &self.activation_hotkey {
            let (modifiers, others): (Vec<Key>, Vec<Key>) = keys.iter().partition(|&&k| keys::is_modifier(k));
            match others.as_slice() {
                // Modifiers only: any of them may be the last one pressed.
                [] => out.extend(modifiers.iter().map(|&main| Hotkey::activation(modifiers.iter().copied().filter(|&k| k != main).collect(), main))),
                &[key] => out.push(Hotkey::chord(modifiers, key)),
                _ => {}
            }
        }
        if self.activate_on_caps_lock {
            out.push(Hotkey::caps_lock());
        }
        for (action, binding) in &self.keybindings {
            let Some(binding) = binding.as_ref().filter(|b| b.is_direct_mode && can_be_direct(&b.keys)) else { continue };
            let (modifiers, others): (Vec<Key>, Vec<Key>) = binding.keys.iter().partition(|&&k| keys::is_modifier(k));
            out.push(Hotkey::direct(modifiers, others[0], *action));
        }
        // Like snapped windows, tiles go to a half with the system's snap keys, unless those are taken.
        let taken = |chord: &BTreeSet<Key>| {
            let same = |keys: &BTreeSet<Key>| keys.iter().map(|&k| keys::normalize(k)).collect::<BTreeSet<_>>() == *chord;
            self.activation_hotkey.as_ref().is_some_and(same) || self.keybindings.iter().any(|(_, b)| b.as_ref().is_some_and(|b| b.is_direct_mode && same(&b.keys)))
        };
        for (name, action) in [("Left", Action::SnapLeft), ("Right", Action::SnapRight)] {
            let key = keys::parse_key(name).expect("key name");
            if self.native_snap && !taken(&BTreeSet::from([LWIN, key])) {
                out.push(Hotkey::shared(vec![LWIN], key, action));
            }
        }
        out
    }

    /// The action bound to the keys pressed after the activation hotkey.
    pub fn command(&self, pressed: &BTreeSet<Key>) -> Option<Action> {
        let pressed: BTreeSet<Key> = pressed.iter().map(|&k| keys::normalize(k)).collect();
        self.keybindings
            .iter()
            .find(|(_, b)| b.as_ref().is_some_and(|b| b.keys.iter().map(|&k| keys::normalize(k)).collect::<BTreeSet<_>>() == pressed))
            .map(|(a, _)| *a)
    }
}

/// What a code for sharing settings begins with.
const CODE: &str = "tiler1-";
const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Bytes as text that survives being pasted anywhere: base64 in the URL alphabet, without padding.
fn base64(bytes: &[u8]) -> String {
    let mut text = String::new();
    for chunk in bytes.chunks(3) {
        let bits = chunk.iter().enumerate().fold(0u32, |bits, (i, &byte)| bits | (byte as u32) << (16 - 8 * i));
        (0..=chunk.len()).for_each(|i| text.push(BASE64[(bits >> (18 - 6 * i) & 63) as usize] as char));
    }
    text
}

fn unbase64(text: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    for chunk in text.as_bytes().chunks(4).filter(|chunk| chunk.len() > 1) {
        let mut bits = 0u32;
        for (i, character) in chunk.iter().enumerate() {
            bits |= (BASE64.iter().position(|b| b == character)? as u32) << (18 - 6 * i);
        }
        bytes.extend((0..chunk.len() - 1).map(|i| (bits >> (16 - 8 * i)) as u8));
    }
    Some(bytes)
}

/// "#RRGGBB" or "#RRGGBBAA" (alpha ignored) to 0xRRGGBB.
pub fn parse_color(text: &str) -> Option<u32> {
    let hex = text.strip_prefix('#')?;
    let value = u32::from_str_radix(hex, 16).ok()?;
    match hex.len() {
        6 => Some(value),
        8 => Some(value >> 8),
        _ => None,
    }
}

/// { "App": "steam", "Class": "SDL_app", "Do": "AlwaysTile", "On": false }, any of it but "Do" left out.
fn parse_rule(value: &Value) -> Option<Rule> {
    let text = |name: &str| value.get(name).and_then(Value::as_str).unwrap_or_default().to_string();
    let does = value.get("Do").and_then(Value::as_str).and_then(|name| DOES.iter().find(|does| does.1.eq_ignore_ascii_case(name)))?.0;
    Some(Rule { app: text("App"), class: text("Class"), does, on: value.get("On").and_then(Value::as_bool).unwrap_or(true) })
}

fn parse_keybinding(value: &Value) -> Option<Keybinding> {
    let key_set = |names: &mut dyn Iterator<Item = &str>| names.map(keys::parse_key).collect::<Option<BTreeSet<Key>>>();
    match value {
        // "LeftAlt+Left" (direct) or "Activation LeftCtrl+Left"
        Value::String(s) => {
            let chords: Vec<&str> = s.split(' ').collect();
            match chords.as_slice() {
                [keys] => Some(Keybinding { keys: key_set(&mut keys.split('+'))?, is_direct_mode: true }),
                [activation, keys] if activation.eq_ignore_ascii_case("activation") => {
                    Some(Keybinding { keys: key_set(&mut keys.split('+'))?, is_direct_mode: false })
                }
                _ => None,
            }
        }
        // v2.15: { "Keys": [...], "IsDirectMode": false }
        Value::Object(o) => {
            let get = |name: &str| o.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v);
            let keys = key_set(&mut get("Keys")?.as_array()?.iter().filter_map(Value::as_str))?;
            Some(Keybinding { keys, is_direct_mode: get("IsDirectMode").and_then(Value::as_bool).unwrap_or(false) })
        }
        // v2.3.5: ["LeftCtrl", "Left"]
        Value::Array(a) => Some(Keybinding { keys: key_set(&mut a.iter().filter_map(Value::as_str))?, is_direct_mode: false }),
        _ => None,
    }
}

/// Blanks out // and /* */ comments and trailing commas, which a settings file may have.
fn strip_comments(text: &str) -> String {
    let mut out: Vec<char> = Vec::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => in_string = false,
                _ => {}
            }
        } else if c == '/' && chars.peek() == Some(&'/') {
            while chars.next_if(|&c| c != '\n').is_some() {}
        } else if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            let mut previous = ' ';
            for c in chars.by_ref() {
                if previous == '*' && c == '/' {
                    break;
                }
                if c == '\n' {
                    out.push(c); // an error is reported by its line
                }
                previous = c;
            }
        } else if c == '}' || c == ']' {
            // Drop a comma that precedes the closing bracket.
            if let Some(i) = out.iter().rposition(|c| !c.is_whitespace()).filter(|&i| out[i] == ',') {
                out.remove(i);
            }
            out.push(c);
        } else {
            in_string = c == '"';
            out.push(c);
        }
    }
    out.into_iter().collect()
}

pub fn path() -> PathBuf {
    crate::platform::config_dir().join("settings.json")
}

/// An empty file whose presence makes tiler restart as administrator when it starts.
pub fn administrator_mode() -> PathBuf {
    path().with_file_name("administrator-mode")
}

/// Settings there are no more, under the names they had: tiles always fill the display, a group of
/// one is never kept, there are no tabs, a drop beside a window needs no wait at its edge, and rules
/// took the place of the lists of what is never tiled, and the keys to drag a window from anywhere took
/// the place of Alt + drag on or off. A file that has them still reads; they are not written back.
const RETIRED: [&str; 12] = ["AllocateNewPanelSpace", "AutoCollapsePanels", "TabBarHeight", "PanelHeight", "TabBarFontSize", "PanelFontSize", "GroupSimilarAs", "GroupSimilarMode", "SplitDelay", "ProcessIgnoreList", "ClassIgnoreList", "ModifierMoveWindow"];

/// Settings by the names they had before, and their names now: a file that has the old ones reads
/// as it did, and is written back with the new ones.
const RENAMED: [(&str, &str); 3] = [("PanelTheme", "Theme"), ("Segmentations", "Grids"), ("Segmentation", "Grid")];

/// What a fresh install writes: the defaults.
pub fn default_json() -> String {
    Settings::default().to_json(Map::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::Direction;

    #[test]
    fn default_file_round_trips() {
        let parsed = Settings::parse(&default_json()).unwrap();
        assert_eq!(Settings::default(), parsed);
        // Shift+Win in either order
        assert_eq!(2, parsed.hotkeys().len());
    }

    /// A file from before the settings that are no more (the tabs' among them, by any name they had)
    /// reads as it did otherwise, and saving it drops them; so are the keys of commands there are no more.
    #[test]
    fn retired_settings_still_read_and_are_not_written_back() {
        let text = r#"{ "AllocateNewPanelSpace": false, "autocollapsepanels": true, "ShowFocus": false, "Unknown": 1,
            "TabBarHeight": 30, "PanelHeight": 2, "tabbarfontsize": 20, "PanelFontSize": 9, "GroupSimilarAs": "Tabs", "GroupSimilarMode": "Stack", "SplitDelay": 500,
            "Keybindings": { "OpenNextAsTab": "Activation T", "CreateStackPanel": "LeftAlt+S" } }"#;
        let parsed = Settings::parse(text).unwrap();
        assert_eq!(Settings { show_focus: false, ..Settings::default() }, parsed);
        // From before the prompt could be turned off: it shows, as it always did.
        assert!(parsed.show_command_prompt && Settings::parse(r#"{ "ShowContextHints": false }"#).unwrap().show_command_prompt);
        let written = parsed.to_json(serde_json::from_str(text).unwrap()).to_ascii_lowercase();
        for gone in ["allocatenewpanelspace", "autocollapsepanels", "tabbar", "panelheight", "panelfontsize", "groupsimilaras", "groupsimilarmode", "splitdelay", "opennextastab", "createstackpanel"] {
            assert!(!written.contains(gone) && written.contains("unknown"), "{gone} in {written}");
        }
    }

    /// A file from before settings, their values, layouts, themes and keybindings were renamed reads
    /// as one written with the names they have now, and is written back with those alone.
    #[test]
    fn a_file_with_the_old_names_reads_as_one_with_the_new() {
        let old = r#"{ "PanelTheme": "windows", "LayoutPolicy": "MasterStack",
            "Segmentations": [{ "Columns": 2 }, { "Columns": 4 }], "Segmentation": 2,
            "Keybindings": { "ToggleManager": "Activation F12", "PullWindowUp": null, "NextSegmentation": "LeftAlt+G" } }"#;
        let new = r#"{ "Theme": "System", "LayoutPolicy": "MainAndColumn",
            "Grids": [{ "Columns": 2 }, { "Columns": 4 }], "Grid": 2,
            "Keybindings": { "ToggleTiling": "Activation F12", "MoveOutOfGroup": null, "NextGrid": "LeftAlt+G" } }"#;
        let parsed = Settings::parse(old).unwrap();
        assert_eq!(Settings::parse(new).unwrap(), parsed);
        assert_eq!(("System", "MainAndColumn", 2), (parsed.theme.as_str(), parsed.layout.as_str(), parsed.grid));
        let written = parsed.to_json(serde_json::from_str(old).unwrap());
        for gone in ["\"Panel", "Segmentation", "MasterStack", "\"windows\"", "ToggleManager", "PullWindowUp"] {
            assert!(!written.to_ascii_lowercase().contains(&gone.to_ascii_lowercase()), "{gone} in {written}");
        }
        assert_eq!(parsed, Settings::parse(&written).unwrap());
    }

    /// Alt + drag on or off, from before the keys could be others, reads as Alt or none, and is written
    /// back as the keys alone. Either side of a key will do; Shift, or what is not modifiers, turns it off.
    #[test]
    fn alt_drag_on_or_off_reads_as_the_drag_keys() {
        let old = r#"{ "ModifierMoveWindow": true, "ModifierMoveWindowAutoFocus": true }"#;
        let on = Settings::parse(old).unwrap();
        assert_eq!((BTreeSet::from([LALT]), true), (on.drag_modifier.clone(), on.modifier_move_window_auto_focus));
        assert!(Settings::parse(r#"{ "ModifierMoveWindow": false }"#).unwrap().drag_modifier.is_empty());
        let written = on.to_json(serde_json::from_str(old).unwrap());
        assert!(!written.contains("\"ModifierMoveWindow\"") && written.contains(r#""DragModifier": "LeftAlt""#), "{written}");
        assert_eq!(on, Settings::parse(&written).unwrap());
        assert_eq!(BTreeSet::from([LCTRL, LWIN]), Settings::parse(r#"{ "DragModifier": "RightCtrl+LeftWin", "ModifierMoveWindow": true }"#).unwrap().drag_modifier);
        for off in ["null", r#""LeftShift""#, r#""LeftAlt+RightShift""#, r#""LeftAlt+A""#, r#""""#, "1"] {
            let text = format!(r#"{{ "DragModifier": {off}, "ModifierMoveWindow": true }}"#);
            assert!(Settings::parse(&text).unwrap().drag_modifier.is_empty(), "{off}");
        }
    }

    /// Tiling like snapped windows brings the snap keys along, but not over a chord the user has bound
    /// to something else.
    #[test]
    fn the_snap_keys_come_with_the_snapped_look() {
        let snapping = |s: &Settings| ["SnapLeft", "SnapRight"].map(|action| format!("{:?}", s.hotkeys()).contains(action));
        let mut s = Settings::default();
        assert_eq!([false, false], snapping(&s));
        s.native_snap = true;
        assert_eq!([true, true], snapping(&s));
        // With the right-hand key, it is the same chord.
        s.keybindings[0].1 = Some(Keybinding { keys: BTreeSet::from([keys::RWIN, keys::parse_key("Left").unwrap()]), is_direct_mode: true });
        assert_eq!([false, true], snapping(&s));
    }

    /// Any settings come back from the file as they were written, and a file we wrote has nothing
    /// in it for the cleaning to take.
    #[test]
    fn any_settings_survive_being_saved() {
        // Text that looks like what a file is cleaned of: comments, trailing commas, quotes.
        fn text(rng: &mut crate::prop::Rng) -> String {
            (0..rng.below(12)).map(|_| ['a', '/', '*', '"', '\\', ',', '}', ']', ' ', '\n', 'é'][rng.below(11)]).collect()
        }
        crate::prop::check(300, |rng| {
            let mut s = Settings::default();
            FLAGS.iter().for_each(|(_, _, field, _)| *field(&mut s) = rng.flip());
            NUMBERS.iter().for_each(|&(_, _, field, _, min, max, _)| *field(&mut s) = rng.range(min, max));
            COLORS.iter().for_each(|(_, _, field, _)| *field(&mut s) = rng.below(0x100_0000) as u32);
            s.layout = ["Auto", "Spiral", "MainAndColumn", "my layout"][rng.below(4)].to_string();
            s.theme = ["Terminal", "System", "my theme", "night-2"][rng.below(4)].to_string();
            s.outline_corners = CORNERS[rng.below(CORNERS.len())].0;
            s.window_rules = (0..rng.below(4)).map(|_| Rule { app: [String::new(), text(rng)][rng.below(2)].clone(), class: [String::new(), text(rng)][rng.below(2)].clone(), does: DOES[rng.below(3)].0, on: rng.flip() }).collect();
            s.activation_hotkey = [None, Some(BTreeSet::from([LCTRL, 0x20])), Some(BTreeSet::from([LALT, LSHIFT, LWIN]))][rng.below(3)].clone();
            s.drag_modifier = [BTreeSet::new(), BTreeSet::from([LALT]), BTreeSet::from([LCTRL, LWIN]), BTreeSet::from([LCTRL, LALT, LWIN])][rng.below(4)].clone();
            s.grids = (0..rng.below(5)).map(|_| Grid::of(&(0..rng.range(1, 6)).map(|_| (rng.range(1, 2000) as i64, (0..rng.range(1, 4)).map(|_| rng.range(1, 2000) as i64).collect())).collect::<Vec<_>>())).collect();
            s.grid = rng.range(0, s.grids.len() as i32);
            s.display_grids = (0..rng.below(4)).map(|_| (text(rng), rng.range(0, s.grids.len() as i32))).collect();
            for (_, binding) in &mut s.keybindings {
                *binding = (rng.below(4) > 0).then(|| Keybinding { keys: (0..rng.range(1, 3)).map(|_| rng.range(1, 254) as Key).collect(), is_direct_mode: rng.flip() });
            }
            let json = s.to_json(Map::new());
            assert_eq!(json, strip_comments(&json));
            assert_eq!(s, Settings::parse(&json).unwrap());
            // And they come out of a code as they went in, with what was sent along.
            let (sheet, layout) = (rng.flip().then(|| text(rng)), rng.flip().then(|| text(rng)));
            let shared = Settings { display_grids: BTreeMap::new(), ..s.clone() };
            assert_eq!(Some((shared, sheet.clone(), layout.clone())), Settings::import(&s.export(sheet.as_deref(), layout.as_deref())));
        });
    }

    /// Checked for every one there is: a hotkey that can activate (each choice of modifiers, alone
    /// or with any other key) is read back as it was written.
    #[test]
    fn every_activation_hotkey_is_read_back() {
        for choice in 1..16 {
            let modifiers = [LCTRL, LALT, LSHIFT, LWIN].into_iter().enumerate().filter(|(i, _)| choice >> i & 1 == 1).map(|(_, key)| key);
            for other in (0..=255).filter(|&key| !keys::is_modifier(key)).map(Some).chain([None]) {
                let keys: BTreeSet<Key> = modifiers.clone().chain(other).collect();
                if is_activation(&keys) {
                    assert_eq!(Some(Some(keys.clone())), parse_activation(&keys_text(&keys)), "{}", keys_text(&keys));
                }
            }
        }
    }

    /// Cleaning a file of comments and trailing commas keeps every line where it was (errors are
    /// reported by line), and nothing a file can hold makes reading it fail any other way than with an error.
    #[test]
    fn any_file_can_be_cleaned_and_read() {
        crate::prop::check(3000, |rng| {
            let text: String = (0..rng.below(60)).map(|_| ['a', '/', '*', '"', '\\', ',', '}', ']', '{', '[', ' ', '\n', ':', '1'][rng.below(14)]).collect();
            let cleaned = strip_comments(&text);
            assert_eq!(text.matches('\n').count(), cleaned.matches('\n').count(), "{text:?} became {cleaned:?}");
            let _ = Settings::parse(&text);
        });
    }

    #[test]
    fn errors_are_on_the_line_the_file_has_them() {
        let text = "{\n// one\n/* two\nthree */\n\"WindowPadding\": oops\n}";
        assert_eq!(5, Settings::parse(text).unwrap_err().line());
    }

    #[test]
    fn comments_trailing_commas_and_case() {
        let text = r#"{
            // line comment
            "windowPadding": 12, /* block
            comment */
            "ProcessIgnoreList": ["a//b", "c\"/*d",],
            "ActivationHotkey": "Ctrl_Alt_Win",
            "ActivateOnCapsLock": true,
        }"#;
        let s = Settings::parse(text).unwrap();
        assert_eq!(12, s.window_padding);
        assert_eq!("Auto", s.layout);
        assert_eq!("MainAndColumn", Settings::parse(r#"{"layoutPolicy": "mainandcolumn"}"#).unwrap().layout);
        assert_eq!((Look::Terminal, Look::System), (s.look(), Settings::parse(r#"{"Theme": "system"}"#).unwrap().look()));
        // A theme of the user's is kept by name; what could not be a file name is not taken for one.
        let named = |name: &str| Settings::parse(&format!(r#"{{"Theme": "{name}"}}"#)).unwrap().theme;
        assert_eq!(("my theme".to_string(), "Terminal".to_string()), (named("my theme"), named("../../secrets")));
        assert_eq!((Corners::Window, Corners::Square), (s.outline_corners, Settings::parse(r#"{"OutlineCorners": "square"}"#).unwrap().outline_corners));
        assert_eq!(vec!["a//b", "c\"/*d"], s.window_rules.iter().take(2).map(|rule| rule.app.as_str()).collect::<Vec<_>>());
        assert_eq!(Some(BTreeSet::from([LCTRL, LALT, LWIN])), s.activation_hotkey);
        assert_eq!(Some(0x123456), parse_color("#123456"));
        assert_eq!(Some(0xAABBCC), parse_color("#aabbccdd"));
        assert_eq!(None, parse_color("#abc"));
        assert_eq!(None, parse_color("C0C0C0"));
        assert_eq!(4, s.hotkeys().len());
        assert!(Settings::parse("{ nope").is_err());
        assert_eq!(None, Settings::parse(r#"{"ActivationHotkey": "None_None"}"#).unwrap().activation_hotkey);
        assert!(Settings::parse(r#"{"ActivationHotkey": "bogus"}"#).unwrap().activation_hotkey.is_some());
        // A hotkey of one's own: modifiers and one other key, pressed like a direct keybinding.
        let custom = Settings::parse(r#"{"ActivationHotkey": "RightCtrl+Space"}"#).unwrap();
        assert_eq!((Some(BTreeSet::from([LCTRL, 0x20])), 1), (custom.activation_hotkey.clone(), custom.hotkeys().len()));
        assert_eq!(custom, Settings::parse(&custom.to_json(Map::new())).unwrap());
        // A modifier alone, or two other keys, would get in the way of typing.
        assert!(!is_activation(&BTreeSet::from([LSHIFT])) && !is_activation(&BTreeSet::from([LCTRL, 0x41, 0x42])));
    }

    /// A file from before the rules reads its two lists as rules that never tile, apps first, in their
    /// order; a list it does not have is as it was by default. Written back, it has the rules alone.
    #[test]
    fn the_old_lists_are_read_as_rules() {
        let never = |app: &str, class: &str| Rule { app: app.into(), class: class.into(), does: Does::NeverTile, on: true };
        let old = r#"{ "ProcessIgnoreList": ["steam", "^Code"], "classignorelist": ["SDL_app"] }"#;
        let s = Settings::parse(old).unwrap();
        assert_eq!(vec![never("steam", ""), never("^Code", ""), never("", "SDL_app")], s.window_rules);
        assert_eq!(vec![never("Taskmgr", ""), never("", "x")], Settings::parse(r#"{ "ClassIgnoreList": ["x"] }"#).unwrap().window_rules);
        assert_eq!(Settings::default().window_rules, vec![never("Taskmgr", ""), never("", "OperationStatusWindow"), never("", "RAIL_WINDOW")]);
        let written = s.to_json(serde_json::from_str(old).unwrap());
        assert!(!written.to_ascii_lowercase().contains("ignorelist"), "{written}");
        assert_eq!(s, Settings::parse(&written).unwrap());
        // As the file has it: what is as usual left out, "Do" always there.
        let file: Value = serde_json::from_str(&default_json()).unwrap();
        assert_eq!(serde_json::json!([{ "App": "Taskmgr", "Do": "NeverTile" }, { "Class": "OperationStatusWindow", "Do": "NeverTile" }, { "Class": "RAIL_WINDOW", "Do": "NeverTile" }]), file["WindowRules"]);
        // The rules win where a file has both; an empty list of them is a list.
        assert!(Settings::parse(r#"{ "WindowRules": [], "ProcessIgnoreList": ["steam"] }"#).unwrap().window_rules.is_empty());
        // What a rule says is read however it is written; one that says nothing tiler knows to do is left out.
        let read = Settings::parse(r#"{ "WindowRules": [{ "App": "firefox", "Do": "alwaystile" }, { "Class": "^Chrome_.*", "Do": "OpenFloating", "On": false }, { "App": "x", "Do": "Teleport" }, { "App": "y" }, 7] }"#).unwrap();
        assert_eq!(vec![Rule { does: Does::AlwaysTile, ..never("firefox", "") }, Rule { does: Does::OpenFloating, on: false, ..never("", "^Chrome_.*") }], read.window_rules);
        // A code from before the rules still imports.
        let code = format!("{CODE}{}", base64(br#"{"ProcessIgnoreList":["steam"]}"#));
        assert_eq!(vec![never("steam", ""), never("", "OperationStatusWindow"), never("", "RAIL_WINDOW")], Settings::import(&code).unwrap().0.window_rules);
    }

    /// Rules are tried from the top, and the first that is on and matches decides. A rule matches when
    /// its app and its window class both do; an empty pattern is any, and a rule with neither matches nothing.
    #[test]
    fn the_first_rule_that_matches_decides() {
        let rule = |app: &str, class: &str, does, on| Rule { app: app.into(), class: class.into(), does, on };
        let rules = Matchers::new(&[
            rule("steam", "", Does::NeverTile, false),
            rule("steam", "SDL_app", Does::AlwaysTile, true),
            rule("^st", "", Does::OpenFloating, true),
            rule("", "", Does::NeverTile, true),
            rule("", "Chrome_WidgetWin_1", Does::NeverTile, true),
        ]);
        assert_eq!(Some(Does::AlwaysTile), rules.first("Steam", "sdl_APP"));
        assert_eq!(Some(Does::OpenFloating), rules.first("steam", "steamwebhelper"));
        assert_eq!(Some(Does::NeverTile), rules.first("code", "Chrome_WidgetWin_1"));
        assert_eq!(None, rules.first("notepad", "Notepad"));
        // A name or a regular expression, case-insensitive; what is not a valid regular expression
        // matches that name alone. A name matches the names that have it in them, as it always did.
        let (regex, plain) = (Matcher::new("^fire(fox)?$"), Matcher::new("a(b"));
        assert!(regex.matches("FireFox") && regex.matches("fire") && !regex.matches("firefox2") && !regex.is_plain());
        assert!(plain.is_plain() && plain.matches("A(B") && !plain.matches("ab"));
        assert!(Matcher::new("code").matches("VSCode") && Matcher::new("").matches("anything") && !Matcher::new("").is_plain());
    }

    #[test]
    fn grids_are_read_whatever_they_hold() {
        // A grid in short, as the first files had it, and columns one by one.
        let s = Settings::parse(r#"{ "Grid": 9, "Grids": [{ "Columns": 99, "Wide": "centre" }, 7, { "Rows": 3, "Wide": "Right", "Share": 5 },
            { "Columns": [{ "Width": 3, "Rows": [1, "x", 2] }, {}, { "Width": -4, "Rows": [5, 5, 5, 5, 5, 5] }] }] }"#).unwrap();
        assert_eq!(vec![Grid::regular(6, 1, Wide::Center, 50), Grid::regular(3, 3, Wide::Right, 20), Grid::of(&[(3, vec![1, 2]), (1, vec![1]), (1, vec![5, 5, 5, 5])])], s.grids);
        assert_eq!((3, Some(s.grids[2])), (s.grid, s.grid_for("any display")));
        assert_eq!(None, Settings::default().grid_for("any display"));
    }

    /// Each display uses the grid it chose, and one that chose none uses `Grid`, as every display did in
    /// a file from before the choice was theirs. The choices are this machine's: a code leaves them out.
    #[test]
    fn each_display_uses_its_own_grid() {
        let text = r#"{ "Grids": [{ "Columns": 2 }, { "Columns": 3 }, { "Columns": 4 }], "Grid": 1,
            "DisplayGrids": { "\\\\?\\DISPLAY#AAA0001#5&1&0&UID4352": 3, "\\\\?\\DISPLAY#BBB0002#5&1&0&UID4353": 0, "past the list": 9, "no number": "two" } }"#;
        let s = Settings::parse(text).unwrap();
        let grid = |display: &str| s.grid_for(display).map(|grid| grid.columns().len());
        assert_eq!([Some(4), None, Some(2), Some(4), Some(2)], [r"\\?\DISPLAY#AAA0001#5&1&0&UID4352", r"\\?\DISPLAY#BBB0002#5&1&0&UID4353", "never seen", "past the list", "no number"].map(grid));
        assert_eq!(s, Settings::parse(&s.to_json(Map::new())).unwrap());
        let old = Settings::parse(r#"{ "Grids": [{ "Columns": 2 }, { "Columns": 3 }], "Grid": 2 }"#).unwrap();
        assert!(old.display_grids.is_empty() && old.grid_for("any display") == Some(old.grids[1]));
        let (shared, ..) = Settings::import(&s.export(None, None)).unwrap();
        assert_eq!(Settings { display_grids: BTreeMap::new(), ..s.clone() }, shared);
        // Chosen on the main display, a grid is what a display that has never been seen starts with.
        let mut s = s;
        s.choose_grid("main", true, 2);
        s.choose_grid("other", false, 3);
        assert_eq!((2, 2, 3, 2), (s.grid, s.grid_number("main"), s.grid_number("other"), s.grid_number("never seen")));
    }

    /// Taking a grid off the list leaves what used it with none, and what used one after it with that one still.
    #[test]
    fn removing_a_grid_keeps_the_choices() {
        let mut s = Settings { grid: 3, display_grids: BTreeMap::from([("a".into(), 1), ("b".into(), 2), ("c".into(), 3), ("d".into(), 0), ("e".into(), 4)]), ..Settings::default() };
        let fourth = s.grids[3];
        s.remove_grid(2);
        assert_eq!((3, 0), (s.grids.len(), s.grid));
        assert_eq!(BTreeMap::from([("a".into(), 1), ("b".into(), 2), ("c".into(), 0), ("d".into(), 0), ("e".into(), 3)]), s.display_grids);
        assert_eq!(Some(fourth), s.grid_for("e"));
        s.remove_grid(7);
        assert_eq!(3, s.grids.len());
    }

    /// A preset gives no two commands the same keys, makes direct only what can be, never takes the
    /// hotkey's keys, and is read back from the file as it was written. The first is the keys as they come.
    #[test]
    fn presets_never_set_keys_twice() {
        assert_eq!(default_keybindings(), PRESETS[0].keybindings());
        let hotkey = Settings::default().activation_hotkey.unwrap();
        for preset in &PRESETS {
            let bindings = preset.keybindings();
            let bound: Vec<&Keybinding> = bindings.iter().filter_map(|(_, binding)| binding.as_ref()).collect();
            let sets: BTreeSet<BTreeSet<Key>> = bound.iter().map(|binding| binding.keys.iter().map(|&k| keys::normalize(k)).collect()).collect();
            assert_eq!((Action::all().len(), false), (sets.len(), sets.contains(&hotkey)), "{}", preset.name);
            assert!(bound.iter().all(|binding| !binding.is_direct_mode || can_be_direct(&binding.keys)), "{}", preset.name);
            let settings = Settings { keybindings: bindings, ..Settings::default() };
            assert_eq!(settings, Settings::parse(&settings.to_json(Map::new())).unwrap(), "{}", preset.name);
        }
        // Those of other window managers work without the hotkey: the focus moves on Alt.
        for preset in &PRESETS[1..] {
            let focus = preset.keybindings().into_iter().find(|(action, _)| *action == Action::MoveFocus(Direction::Left)).unwrap().1.unwrap();
            assert!(focus.is_direct_mode && focus.keys.contains(&LALT), "{}", preset.name);
        }
    }

    #[test]
    fn keybinding_formats() {
        let text = r#"{ "Keybindings": {
            "MoveFocusLeft": "LeftAlt+H",
            "MoveFocusRight": "Activation L",
            "MoveFocusUp": null,
            "MoveFocusDown": { "Keys": ["LeftCtrl", "J"], "IsDirectMode": true },
            "SwapLeft": ["LeftShift", "H"],
            "SwapRight": "Activation NoSuchKey",
            "FromTheFuture": "Activation X"
        } }"#;
        let s = Settings::parse(text).unwrap();
        let binding = |a: Action| s.keybindings.iter().find(|(x, _)| *x == a).unwrap().1.clone();
        let keys = |names: &[&str]| names.iter().map(|n| keys::parse_key(n).unwrap()).collect::<BTreeSet<_>>();
        assert_eq!(Some(Keybinding { keys: keys(&["LeftAlt", "H"]), is_direct_mode: true }), binding(Action::MoveFocus(Direction::Left)));
        assert_eq!(Some(Keybinding { keys: keys(&["L"]), is_direct_mode: false }), binding(Action::MoveFocus(Direction::Right)));
        assert_eq!(None, binding(Action::MoveFocus(Direction::Up)));
        assert_eq!(Some(Keybinding { keys: keys(&["LeftCtrl", "J"]), is_direct_mode: true }), binding(Action::MoveFocus(Direction::Down)));
        assert_eq!(Some(Keybinding { keys: keys(&["LeftShift", "H"]), is_direct_mode: false }), binding(Action::Swap(Direction::Left)));
        // An unknown key keeps the default binding.
        assert_eq!(Some(Keybinding { keys: keys(&["LeftShift", "Right"]), is_direct_mode: false }), binding(Action::Swap(Direction::Right)));

        // Two direct hotkeys on top of the two activation variants.
        assert_eq!(4, s.hotkeys().len());
        // Commands match regardless of which side the modifier is on.
        assert_eq!(Some(Action::Swap(Direction::Right)), s.command(&keys(&["RightShift", "Right"])));
        assert_eq!(Some(Action::MoveFocus(Direction::Right)), s.command(&keys(&["L"])));
        assert_eq!(None, s.command(&keys(&["Up"])));

        // Saving keeps unknown properties and round-trips ours.
        let base: Map<String, Value> = serde_json::from_str(r#"{ "RemindToRateReview": false, "windowpadding": 1 }"#).unwrap();
        let json = s.to_json(base);
        assert!(json.contains("RemindToRateReview") && !json.contains("windowpadding"));
        assert!(json.contains(r#""MoveFocusLeft": "LeftAlt+H""#) && json.contains(r#""MoveFocusUp": null"#));
        assert_eq!(s, Settings::parse(&json).unwrap());
    }
}
