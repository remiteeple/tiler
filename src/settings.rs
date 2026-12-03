//! settings.json (%APPDATA%\\tiler\\settings.json on Windows).

use std::collections::BTreeSet;
use std::path::PathBuf;

use serde_json::{Map, Value};

use crate::keys::{self, Action, Hotkey, Key, LALT, LCTRL, LSHIFT, LWIN};
use crate::layout::{Grouping, GROUPINGS, LAYOUTS};
use crate::segments::{Segments, Wide, WIDE};
use crate::theme::{self, Corners, Look, CORNERS, LOOKS};

#[derive(Clone, Debug, PartialEq)]
pub struct Keybinding {
    pub keys: BTreeSet<Key>,
    /// Triggers without the activation hotkey.
    pub is_direct_mode: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// The keys of the activation hotkey, modifiers by their left-hand codes; `None` when disabled.
    pub activation_hotkey: Option<BTreeSet<Key>>,
    pub activate_on_caps_lock: bool,
    pub show_startup_window: bool,
    pub notify_virtual_desktop_service_incompatibility: bool,
    pub allocate_new_panel_space: bool,
    pub auto_collapse_panels: bool,
    pub auto_split_count: i32,
    /// How new windows are placed.
    pub layout: String,
    /// The theme of panel bars and outlines: one that is built in (see `look`) or one of the user's, by name.
    pub theme: String,
    pub delay_reposition: bool,
    /// How long (milliseconds) a dragged window is held at the edge of another before it is offered
    /// a place beside it. Until then the edge is as good as the middle: the two would trade places.
    pub split_delay: i32,
    pub auto_float_new_windows: bool,
    /// Games and programs that render in 3D start untiled.
    pub float_games: bool,
    pub animate_window_movement: bool,
    pub modifier_move_window: bool,
    pub modifier_move_window_auto_focus: bool,
    pub window_padding: i32,
    pub panel_height: i32,
    pub panel_font_size: i32,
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
    /// A new window joins a tiled window of the same program, in this way.
    pub group_similar_windows: bool,
    pub group_mode: Grouping,
    /// 0xRRGGBB
    pub custom_accent_color: u32,
    pub keybindings: Vec<(Action, Option<Keybinding>)>,
    pub process_ignore_list: Vec<String>,
    pub class_ignore_list: Vec<String>,
    pub show_context_hints: bool,
    pub multi_monitor_support: bool,
    pub sound_on_failure: bool,
    /// The ways there are to split a display up into fixed places, and the one in use: 0 for none
    /// (tiles are made as windows come), else counted from 1.
    pub segmentations: Vec<Segments>,
    pub segmentation: i32,
}

type Flag = fn(&mut Settings) -> &mut bool;
type Number = fn(&mut Settings) -> &mut i32;
type Color = fn(&mut Settings) -> &mut u32;

