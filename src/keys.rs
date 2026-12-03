//! Key names, bindable actions and the state machine that turns raw key presses into actions.
//! The platform installs the actual hooks and feeds `key_event` / `left_button_event`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use crate::tree::Direction;

/// A virtual-key code.
pub type Key = u32;

const ESCAPE: Key = 0x1B;
pub const LSHIFT: Key = 0xA0;
pub const RSHIFT: Key = 0xA1;
pub const LCTRL: Key = 0xA2;
pub const RCTRL: Key = 0xA3;
pub const LALT: Key = 0xA4;
pub const RALT: Key = 0xA5;
pub const LWIN: Key = 0x5B;
pub const RWIN: Key = 0x5C;
const CAPS_LOCK: Key = 0x14;

/// The names settings.json uses. The first name of a code is the one written back.
#[rustfmt::skip]
const NAMES: &[(&str, Key)] = &[
    ("None", 0x00), ("LButton", 0x01), ("RButton", 0x02), ("Cancel", 0x03), ("MButton", 0x04), ("XButton1", 0x05), ("XButton2", 0x06),
    ("Back", 0x08), ("Tab", 0x09), ("LineFeed", 0x0A), ("Clear", 0x0C), ("Enter", 0x0D), ("Return", 0x0D), ("ShiftKey", 0x10),
    ("ControlKey", 0x11), ("Menu", 0x12), ("Pause", 0x13), ("CapsLock", 0x14), ("Capital", 0x14), ("KanaMode", 0x15),
    ("HanguelMode", 0x15), ("HangulMode", 0x15), ("JunjaMode", 0x17), ("FinalMode", 0x18), ("HanjaMode", 0x19), ("KanjiMode", 0x19),
    ("Escape", 0x1B), ("ImeConvert", 0x1C), ("ImeNonConvert", 0x1D), ("ImeAccept", 0x1E), ("IMEAceept", 0x1E), ("ImeModeChange", 0x1F),
    ("Space", 0x20), ("PageUp", 0x21), ("Prior", 0x21), ("PageDown", 0x22), ("Next", 0x22), ("End", 0x23), ("Home", 0x24),
    ("Left", 0x25), ("Up", 0x26), ("Right", 0x27), ("Down", 0x28), ("Select", 0x29), ("Print", 0x2A), ("Execute", 0x2B),
    ("PrintScreen", 0x2C), ("Snapshot", 0x2C), ("Insert", 0x2D), ("Delete", 0x2E), ("Help", 0x2F),
    ("D0", 0x30), ("D1", 0x31), ("D2", 0x32), ("D3", 0x33), ("D4", 0x34), ("D5", 0x35), ("D6", 0x36), ("D7", 0x37), ("D8", 0x38), ("D9", 0x39),
    ("A", 0x41), ("B", 0x42), ("C", 0x43), ("D", 0x44), ("E", 0x45), ("F", 0x46), ("G", 0x47), ("H", 0x48), ("I", 0x49), ("J", 0x4A),
    ("K", 0x4B), ("L", 0x4C), ("M", 0x4D), ("N", 0x4E), ("O", 0x4F), ("P", 0x50), ("Q", 0x51), ("R", 0x52), ("S", 0x53), ("T", 0x54),
    ("U", 0x55), ("V", 0x56), ("W", 0x57), ("X", 0x58), ("Y", 0x59), ("Z", 0x5A),
    ("LWin", 0x5B), ("RWin", 0x5C), ("Apps", 0x5D), ("Sleep", 0x5F),
    ("NumPad0", 0x60), ("NumPad1", 0x61), ("NumPad2", 0x62), ("NumPad3", 0x63), ("NumPad4", 0x64), ("NumPad5", 0x65), ("NumPad6", 0x66),
    ("NumPad7", 0x67), ("NumPad8", 0x68), ("NumPad9", 0x69), ("Multiply", 0x6A), ("Add", 0x6B), ("Separator", 0x6C), ("Subtract", 0x6D),
    ("Decimal", 0x6E), ("Divide", 0x6F),
    ("F1", 0x70), ("F2", 0x71), ("F3", 0x72), ("F4", 0x73), ("F5", 0x74), ("F6", 0x75), ("F7", 0x76), ("F8", 0x77), ("F9", 0x78),
    ("F10", 0x79), ("F11", 0x7A), ("F12", 0x7B), ("F13", 0x7C), ("F14", 0x7D), ("F15", 0x7E), ("F16", 0x7F), ("F17", 0x80), ("F18", 0x81),
    ("F19", 0x82), ("F20", 0x83), ("F21", 0x84), ("F22", 0x85), ("F23", 0x86), ("F24", 0x87),
    ("NumLock", 0x90), ("Scroll", 0x91),
    ("LeftShift", 0xA0), ("RightShift", 0xA1), ("LeftCtrl", 0xA2), ("RightCtrl", 0xA3), ("LeftAlt", 0xA4), ("RightAlt", 0xA5),
    ("BrowserBack", 0xA6), ("BrowserForward", 0xA7), ("BrowserRefresh", 0xA8), ("BrowserStop", 0xA9), ("BrowserSearch", 0xAA),
    ("BrowserFavorites", 0xAB), ("BrowserHome", 0xAC), ("VolumeMute", 0xAD), ("VolumeDown", 0xAE), ("VolumeUp", 0xAF),
    ("MediaNextTrack", 0xB0), ("MediaPreviousTrack", 0xB1), ("MediaStop", 0xB2), ("MediaPlayPause", 0xB3), ("LaunchMail", 0xB4),
    ("SelectMedia", 0xB5), ("LaunchApplication1", 0xB6), ("LaunchApplication2", 0xB7),
    ("OemSemicolon", 0xBA), ("Oem1", 0xBA), ("OemPlus", 0xBB), ("OemComma", 0xBC), ("OemMinus", 0xBD), ("OemPeriod", 0xBE),
    ("OemQuestion", 0xBF), ("Oem2", 0xBF), ("Oemtilde", 0xC0), ("Oem3", 0xC0), ("OemOpenBrackets", 0xDB), ("Oem4", 0xDB),
    ("OemPipe", 0xDC), ("Oem5", 0xDC), ("OemCloseBrackets", 0xDD), ("Oem6", 0xDD), ("OemQuotes", 0xDE), ("Oem7", 0xDE), ("Oem8", 0xDF),
    ("OemBackslash", 0xE2), ("Oem102", 0xE2), ("ProcessKey", 0xE5), ("Packet", 0xE7), ("Attn", 0xF6), ("CrSel", 0xF7), ("Exsel", 0xF8),
    ("EraseEof", 0xF9), ("Play", 0xFA), ("Zoom", 0xFB), ("NoName", 0xFC), ("Pa1", 0xFD), ("OemClear", 0xFE),
];