/// The boolean settings: JSON name, label in the settings window, field.
pub const FLAGS: &[(&str, &str, Flag)] = &[
    ("ActivateOnCapsLock", "Caps Lock works as the hotkey too", |s| &mut s.activate_on_caps_lock),
    ("ShowStartupWindow", "Show the hotkey when tiler starts", |s| &mut s.show_startup_window),
    ("NotifyVirtualDesktopServiceIncompatibility", "Warn if desktop switching won't work", |s| &mut s.notify_virtual_desktop_service_incompatibility),
    ("AllocateNewPanelSpace", "Leave an empty slot in new panels", |s| &mut s.allocate_new_panel_space),
    ("AutoCollapsePanels", "Remove a panel when one window is left", |s| &mut s.auto_collapse_panels),
    ("DelayReposition", "Show a preview while dragging", |s| &mut s.delay_reposition),
    ("AutoFloatNewWindows", "Don't tile new windows", |s| &mut s.auto_float_new_windows),
    ("FloatGames", "Don't tile games and 3D apps", |s| &mut s.float_games),
    ("AnimateWindowMovement", "Animations", |s| &mut s.animate_window_movement),
    ("ModifierMoveWindow", "Move windows with Alt + drag", |s| &mut s.modifier_move_window),
    ("ModifierMoveWindowAutoFocus", "Focus the window you Alt + drag", |s| &mut s.modifier_move_window_auto_focus),
    ("ShowFocus", "Outline the focused window", |s| &mut s.show_focus),
    ("ShowFocusDuringAction", "Outline it while waiting for a command", |s| &mut s.show_focus_during_action),
    ("ShowAffectedWindows", "Show where other windows will move", |s| &mut s.show_affected_windows),
    ("ShowTiles", "Show all tiles while dragging", |s| &mut s.show_tiles),
    ("SystemAccentColor", "Use the system accent color", |s| &mut s.system_accent_color),
    ("OverrideAccentColor", "Use a custom accent color", |s| &mut s.override_accent_color),
    ("OverrideOutlineColor", "Use a custom outline color", |s| &mut s.override_outline_color),
    ("GroupSimilarWindows", "Group windows of the same app", |s| &mut s.group_similar_windows),
    ("ShowContextHints", "Show the command list after the hotkey", |s| &mut s.show_context_hints),
    ("MultiMonitorSupport", "Tile on every display", |s| &mut s.multi_monitor_support),
    ("SoundOnFailure", "Beep when a command fails", |s| &mut s.sound_on_failure),
];

/// The colours (0xRRGGBB, written as "#RRGGBBAA"): JSON name, label, field.
pub const COLORS: &[(&str, &str, Color)] = &[
    ("CustomAccentColor", "Custom accent color", |s| &mut s.custom_accent_color),
    ("OutlineColor", "Custom outline color", |s| &mut s.outline_color),
];

/// The numeric settings: JSON name, label, field, minimum, maximum, and the step the settings window changes them by.
pub const NUMBERS: &[(&str, &str, Number, i32, i32, i32)] = &[
    ("WindowPadding", "Gap between windows (px)", |s| &mut s.window_padding, 0, 200, 1),
    ("PanelHeight", "Tab bar height (px)", |s| &mut s.panel_height, 0, 200, 1),
    ("PanelFontSize", "Tab bar font size", |s| &mut s.panel_font_size, 6, 72, 1),
    ("OutlineWidth", "Outline thickness (px)", |s| &mut s.outline_width, 1, 16, 1),
    ("AutoSplitCount", "Windows per panel (classic layout)", |s| &mut s.auto_split_count, 1, 100, 1),
    ("SplitDelay", "Hold at an edge to go beside (ms)", |s| &mut s.split_delay, 0, 3000, 50),
];

const ACTIVATION_DISABLED: &str = "None_None";
/// More ways to split a display up than anyone goes through with a key.
pub const MOST_SEGMENTATIONS: usize = 12;

impl Default for Settings {
    fn default() -> Self {
        Settings {
            activation_hotkey: Some(BTreeSet::from([LSHIFT, LWIN])),
            activate_on_caps_lock: false,
            show_startup_window: true,
            notify_virtual_desktop_service_incompatibility: true,
            allocate_new_panel_space: true,
            auto_collapse_panels: false,
            auto_split_count: 2,
            layout: LAYOUTS[0].0.to_string(),
            theme: LOOKS[0].1.to_string(),
            delay_reposition: true,
            split_delay: 500,
            auto_float_new_windows: false,
            float_games: true,
            animate_window_movement: true,
            modifier_move_window: false,
            modifier_move_window_auto_focus: false,
            window_padding: 4,
            panel_height: 18,
            panel_font_size: 12,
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
            group_mode: Grouping::Panel,
            custom_accent_color: 0x0064FF,
            keybindings: default_keybindings(),
            process_ignore_list: vec!["Taskmgr".into()],
            class_ignore_list: vec!["OperationStatusWindow".into(), "RAIL_WINDOW".into()],
            show_context_hints: true,
            multi_monitor_support: true,
            sound_on_failure: true,
            segmentations: vec![Segments::grid(3, 1, Wide::None, 50), Segments::grid(3, 1, Wide::Center, 50), Segments::grid(2, 1, Wide::Left, 60), Segments::grid(3, 2, Wide::None, 50)],
            segmentation: 0,
        }
    }
}