pub fn parse_key(name: &str) -> Option<Key> {
    // Keys without a name are written as their code (see `key_name`).
    NAMES.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|&(_, k)| k).or_else(|| name.parse().ok())
}

pub fn key_name(key: Key) -> String {
    NAMES.iter().find(|&&(_, k)| k == key).map_or_else(|| key.to_string(), |&(n, _)| n.to_string())
}

/// Folds right-hand modifiers onto the left-hand ones.
pub fn normalize(key: Key) -> Key {
    match key {
        RSHIFT => LSHIFT,
        RCTRL => LCTRL,
        RALT => LALT,
        RWIN => LWIN,
        k => k,
    }
}

/// What a key can be bound to; the numbered variants are zero-based.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    ToggleManager,
    RefreshWorkspace,
    Cancel,
    MoveFocus(Direction),
    ShowDesktop,
    CreateHorizontalPanel,
    CreateVerticalPanel,
    CreateStackPanel,
    PullWindowUp,
    ToggleFloatingMode,
    Move(Direction),
    Swap(Direction),
    IncreaseWidth,
    IncreaseHeight,
    DecreaseWidth,
    DecreaseHeight,
    SwitchToPreviousDesktop,
    SwitchToLeftDesktop,
    SwitchToRightDesktop,
    SwitchToDesktop(usize),
    MoveToPreviousDesktop,
    MoveToLeftDesktop,
    MoveToRightDesktop,
    MoveToDesktop(usize),
    SwitchToPreviousDisplay,
    SwitchToDisplay(usize),
    MoveToPreviousDisplay,
    MoveToDisplay(usize),
    /// The next way to split the display up into fixed places (see `segments`).
    NextSegmentation,
}

/// An action with its settings.json name, a readable label and its default (activation-mode) keys.
pub struct ActionInfo {
    pub action: Action,
    pub name: String,
    pub label: String,
    pub default_keys: Vec<Key>,
}

/// "MoveFocusLeft" to "Move focus left".
fn label(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if i > 0 && (c.is_ascii_uppercase() || c.is_ascii_digit()) {
            out.push(' ');
        }
        out.push(if i > 0 { c.to_ascii_lowercase() } else { c });
    }
    out
}

impl Action {
    /// Every action.
    pub fn all() -> &'static [ActionInfo] {
        static ALL: LazyLock<Vec<ActionInfo>> = LazyLock::new(|| {
            use Action::*;
            use Direction::*;
            let mut out: Vec<ActionInfo> = Vec::new();
            let mut add = |action: Action, name: &str, keys: &[&str]| {
                let default_keys = keys.iter().map(|k| parse_key(k).expect("key name")).collect();
                out.push(ActionInfo { action, name: name.to_string(), label: label(name), default_keys })
            };
            add(ToggleManager, "ToggleManager", &["F11"]);
            add(RefreshWorkspace, "RefreshWorkspace", &["R"]);
            add(Cancel, "Cancel", &["Escape"]);
            let directions = [(Left, "Left"), (Up, "Up"), (Right, "Right"), (Down, "Down")];
            for (d, n) in directions {
                add(MoveFocus(d), &format!("MoveFocus{n}"), &[n]);
            }
            add(ShowDesktop, "ShowDesktop", &["D"]);
            add(CreateHorizontalPanel, "CreateHorizontalPanel", &["H"]);
            add(CreateVerticalPanel, "CreateVerticalPanel", &["V"]);
            add(CreateStackPanel, "CreateStackPanel", &["S"]);
            add(PullWindowUp, "PullWindowUp", &["Enter"]);
            add(ToggleFloatingMode, "ToggleFloatingMode", &["F"]);
            for (d, n) in directions {
                add(Move(d), &format!("Move{n}"), &["LeftCtrl", n]);
            }
            for (d, n) in directions {
                add(Swap(d), &format!("Swap{n}"), &["LeftShift", n]);
            }
            add(IncreaseWidth, "IncreaseWidth", &["OemCloseBrackets"]);
            add(IncreaseHeight, "IncreaseHeight", &["OemQuotes"]);
            add(DecreaseWidth, "DecreaseWidth", &["OemOpenBrackets"]);
            add(DecreaseHeight, "DecreaseHeight", &["OemSemicolon"]);
            add(SwitchToPreviousDesktop, "SwitchToPreviousDesktop", &["Q"]);
            add(SwitchToLeftDesktop, "SwitchToLeftDesktop", &["Z"]);
            add(SwitchToRightDesktop, "SwitchToRightDesktop", &["X"]);
            for i in 0..9 {
                add(SwitchToDesktop(i), &format!("SwitchToDesktop{}", i + 1), &[&format!("D{}", i + 1)]);
            }
            add(MoveToPreviousDesktop, "MoveToPreviousDesktop", &["LeftShift", "Q"]);
            add(MoveToLeftDesktop, "MoveToLeftDesktop", &["LeftShift", "Z"]);
            add(MoveToRightDesktop, "MoveToRightDesktop", &["LeftShift", "X"]);
            for i in 0..9 {
                add(MoveToDesktop(i), &format!("MoveToDesktop{}", i + 1), &["LeftShift", &format!("D{}", i + 1)]);
            }
            add(SwitchToPreviousDisplay, "SwitchToPreviousDisplay", &["E"]);
            for i in 0..9 {
                add(SwitchToDisplay(i), &format!("SwitchToDisplay{}", i + 1), &[&format!("F{}", i + 1)]);
            }
            add(MoveToPreviousDisplay, "MoveToPreviousDisplay", &["LeftShift", "E"]);
            for i in 0..9 {
                add(MoveToDisplay(i), &format!("MoveToDisplay{}", i + 1), &["LeftShift", &format!("F{}", i + 1)]);
            }
            add(NextSegmentation, "NextSegmentation", &["G"]);
            out
        });
        &ALL
    }

    pub fn parse(name: &str) -> Option<Action> {
        Action::all().iter().find(|a| a.name.eq_ignore_ascii_case(name)).map(|a| a.action)
    }

    pub fn label(self) -> &'static str {
        Action::all().iter().find(|a| a.action == self).map_or("", |a| a.label.as_str())
    }
}

/// How a key is shown to the user: "Ctrl", "Left", "]".
pub fn key_label(key: Key) -> String {
    let symbol = match key {
        LSHIFT => "Shift",
        RSHIFT => "Right Shift",
        LCTRL => "Ctrl",
        RCTRL => "Right Ctrl",
        LALT => "Alt",
        RALT => "Right Alt",
        // Every system has its own name for this one.
        LWIN => crate::platform::SUPER_KEY,
        RWIN => return format!("Right {}", crate::platform::SUPER_KEY),
        0x1B => "Esc",
        0xBA => ";",
        0xBB => "=",
        0xBC => ",",
        0xBD => "-",
        0xBE => ".",
        0xBF => "/",
        0xC0 => "`",
        0xDB => "[",
        0xDC => "\\",
        0xDD => "]",
        0xDE => "'",
        0x30..=0x39 => return char::from(key as u8).to_string(),
        _ => return key_name(key),
    };
    symbol.to_string()
}