pub fn default_keybindings() -> Vec<(Action, Option<Keybinding>)> {
    let default = |a: &keys::ActionInfo| (a.action, Some(Keybinding { keys: a.default_keys.iter().copied().collect(), is_direct_mode: false }));
    Action::all().iter().map(default).collect()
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

/// "LeftCtrl+Space" or, as it used to be written, "Shift_Win". `Some(None)` is a hotkey that is turned off.
fn parse_activation(text: &str) -> Option<Option<BTreeSet<Key>>> {
    if text == ACTIVATION_DISABLED {
        return Some(None);
    }
    let key = |name: &str| match name.trim_start_matches("Left").trim_start_matches('L') {
        "Ctrl" => Some(LCTRL),
        "Alt" => Some(LALT),
        "Shift" => Some(LSHIFT),
        "Win" | "Super" => Some(LWIN),
        _ => keys::parse_key(name).map(keys::normalize),
    };
    let keys: BTreeSet<Key> = text.split(['_', '+']).map(|name| key(name.trim())).collect::<Option<_>>()?;
    is_activation(&keys).then_some(Some(keys))
}

impl Settings {
    /// Parses settings.json; missing or malformed properties keep their defaults.
    pub fn parse(text: &str) -> Result<Settings, serde_json::Error> {
        let root: Map<String, Value> = serde_json::from_str(&strip_comments(text))?;
        // Property names are case-insensitive.
        let root: Map<String, Value> = root.into_iter().map(|(k, v)| (k.to_ascii_lowercase(), v)).collect();
        let get = |name: &str| root.get(&name.to_ascii_lowercase());
        let mut s = Settings::default();
        for (name, _, field) in FLAGS {
            if let Some(v) = get(name).and_then(Value::as_bool) {
                *field(&mut s) = v;
            }
        }
        for &(name, _, field, min, max, _) in NUMBERS {
            if let Some(v) = get(name).and_then(Value::as_i64) {
                *field(&mut s) = v.clamp(min as i64, max as i64) as i32;
            }
        }
        let strings = |name: &str, target: &mut Vec<String>| {
            if let Some(v) = get(name).and_then(Value::as_array) {
                *target = v.iter().filter_map(|x| x.as_str().map(String::from)).collect();
            }
        };
        strings("ProcessIgnoreList", &mut s.process_ignore_list);
        strings("ClassIgnoreList", &mut s.class_ignore_list);
        if let Some(name) = get("LayoutPolicy").and_then(Value::as_str).filter(|name| theme::is_name(name)) {
            s.layout = LAYOUTS.iter().find(|layout| layout.0.eq_ignore_ascii_case(name)).map_or(name, |layout| layout.0).to_string();
        }
        if let Some(name) = get("GroupSimilarMode").and_then(Value::as_str) {
            if let Some(&(mode, ..)) = GROUPINGS.iter().find(|(_, n, _)| n.eq_ignore_ascii_case(name)) {
                s.group_mode = mode;
            }
        }
        if let Some(name) = get("OutlineCorners").and_then(Value::as_str) {
            if let Some(&(corners, ..)) = CORNERS.iter().find(|(_, n, _)| n.eq_ignore_ascii_case(name)) {
                s.outline_corners = corners;
            }
        }
        if let Some(name) = get("PanelTheme").and_then(Value::as_str).filter(|name| theme::is_name(name)) {
            // The themes that are built in go by their names however those are written.
            // (The system look was called after one system once.)
            let name = if name.eq_ignore_ascii_case("Windows") { "System" } else { name };
            s.theme = LOOKS.iter().find(|look| look.1.eq_ignore_ascii_case(name)).map_or(name, |look| look.1).to_string();
        }
        for (name, _, field) in COLORS {
            if let Some(color) = get(name).and_then(Value::as_str).and_then(parse_color) {
                *field(&mut s) = color;
            }
        }
        // Anything that cannot be an activation hotkey leaves the default in place.
        if let Some(hotkey) = get("ActivationHotkey").and_then(Value::as_str).and_then(parse_activation) {
            s.activation_hotkey = hotkey;
        }
        if let Some(list) = get("Segmentations").and_then(Value::as_array) {
            let number = |of: &Value, name: &str, usual: i32| of.get(name).and_then(Value::as_i64).map_or(usual, |n| n.clamp(0, 100) as i32);
            // (However the middle is spelled.)
            let wide = |of: &Value| of.get("Wide").and_then(Value::as_str).and_then(|name| WIDE.iter().find(|wide| wide.1.eq_ignore_ascii_case(if name.eq_ignore_ascii_case("centre") { "center" } else { name }))).map_or(Wide::None, |wide| wide.0);
            let weights = |of: Option<&Value>| of.and_then(Value::as_array).map_or(Vec::new(), |list| list.iter().filter_map(Value::as_i64).collect());
            let segments = |of: &Value| match of.get("Columns") {
                // Each column with its width and the heights of its rows, all of them weights.
                Some(Value::Array(columns)) => Segments::of(&columns.iter().map(|column| (column.get("Width").and_then(Value::as_i64).unwrap_or(1), weights(column.get("Rows")))).collect::<Vec<_>>()),
                // Or, in short, a grid: so many columns and rows, and one column wider if that is wanted.
                _ => Segments::grid(number(of, "Columns", 3), number(of, "Rows", 1), wide(of), number(of, "Share", 50)),
            };
            s.segmentations = list.iter().filter(|of| of.is_object()).take(MOST_SEGMENTATIONS).map(segments).collect();
        }
        let in_use = get("Segmentation").and_then(Value::as_i64).unwrap_or(s.segmentation as i64);
        s.segmentation = in_use.clamp(0, s.segmentations.len() as i64) as i32;
        if let Some(bindings) = get("Keybindings").and_then(Value::as_object) {
            for (name, value) in bindings {
                let Some(action) = Action::parse(name) else { continue }; // probably from a newer version
                let Some(slot) = s.keybindings.iter_mut().find(|(a, _)| *a == action) else { continue };
                if value.is_null() {
                    slot.1 = None;
                } else if let Some(binding) = parse_keybinding(value) {
                    slot.1 = Some(binding);
                }
            }
        }
        Ok(s)
    }

    /// Serialises on top of `base`, so that properties we do not know survive.
    fn to_json(&self, mut base: Map<String, Value>) -> String {
        let mut set = |name: &str, value: Value| {
            base.retain(|k, _| !k.eq_ignore_ascii_case(name));
            base.insert(name.to_string(), value);
        };
        let mut copy = self.clone();
        for (name, _, field) in FLAGS {
            set(name, Value::from(*field(&mut copy)));
        }
        for (name, _, field, ..) in NUMBERS {
            set(name, Value::from(*field(&mut copy)));
        }
        set("ActivationHotkey", Value::from(self.activation_hotkey.as_ref().map_or(ACTIVATION_DISABLED.to_string(), keys_text)));
        set("LayoutPolicy", Value::from(self.layout.clone()));
        set("GroupSimilarMode", Value::from(GROUPINGS.iter().find(|g| g.0 == self.group_mode).map_or("Panel", |g| g.1)));
        set("PanelTheme", Value::from(self.theme.clone()));
        set("OutlineCorners", Value::from(CORNERS.iter().find(|c| c.0 == self.outline_corners).map_or("Window", |c| c.1)));
        for (name, _, field) in COLORS {
            set(name, Value::from(format!("#{:06X}FF", *field(&mut copy))));
        }
        set("Segmentation", Value::from(self.segmentation));
        let segments = |s: &Segments| serde_json::json!({ "Columns": s.columns().iter().map(|column| serde_json::json!({ "Width": column.width, "Rows": column.rows() })).collect::<Vec<Value>>() });
        set("Segmentations", Value::from(self.segmentations.iter().map(segments).collect::<Vec<Value>>()));
        set("ProcessIgnoreList", Value::from(self.process_ignore_list.clone()));
        set("ClassIgnoreList", Value::from(self.class_ignore_list.clone()));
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
    /// and, where they are the user's own, the style sheet of the theme and the rules of the layout.
    pub fn export(&self, theme: Option<&str>, layout: Option<&str>) -> String {
        let read = |settings: &Settings| serde_json::from_str::<Map<String, Value>>(&settings.to_json(Map::new())).unwrap_or_default();
        let (mut mine, usual) = (read(self), read(&Settings::default()));
        // The keybindings one by one, everything else whole.
        if let (Some(Value::Object(keys)), Some(Value::Object(usual))) = (mine.get_mut("Keybindings"), usual.get("Keybindings")) {
            keys.retain(|action, keys| usual.get(action) != Some(keys));
        }
        mine.retain(|name, value| usual.get(name) != Some(value) && value.as_object().is_none_or(|object| !object.is_empty()));
        for (name, text) in [("ThemeSheet", theme), ("LayoutRules", layout)] {
            mine.extend(text.map(|text| (name.to_string(), Value::from(text))));
        }
        format!("{CODE}{}", base64(serde_json::to_string(&mine).unwrap_or_default().as_bytes()))
    }

    /// The settings a code holds, with the style sheet and the rules that came with them. None for
    /// what is not such a code: it comes from somewhere else, and is read as carefully as a file.
    pub fn import(code: &str) -> Option<(Settings, Option<String>, Option<String>)> {
        let json = String::from_utf8(unbase64(code.trim().strip_prefix(CODE).filter(|code| code.len() < 200_000)?)?).ok()?;
        let all: Map<String, Value> = serde_json::from_str(&json).ok()?;
        let text = |name: &str| all.get(name).and_then(Value::as_str).map(String::from);
        Some((Settings::parse(&json).ok()?, text("ThemeSheet"), text("LayoutRules")))
    }

    /// How displays are split up into fixed places, if they are.
    pub fn segments(&self) -> Option<Segments> {
        self.segmentations.get((self.segmentation as usize).wrapping_sub(1)).copied()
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
            let Some(binding) = binding.as_ref().filter(|b| b.is_direct_mode) else { continue };
            let (modifiers, others): (Vec<Key>, Vec<Key>) = binding.keys.iter().partition(|&&k| keys::is_modifier(k));
            // Direct hotkeys need at least one modifier and exactly one other key.
            if let (false, &[key]) = (modifiers.is_empty(), others.as_slice()) {
                out.push(Hotkey::direct(modifiers, key, *action));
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

/// What a fresh install writes: the defaults, with panels collapsing automatically.
pub fn default_json() -> String {
    Settings { auto_collapse_panels: true, ..Settings::default() }.to_json(Map::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::Direction;

    #[test]
    fn default_file_round_trips() {
        let parsed = Settings::parse(&default_json()).unwrap();
        assert_eq!(Settings { auto_collapse_panels: true, ..Settings::default() }, parsed);
        // Shift+Win in either order
        assert_eq!(2, parsed.hotkeys().len());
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
            FLAGS.iter().for_each(|(_, _, field)| *field(&mut s) = rng.flip());
            NUMBERS.iter().for_each(|&(_, _, field, min, max, _)| *field(&mut s) = rng.range(min, max));
            COLORS.iter().for_each(|(_, _, field)| *field(&mut s) = rng.below(0x100_0000) as u32);
            s.layout = ["Auto", "Spiral", "MasterStack", "my layout"][rng.below(4)].to_string();
            s.group_mode = GROUPINGS[rng.below(GROUPINGS.len())].0;
            s.theme = ["Terminal", "System", "my theme", "night-2"][rng.below(4)].to_string();
            s.outline_corners = CORNERS[rng.below(CORNERS.len())].0;
            s.process_ignore_list = (0..rng.below(4)).map(|_| text(rng)).collect();
            s.class_ignore_list = (0..rng.below(4)).map(|_| text(rng)).collect();
            s.activation_hotkey = [None, Some(BTreeSet::from([LCTRL, 0x20])), Some(BTreeSet::from([LALT, LSHIFT, LWIN]))][rng.below(3)].clone();
            s.segmentations = (0..rng.below(5)).map(|_| Segments::of(&(0..rng.range(1, 6)).map(|_| (rng.range(1, 2000) as i64, (0..rng.range(1, 4)).map(|_| rng.range(1, 2000) as i64).collect())).collect::<Vec<_>>())).collect();
            s.segmentation = rng.range(0, s.segmentations.len() as i32);
            for (_, binding) in &mut s.keybindings {
                *binding = (rng.below(4) > 0).then(|| Keybinding { keys: (0..rng.range(1, 3)).map(|_| rng.range(1, 254) as Key).collect(), is_direct_mode: rng.flip() });
            }
            let json = s.to_json(Map::new());
            assert_eq!(json, strip_comments(&json));
            assert_eq!(s, Settings::parse(&json).unwrap());
            // And they come out of a code as they went in, with what was sent along.
            let (sheet, rules) = (rng.flip().then(|| text(rng)), rng.flip().then(|| text(rng)));
            assert_eq!(Some((s.clone(), sheet.clone(), rules.clone())), Settings::import(&s.export(sheet.as_deref(), rules.as_deref())));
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
        assert_eq!("MasterStack", Settings::parse(r#"{"layoutPolicy": "masterstack"}"#).unwrap().layout);
        assert_eq!((Look::Terminal, Look::System), (s.look(), Settings::parse(r#"{"PanelTheme": "system"}"#).unwrap().look()));
        // The name the system look had at first is still read.
        assert_eq!("System", Settings::parse(r#"{"PanelTheme": "windows"}"#).unwrap().theme);
        // A theme of the user's is kept by name; what could not be a file name is not taken for one.
        let named = |name: &str| Settings::parse(&format!(r#"{{"PanelTheme": "{name}"}}"#)).unwrap().theme;
        assert_eq!(("my theme".to_string(), "Terminal".to_string()), (named("my theme"), named("../../secrets")));
        assert_eq!((Corners::Window, Corners::Square), (s.outline_corners, Settings::parse(r#"{"OutlineCorners": "square"}"#).unwrap().outline_corners));
        assert_eq!(vec!["a//b", "c\"/*d"], s.process_ignore_list);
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

    #[test]
    fn segmentations_are_read_whatever_they_hold() {
        // A grid in short, as the first files had it, and columns one by one.
        let s = Settings::parse(r#"{ "Segmentation": 9, "Segmentations": [{ "Columns": 99, "Wide": "centre" }, 7, { "Rows": 3, "Wide": "Right", "Share": 5 },
            { "Columns": [{ "Width": 3, "Rows": [1, "x", 2] }, {}, { "Width": -4, "Rows": [5, 5, 5, 5, 5, 5] }] }] }"#).unwrap();
        assert_eq!(vec![Segments::grid(6, 1, Wide::Center, 50), Segments::grid(3, 3, Wide::Right, 20), Segments::of(&[(3, vec![1, 2]), (1, vec![1]), (1, vec![5, 5, 5, 5])])], s.segmentations);
        assert_eq!((3, Some(s.segmentations[2])), (s.segmentation, s.segments()));
        assert_eq!(None, Settings::default().segments());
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