pub fn is_modifier(key: Key) -> bool {
    matches!(normalize(key), LSHIFT | LCTRL | LALT | LWIN)
}

/// "Ctrl + Left": modifiers first, in the order they are usually written.
pub fn keys_label(keys: &BTreeSet<Key>) -> String {
    let mut ordered: Vec<Key> = keys.iter().copied().collect();
    ordered.sort_by_key(|&k| [LCTRL, LALT, LSHIFT, LWIN].iter().position(|&m| m == normalize(k)).unwrap_or(4));
    ordered.iter().map(|&k| key_label(k)).collect::<Vec<_>>().join(" + ")
}

// ---- keyboard hook ----

/// How long the hook waits for a command after the activation hotkey, by default.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(3);
const REHOOK_IDLE_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq)]
pub enum HookEvent {
    /// A direct-mode keybinding was pressed.
    Direct(Action),
    /// The activation hotkey was pressed; a command is expected.
    Activated,
    /// The keys pressed after the activation hotkey.
    Command(BTreeSet<Key>),
    /// The keys pressed after `capture_keys`.
    Captured(BTreeSet<Key>),
    /// Shift went down or up while `watch_shift` asked to hear of it.
    Shift(bool),
    /// Alt + left button went down at this screen position / the button changed state again.
    DragStart(i32, i32),
    DragEnd,
    /// Esc was pressed while that button was down: the drag is called off.
    DragCancel,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Trigger {
    /// Start listening for a command.
    Activation,
    Direct(Action),
}

/// A hotkey: modifiers held, then the main key.
#[derive(Debug)]
pub struct Hotkey {
    modifiers: Vec<Key>,
    key: Key,
    scan_on_release: bool,
    hide_key_press: bool,
    clear_modifiers_on_miss: bool,
    side_agnostic: bool,
    trigger: Trigger,
    pressed: Vec<bool>,
    key_dirty: bool,
}

impl Hotkey {
    /// Fires when the main key is released; the keys themselves still reach applications.
    pub fn activation(modifiers: Vec<Key>, key: Key) -> Self {
        Self::new(modifiers, key, Trigger::Activation, true, false, true, true)
    }

    /// Fires on Caps Lock alone and swallows it.
    pub fn caps_lock() -> Self {
        Self::new(Vec::new(), CAPS_LOCK, Trigger::Activation, false, true, true, false)
    }

    /// Fires when the main key is pressed and swallows it.
    pub fn direct(modifiers: Vec<Key>, key: Key, action: Action) -> Self {
        Self::new(modifiers, key, Trigger::Direct(action), false, true, false, false)
    }

    /// An activation hotkey with a key that is not a modifier: fires when that key is pressed while
    /// the modifiers are held, and swallows it.
    pub fn chord(modifiers: Vec<Key>, key: Key) -> Self {
        Self::new(modifiers, key, Trigger::Activation, false, true, false, true)
    }

    fn new(modifiers: Vec<Key>, key: Key, trigger: Trigger, scan_on_release: bool, hide_key_press: bool, clear_modifiers_on_miss: bool, side_agnostic: bool) -> Self {
        let pressed = vec![false; modifiers.len()];
        Self { modifiers, key, scan_on_release, hide_key_press, clear_modifiers_on_miss, side_agnostic, trigger, pressed, key_dirty: false }
    }

    /// Returns (swallow the event, hotkey fired).
    fn on_key(&mut self, key: Key, is_pressed: bool) -> (bool, bool) {
        let remap = |k| if self.side_agnostic { normalize(k) } else { k };
        let is_main = remap(key) == remap(self.key);
        let triggered = |s: &Self| is_main && s.pressed.iter().all(|&p| p);
        let modifier = self.modifiers.iter().position(|&m| remap(m) == remap(key));
        let (mut handled, mut fired) = (false, false);
        if is_pressed {
            if !self.scan_on_release && triggered(self) {
                fired = true;
                if self.hide_key_press {
                    self.key_dirty = true;
                    handled = true;
                }
            }
            if let Some(i) = modifier {
                self.pressed[i] = true;
            } else if !is_main && self.clear_modifiers_on_miss {
                // Some other key: this is a different shortcut.
                self.pressed.fill(false);
            }
        } else {
            if let Some(i) = modifier {
                self.pressed[i] = false;
            }
            if is_main && self.key_dirty {
                self.key_dirty = false;
                handled = true;
            }
            if self.scan_on_release && triggered(self) {
                fired = true;
            }
        }
        (handled, fired)
    }
}

/// Everything the hook thread knows; shared with the main thread.
struct HookState {
    hotkeys: Vec<Hotkey>,
    /// Set while waiting for a command.
    listening_until: Option<Instant>,
    /// Keys pressed since listening started.
    pattern: BTreeSet<Key>,
    /// The keys that are down, and whether their press was swallowed. Its repeats and its release go
    /// the way the press went: applications see a key come up exactly if they saw it go down.
    down: BTreeMap<Key, bool>,
    events: Vec<HookEvent>,
    last_active: Option<Instant>,
    command_timeout: Duration,
    /// The settings window wants the next key combination.
    capturing: bool,
    /// Alt + drag moves windows.
    drag_enabled: bool,
    dragging: bool,
    /// A window is being dragged, and Shift decides what a drop does: report it as it changes.
    watch_shift: bool,
    shift_down: bool,
}

impl HookState {
    /// Returns whether to swallow the left button event.
    fn on_left_button(&mut self, is_pressed: bool, alt_down: bool, x: i32, y: i32) -> bool {
        if self.dragging {
            self.dragging = false;
            self.events.push(HookEvent::DragEnd);
        } else if self.drag_enabled && is_pressed && alt_down {
            self.dragging = true;
            self.events.push(HookEvent::DragStart(x, y));
        } else {
            return false;
        }
        true
    }

    /// Returns whether to swallow the event.
    fn on_key(&mut self, key: Key, is_pressed: bool, now: Instant) -> bool {
        self.last_active = Some(now);
        if normalize(key) == LSHIFT && std::mem::replace(&mut self.shift_down, is_pressed) != is_pressed && self.watch_shift {
            self.events.push(HookEvent::Shift(is_pressed));
        }
        if self.listening_until.is_some_and(|deadline| now > deadline) {
            (self.listening_until, self.capturing) = (None, false);
        }
        // Esc calls an Alt-drag off, and is the tiler's own while one lasts.
        let (mut handled, mut activated) = (self.dragging && key == ESCAPE && is_pressed, false);
        if handled {
            self.events.push(HookEvent::DragCancel);
        }
        for hotkey in &mut self.hotkeys {
            let (h, fired) = hotkey.on_key(key, is_pressed);
            handled |= h;
            match hotkey.trigger {
                Trigger::Activation => activated |= fired,
                Trigger::Direct(action) if fired => self.events.push(HookEvent::Direct(action)),
                _ => {}
            }
        }
        if activated && !self.capturing {
            self.listening_until = Some(now + self.command_timeout);
            self.pattern.clear();
            self.events.push(HookEvent::Activated);
        } else if self.listening_until.is_some() {
            if is_pressed {
                // A key going down, that is: one held since before the hotkey only repeats.
                if !self.down.contains_key(&key) {
                    self.pattern.insert(key);
                    handled = true;
                }
            } else if !self.pattern.is_empty() {
                // The first release completes the command.
                let keys = std::mem::take(&mut self.pattern);
                self.events.push(if self.capturing { HookEvent::Captured(keys) } else { HookEvent::Command(keys) });
                self.listening_until = None;
                self.capturing = false;
            }
        }
        // Whatever was decided above, repeats and the release go the way the press went. Swallowing the
        // release of a key that applications saw go down leaves it stuck down for them (Win, held a
        // moment too long after Shift + Win, used to end up like that).
        if is_pressed {
            *self.down.entry(key).or_insert(handled)
        } else {
            self.down.remove(&key).unwrap_or(handled)
        }
    }
}

impl HookState {
    const fn new() -> Self {
        HookState {
            hotkeys: Vec::new(),
            listening_until: None,
            pattern: BTreeSet::new(),
            down: BTreeMap::new(),
            events: Vec::new(),
            last_active: None,
            command_timeout: COMMAND_TIMEOUT,
            capturing: false,
            drag_enabled: false,
            dragging: false,
            watch_shift: false,
            shift_down: false,
        }
    }
}

static STATE: Mutex<HookState> = Mutex::new(HookState::new());

fn state() -> std::sync::MutexGuard<'static, HookState> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Replaces the registered hotkeys and options.
pub fn configure(hotkeys: Vec<Hotkey>, command_timeout: Duration, drag_enabled: bool) {
    let mut state = state();
    (state.hotkeys, state.command_timeout, state.drag_enabled) = (hotkeys, command_timeout, drag_enabled);
}

/// Swallows the next key combination and reports it as `HookEvent::Captured` (or stops waiting for it).
pub fn capture_keys(enable: bool) {
    let mut state = state();
    state.capturing = enable;
    state.listening_until = enable.then(|| Instant::now() + Duration::from_secs(3600));
    state.pattern.clear();
}

/// Whether Shift going down or up is to be reported (`HookEvent::Shift`): while a window is dragged.
pub fn watch_shift(on: bool) {
    state().watch_shift = on;
}

pub fn take_events() -> Vec<HookEvent> {
    std::mem::take(&mut state().events)
}

/// The platform's keyboard hook reports a key going down or up.
/// Returns (swallow the event, `take_events` has something new).
pub fn key_event(key: Key, is_pressed: bool) -> (bool, bool) {
    let mut state = state();
    let before = state.events.len();
    (state.on_key(key, is_pressed, Instant::now()), state.events.len() > before)
}

/// The platform's mouse hook reports the left button; `alt_down` is the drag modifier.
/// Returns whether to swallow the event (`take_events` then has something new).
pub fn left_button_event(is_pressed: bool, alt_down: bool, x: i32, y: i32) -> bool {
    state().on_left_button(is_pressed, alt_down, x, y)
}

/// Whether the mouse has to be watched at all: only for Alt-drag, and until one that is under way ends.
pub fn wants_mouse() -> bool {
    let state = state();
    state.drag_enabled || state.dragging
}

/// Forgets keys that are no longer down. Their releases can go missing (lock screen, elevated windows),
/// which would otherwise leave a modifier "held" and turn plain keys into hotkeys.
pub fn resync(is_down: impl Fn(Key) -> bool) {
    resync_state(&mut state(), is_down);
}

fn resync_state(state: &mut HookState, is_down: impl Fn(Key) -> bool) {
    for Hotkey { modifiers, pressed, .. } in &mut state.hotkeys {
        pressed.iter_mut().zip(modifiers.iter()).for_each(|(pressed, &modifier)| *pressed &= is_down(modifier));
    }
    state.down.retain(|&key, _| is_down(key));
}

/// True once per idle period: the moment to re-install hooks the OS may have dropped silently.
pub fn should_rehook() -> bool {
    let mut state = state();
    let idle = state.last_active.is_none_or(|t| t.elapsed() > REHOOK_IDLE_INTERVAL);
    if idle {
        state.last_active = Some(Instant::now());
    }
    idle
}

#[cfg(test)]
mod tests {
    use super::*;

    const V: Key = 0x56;
    const LEFT: Key = 0x25;

    fn hook(hotkeys: Vec<Hotkey>) -> HookState {
        HookState { hotkeys, drag_enabled: true, ..HookState::new() }
    }

    /// Whatever is typed, with whatever hotkeys: a key that applications saw go down is one that is
    /// still held. Were its release swallowed, it would stay down for them: a stuck Win key turns
    /// every letter typed afterwards into a system shortcut.
    #[test]
    fn no_sequence_of_keys_leaves_one_stuck() {
        const SPACE: Key = 0x20;
        crate::prop::check(5000, |rng| {
            let mut hotkeys = match rng.below(3) {
                0 => shift_win(),
                1 => vec![Hotkey::chord(vec![LCTRL], SPACE)],
                _ => Vec::new(),
            };
            if rng.flip() {
                hotkeys.extend([Hotkey::direct(vec![LALT], LEFT, Action::MoveFocus(Direction::Left)), Hotkey::caps_lock()]);
            }
            let mut state = hook(hotkeys);
            let (mut held, mut seen_down, mut now) = (BTreeSet::new(), BTreeSet::new(), Instant::now());
            for step in 0..60 {
                match rng.below(30) {
                    0 => now += COMMAND_TIMEOUT + Duration::from_millis(1),
                    // The settings window asks for the next combination, as `capture_keys` does.
                    1 => (state.capturing, state.listening_until) = (true, Some(now + Duration::from_secs(3600))),
                    _ => {}
                }
                let key = [LSHIFT, RSHIFT, LWIN, LCTRL, LALT, V, LEFT, SPACE, CAPS_LOCK][rng.below(9)];
                // A key that is down repeats or comes up; one that is up goes down.
                let pressed = !held.contains(&key) || rng.below(3) == 0;
                if pressed { held.insert(key) } else { held.remove(&key) };
                if !state.on_key(key, pressed, now) {
                    if pressed { seen_down.insert(key) } else { seen_down.remove(&key) };
                }
                assert!(seen_down.is_subset(&held), "step {step}: {} is stuck down", keys_label(&seen_down.difference(&held).copied().collect()));
            }
        });
    }

    /// Checked for every key code and every action, which is all there are: a key's name is read
    /// back as that key, folding the sides of a modifier twice changes nothing more, and no two
    /// actions share a name or the keys they are bound to out of the box.
    #[test]
    fn every_key_and_action_is_told_apart() {
        for key in 0..=255 {
            assert_eq!(Some(key), parse_key(&key_name(key)), "{}", key_name(key));
            assert_eq!(normalize(key), normalize(normalize(key)));
        }
        let all = Action::all();
        for (i, a) in all.iter().enumerate() {
            assert_eq!(Some(a.action), Action::parse(&a.name));
            for b in &all[i + 1..] {
                assert!(a.action != b.action && !a.name.eq_ignore_ascii_case(&b.name), "{} and {}", a.name, b.name);
                let keys = |info: &ActionInfo| info.default_keys.iter().map(|&key| normalize(key)).collect::<BTreeSet<Key>>();
                assert_ne!(keys(a), keys(b), "{} and {} are bound to the same keys", a.name, b.name);
            }
        }
    }

    #[test]
    fn alt_drag_swallows_press_and_release() {
        let mut state = hook(Vec::new());
        assert!(!state.on_left_button(true, false, 1, 2), "plain clicks pass through");
        assert!(state.on_left_button(true, true, 1, 2));
        assert!(state.on_left_button(false, false, 5, 6));
        assert!(!state.on_left_button(false, false, 5, 6));
        assert_eq!(vec![HookEvent::DragStart(1, 2), HookEvent::DragEnd], state.events);
        // Esc calls a drag off and reaches nobody else; with nothing dragged it is any key.
        assert_eq!(vec![false, false], feed(&mut state, &[(ESCAPE, true), (ESCAPE, false)]));
        state.on_left_button(true, true, 1, 2);
        assert_eq!(vec![true, true], feed(&mut state, &[(ESCAPE, true), (ESCAPE, false)]));
        assert_eq!(Some(&HookEvent::DragCancel), state.events.last());
    }

    #[test]
    fn activating_twice_leaves_no_key_stuck() {
        let mut state = hook(shift_win());
        let activate = [(LSHIFT, true), (LWIN, true), (LWIN, false), (LSHIFT, false)];
        feed(&mut state, &activate);
        feed(&mut state, &activate); // again while the first command is still pending
        assert!(state.down.is_empty(), "{:?}", state.down);
        // Lost releases (lock screen) are forgotten once the keys are seen to be up.
        feed(&mut state, &[(LSHIFT, true)]);
        state.down.insert(LWIN, true);
        resync_state(&mut state, |_| false);
        assert!(state.down.is_empty() && state.hotkeys.iter().all(|h| h.pressed.iter().all(|&p| !p)));
    }

    #[test]
    fn capture_reports_keys_instead_of_a_command() {
        let mut state = hook(shift_win());
        state.capturing = true;
        state.listening_until = Some(Instant::now() + Duration::from_secs(60));
        // Even the activation hotkey itself is just keys while capturing.
        let swallowed = feed(&mut state, &[(LSHIFT, true), (LWIN, true), (LWIN, false), (LSHIFT, false)]);
        assert_eq!(vec![true, true, true, true], swallowed);
        assert_eq!(vec![HookEvent::Captured(BTreeSet::from([LSHIFT, LWIN]))], state.events);
        assert!(!state.capturing && state.listening_until.is_none());
    }

    /// Feeds (key, is_pressed) pairs; returns which of them were swallowed.
    fn feed(state: &mut HookState, keys: &[(Key, bool)]) -> Vec<bool> {
        let now = Instant::now();
        keys.iter().map(|&(k, p)| state.on_key(k, p, now)).collect()
    }

    fn shift_win() -> Vec<Hotkey> {
        vec![Hotkey::activation(vec![LSHIFT], LWIN), Hotkey::activation(vec![LWIN], LSHIFT)]
    }

    #[test]
    fn shift_is_reported_while_a_window_is_dragged() {
        let mut state = hook(Vec::new());
        feed(&mut state, &[(LSHIFT, true), (LSHIFT, false)]);
        assert!(state.events.is_empty(), "nobody asked");
        state.watch_shift = true;
        // Once as it goes down, however long it is held, and once as it comes up; never swallowed.
        let swallowed = feed(&mut state, &[(RSHIFT, true), (RSHIFT, true), (RSHIFT, false)]);
        assert_eq!((vec![false; 3], vec![HookEvent::Shift(true), HookEvent::Shift(false)]), (swallowed, state.events));
    }

    #[test]
    fn a_chord_activates_on_its_key_and_swallows_it() {
        const SPACE: Key = 0x20;
        let mut state = hook(vec![Hotkey::chord(vec![LCTRL], SPACE)]);
        // Either Ctrl will do. Space does not reach the application; Ctrl does.
        let swallowed = feed(&mut state, &[(RCTRL, true), (SPACE, true), (SPACE, false), (RCTRL, false)]);
        assert_eq!(vec![false, true, true, false], swallowed);
        assert_eq!(vec![HookEvent::Activated], state.events);
        // The command is whatever is pressed next.
        feed(&mut state, &[(V, true), (V, false)]);
        assert_eq!(Some(&HookEvent::Command(BTreeSet::from([V]))), state.events.last());
    }

    #[test]
    fn key_names_round_trip() {
        assert_eq!(Some(0xDD), parse_key("oemclosebrackets"));
        assert_eq!("Enter", key_name(0x0D));
        assert_eq!(Some(0x0D), parse_key("Return"));
        assert_eq!(None, parse_key("Activation"));
        for info in Action::all() {
            assert!(Action::parse(&info.name).is_some() && !info.default_keys.is_empty());
        }
        assert_eq!("Move focus left", Action::MoveFocus(Direction::Left).label());
        assert_eq!("Switch to desktop 9", Action::SwitchToDesktop(8).label());
        assert_eq!("Ctrl + Left", keys_label(&BTreeSet::from([LEFT, LCTRL])));
        assert_eq!("Shift + 1", keys_label(&BTreeSet::from([0x31, RSHIFT - 1])));
        assert_eq!(format!("Ctrl + Alt + Shift + {} + Space", crate::platform::SUPER_KEY), keys_label(&BTreeSet::from([0x20, LWIN, LSHIFT, LALT, LCTRL])));
        assert_eq!("]", key_label(0xDD));
        assert_eq!(Some(Action::MoveToDesktop(8)), Action::parse("movetodesktop9"));
        assert_eq!(70, Action::all().len());
    }

    #[test]
    fn activation_then_command() {
        let mut state = hook(shift_win());
        // Shift+Win pass through to applications; the command keys do not.
        let swallowed = feed(&mut state, &[(LSHIFT, true), (LWIN, true), (LWIN, false), (LSHIFT, false), (V, true), (V, false)]);
        assert_eq!(vec![false, false, false, false, true, true], swallowed);
        assert_eq!(vec![HookEvent::Activated, HookEvent::Command(BTreeSet::from([V]))], std::mem::take(&mut state.events));
        // Listening is over: keys reach applications again.
        assert_eq!(vec![false, false], feed(&mut state, &[(V, true), (V, false)]));
        assert!(state.events.is_empty());
    }

    #[test]
    fn command_chord_swallows_trailing_releases() {
        let mut state = hook(shift_win());
        feed(&mut state, &[(LWIN, true), (LSHIFT, true), (LSHIFT, false), (LWIN, false)]);
        let swallowed = feed(&mut state, &[(LCTRL, true), (LEFT, true), (LEFT, false), (LCTRL, false)]);
        assert_eq!(vec![true, true, true, true], swallowed);
        assert_eq!(vec![HookEvent::Activated, HookEvent::Command(BTreeSet::from([LCTRL, LEFT]))], state.events);
    }

    #[test]
    fn other_shortcuts_do_not_activate() {
        let mut state = hook(shift_win());
        // Win+Shift+S (snipping tool): the S clears the modifier state.
        feed(&mut state, &[(LWIN, true), (LSHIFT, true), (0x53, true), (0x53, false), (LSHIFT, false), (LWIN, false)]);
        assert!(state.listening_until.is_none() && state.events.is_empty());
    }

    #[test]
    fn command_mode_times_out() {
        let mut state = hook(shift_win());
        feed(&mut state, &[(LSHIFT, true), (LWIN, true), (LWIN, false), (LSHIFT, false)]);
        assert!(!state.on_key(V, true, Instant::now() + COMMAND_TIMEOUT + Duration::from_millis(1)));
        assert_eq!(vec![HookEvent::Activated], state.events);
    }

    #[test]
    fn direct_hotkey_fires_on_press_and_hides_the_key() {
        let mut state = hook(vec![Hotkey::direct(vec![LALT], LEFT, Action::MoveFocus(Direction::Left))]);
        let swallowed = feed(&mut state, &[(LALT, true), (LEFT, true), (LEFT, false), (LALT, false), (LEFT, true)]);
        assert_eq!(vec![false, true, true, false, false], swallowed);
        assert_eq!(vec![HookEvent::Direct(Action::MoveFocus(Direction::Left))], state.events);
    }
}
