//! The settings window: dark, compact and drawn by hand, in the manner of a terminal UI (the look
//! borrows from OpenCode: near-black, monospace, lower case, one warm accent). Rows are painted
//! through `Canvas`; only text entry uses real (edit) controls. Changes are written to settings.json
//! as they are made.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Controls::Dialogs::{ChooseColorW, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW};
use windows_sys::Win32::UI::Controls::{SetWindowTheme, EM_SETCUEBANNER};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::overlay::{Canvas, OPAQUE};
use super::window::{self, wide};
use super::{post, Msg};
use crate::keys::{self, Action, Key};
use crate::layout::{Policy, GROUPINGS, POLICIES};
use crate::settings::{self, Keybinding, Settings, COLORS, FLAGS, NUMBERS};
// The greys of the palette read the same as COLORREFs, which is how the edit controls take them.
use crate::theme::ink::{accent, BG, DIM, HOVER, MUTED, PANEL, RULE, TEXT};
use crate::theme::{CORNERS, LOOKS};
use crate::ui::{approach, Clock, ConfigOutcome, UiEvent};

// What the window reports as `UiEvent::Config(event, argument)`; the argument is a page or a row.
pub(super) const EV_NAV: usize = 1;
/// The row's main action: flip a toggle, take the next choice, ask for new keys, pick a colour.
pub(super) const EV_PRIMARY: usize = 2;
pub(super) const EV_BACK: usize = 3;
pub(super) const EV_ON: usize = 4;
pub(super) const EV_CLEAR: usize = 5;
pub(super) const EV_DIRECT: usize = 6;
pub(super) const EV_RESET: usize = 7;
pub(super) const EV_CLOSE: usize = 8;
pub(super) const EV_SEARCH: usize = 9;
pub(super) const EV_LISTS: usize = 10;
/// The eyedropper of an ignore list (0: processes, 1: window classes) was clicked / came back.
pub(super) const EV_PICK: usize = 11;
const EV_PICKED: usize = 12;

const ID_SEARCH: usize = 1;
const ID_PROCESSES: usize = 2;
const ID_CLASSES: usize = 3;

pub(super) const CLASS_NAME: &str = "TilerSettings";
const PAGES: [&str; 5] = ["general", "layout", "appearance", "keys", "exclusions"];
const KEYS: usize = 3;
const EXCLUSIONS: usize = 4;


// The layout, in unscaled pixels.
const WIDTH: i32 = 760;
const HEIGHT: i32 = 576;
const NAV: i32 = 168;
const LEFT: i32 = NAV + 28;
const RIGHT: i32 = WIDTH - 28;
/// Both columns start on this line: the name on the left, the first row on the right.
const TOP: i32 = 18;
/// Where the pages are listed from.
const NAV_TOP: i32 = TOP + ROW + 12;
/// Values end here; the arrow of the row under the cursor goes into the margin after it.
const VALUE_END: i32 = RIGHT - 16;
const ROW: i32 = 28;
const FOOT: i32 = HEIGHT - 62;

/// What is on each page: headings ("# ...") and under them the settings, by JSON name where there is one.
const GENERAL: &[&str] = &["# startup", "Autostart", "ShowStartupWindow", "NotifyVirtualDesktopServiceIncompatibility", "# commands", "ShowContextHints", "SoundOnFailure", "# mouse", "ModifierMoveWindow", "ModifierMoveWindowAutoFocus", "# displays", "MultiMonitorSupport"];
const LAYOUT: &[&str] = &["# new windows", "Policy", "AutoSplitCount", "AutoFloatNewWindows", "FloatGames", "GroupSimilarWindows", "Grouping", "# tiles", "AllocateNewPanelSpace", "AutoCollapsePanels", "WindowPadding", "# dragging", "DelayReposition", "ShowAffectedWindows", "ShowTiles"];
const APPEARANCE: &[&str] = &["# theme", "Look", "AnimateWindowMovement", "# colors", "SystemAccentColor", "OverrideAccentColor", "CustomAccentColor", "# tab bars", "PanelHeight", "PanelFontSize", "# outline", "ShowFocus", "ShowFocusDuringAction", "OutlineWidth", "OutlineCorners", "OverrideOutlineColor", "OutlineColor"];
/// The keys page starts with these; the keybindings follow, by `SECTIONS`.
const ACTIVATION: &[&str] = &["# activation", "Activation", "ActivateOnCapsLock"];

type Allowed = fn(&Settings) -> bool;

/// Settings that only matter while another allows it. They are listed under that one, indented, and
/// greyed out while it rules them out.
const DEPENDS: &[(&str, Allowed)] = &[
    ("ModifierMoveWindowAutoFocus", |s| s.modifier_move_window),
    ("AutoSplitCount", |s| s.layout_policy == Policy::Classic),
    ("Grouping", |s| s.group_similar_windows),
    ("CustomAccentColor", |s| s.override_accent_color),
    ("OutlineColor", |s| s.override_outline_color),
    ("PanelFontSize", |s| s.panel_height > 0),
];

/// The sections of the keybindings, in the order they are listed.
const SECTIONS: [&str; 9] = ["general", "focus", "windows", "panels", "resize", "desktops", "move to desktop", "displays", "move to display"];

/// The section (of `SECTIONS`) an action is listed in.
fn section(action: Action) -> usize {
    use Action::*;
    match action {
        ToggleManager | RefreshWorkspace | Cancel | ShowDesktop => 0,
        MoveFocus(_) => 1,
        Move(_) | Swap(_) | ToggleFloatingMode => 2,
        CreateHorizontalPanel | CreateVerticalPanel | CreateStackPanel | PullWindowUp => 3,
        IncreaseWidth | IncreaseHeight | DecreaseWidth | DecreaseHeight => 4,
        SwitchToPreviousDesktop | SwitchToLeftDesktop | SwitchToRightDesktop | SwitchToDesktop(_) => 5,
        MoveToPreviousDesktop | MoveToLeftDesktop | MoveToRightDesktop | MoveToDesktop(_) => 6,
        SwitchToPreviousDisplay | SwitchToDisplay(_) => 7,
        MoveToPreviousDisplay | MoveToDisplay(_) => 8,
    }
}

/// What a setting does, shown at the bottom while it is under the cursor: one short sentence.
const HELP: &[(&str, &str)] = &[
    ("Activation", "Press this, then a command key. Enter changes it, Del turns it off. Needs a modifier key."),
    ("ActivateOnCapsLock", "Tapping Caps Lock also starts a command."),
    ("Autostart", "Start tiler automatically when you sign in to Windows."),
    ("MultiMonitorSupport", "Turn this off to tile only your main display."),
    ("ModifierMoveWindow", "Hold Alt and drag anywhere in a window to move it."),
    ("ModifierMoveWindowAutoFocus", "Also focus the window when you move it this way."),
    ("ShowContextHints", "After you press the hotkey, a popup lists the commands you can use."),
    ("ShowStartupWindow", "Shows a reminder of the hotkey each time tiler starts."),
    ("SoundOnFailure", "Plays a beep when a command can't be done."),
    ("NotifyVirtualDesktopServiceIncompatibility", "Some Windows versions don't let tiler switch virtual desktops."),
    ("AutoSplitCount", "Classic layout only. Once a panel has this many windows, the next one splits a window."),
    ("AllocateNewPanelSpace", "New panels start with an empty slot for the next window you open."),
    ("AutoCollapsePanels", "When a panel is down to one window, that window replaces the panel."),
    ("DelayReposition", "Edge: goes beside. Middle: swaps. Hold Shift to make tabs or to tile a floating window."),
    ("AutoFloatNewWindows", "New windows float until you tile them: drag to a screen edge or press the float key."),
    ("FloatGames", "Games open floating, like dialogs. Press the float key if you want one tiled."),
    ("GroupSimilarWindows", "New windows open next to other windows from the same app."),
    ("Grouping", "Put them side by side in one panel, or as tabs in one tile."),
    ("WindowPadding", "How much space to leave between windows."),
    ("Look", "Terminal looks like this window. Windows 11 uses Mica and your system font and colors."),
    ("AnimateWindowMovement", "Windows, outlines and tabs slide into place instead of jumping."),
    ("ShowFocus", "Draws an outline around the window you're working in."),
    ("ShowFocusDuringAction", "Shows the outline from the hotkey until you pick a command."),
    ("ShowAffectedWindows", "While you drag, shows where the other windows will end up."),
    ("ShowTiles", "While you drag, shows every tile and every empty space."),
    ("PanelHeight", "Height of the tab strip above a panel. Set it to 0 to hide the tabs."),
    ("PanelFontSize", "Text size of the tab titles."),
    ("OutlineWidth", "How thick the focus outline and the drop preview are."),
    ("OutlineCorners", "Match the window copies each window's corners. A theme's border-radius overrides this."),
    ("SystemAccentColor", "It gets lightened where it would be too dark to read."),
    ("OverrideAccentColor", "Uses your color instead of the Windows accent color."),
    ("CustomAccentColor", "Click to pick a color. For more control, edit themes\\custom.css."),
    ("OverrideOutlineColor", "Gives the focus outline and drop preview their own color instead of the accent color."),
    ("OutlineColor", "Click to pick a color."),
];

/// What each layout policy does, in the order of `POLICIES`.
const POLICY_HELP: [&str; 5] = [
    "Picks for you: columns on wide or large displays, otherwise a main window and a stack.",
    "New windows open beside the focused one. Full panels split.",
    "Fills the width with columns first, then adds rows inside them.",
    "Each new window takes half of the focused tile.",
    "One big main window, with the others stacked next to it.",
];
const KEYS_HELP: &str = "Enter sets new keys, Del clears them. Direct means it works without the hotkey.";
const IDLE: &str = "changes save automatically";
/// Where the edit controls sit (search, processes, window classes), from the top.
const EDIT_TOPS: [i32; 3] = [TOP + 5, TOP + ROW + 8, TOP + 2 * ROW + 176];
/// How far the rows of a page travel when it is opened.
const PAGE_SLIDE: f64 = 14.0;

/// What a row edits.
#[derive(Clone, Copy, PartialEq)]
enum Field {
    /// Nothing: the name of the section that follows.
    Heading(&'static str),
    Flag(usize),
    Number(usize),
    Autostart,
    Activation,
    Policy,
    Grouping,
    Look,
    Corners,
    Color(usize),
    Binding(usize),
}

enum Value {
    /// A heading has none.
    None,
    Toggle(bool),
    /// One of several, or a number: shown between arrows.
    Choice(String),
    Color(u32),
    Keys { text: String, direct: bool },
}

struct Row {
    field: Field,
    label: String,
    value: Value,
    help: &'static str,
    /// Listed under the setting it depends on, and greyed out unless that one lets it matter.
    nested: bool,
    enabled: bool,
}

/// Something that can be clicked.
#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Nav(usize),
    Row(usize),
    Back(usize),
    On(usize),
    Clear(usize),
    Direct(usize),
    Reset,
    /// The eyedropper of an ignore list.
    Pick(usize),
}

/// What the window procedure paints and interprets input against.
#[derive(Default)]
struct View {
    scale: f64,
    /// Regular and bold.
    fonts: [isize; 2],
    page: usize,
    rows: Vec<Row>,
    /// The row under the mouse or chosen with the arrow keys.
    cursor: Option<usize>,
    /// The first row shown, where there are more than fit.
    scroll: usize,
    /// The status has something to say about what was just done: it is shown in place of the help
    /// of the row under the cursor, until the cursor moves on or something else is done.
    notice: bool,
    /// The row (a keybinding or the activation hotkey) waiting for its new keys.
    capturing: Option<Field>,
    status: String,
    /// The width of a character, in pixels: the face is monospaced, so text can be measured by counting.
    character: i32,
    /// The marker of the page list and the highlight of the row under the cursor, as drawn now
    /// (unscaled pixels from the top, and 0 to 255 for how visible the highlight is). Both glide.
    marker_y: f64,
    highlight_y: f64,
    highlight_level: f64,
    /// A page that was just opened arrives: its rows are this far (unscaled pixels) from where they
    /// belong, and this visible (0 to 255). From the page above they come from above.
    shift: f64,
    fade: f64,
    clock: Clock,
    mouse: (i32, i32),
    /// The ignore list (0: processes, 1: window classes) that gets the next window clicked, and the
    /// window the eyedropper came back with.
    picking: Option<usize>,
    picked: isize,
    /// Where things were painted last, topmost last.
    hits: Vec<(RECT, Hit)>,
}

thread_local! {
    static VIEW: RefCell<View> = RefCell::new(View::default());
}

impl View {
    fn rows_top(&self) -> i32 {
        if self.page == KEYS { TOP + ROW + 12 } else { TOP }
    }

    fn visible(&self) -> usize {
        ((FOOT - 6 - self.rows_top()) / ROW) as usize
    }

    /// Where the highlight belongs: the top of the row under the cursor, if that row is in view.
    fn highlight_goal(&self) -> Option<f64> {
        let slot = self.cursor?.checked_sub(self.scroll).filter(|&slot| slot < self.visible())?;
        Some((self.rows_top() + ROW * slot as i32) as f64)
    }

    /// Moves marker, page and highlight a step towards where they belong; true once they are there.
    fn step(&mut self, seconds: f64) -> bool {
        let (marker, highlight) = ((NAV_TOP + ROW * self.page as i32) as f64, self.highlight_goal());
        self.marker_y = approach(self.marker_y, marker, seconds);
        (self.shift, self.fade) = (approach(self.shift, 0.0, seconds), approach(self.fade, 255.0, seconds));
        // Appearing, the highlight starts where it belongs; from row to row it travels.
        if let Some(y) = highlight {
            self.highlight_y = if self.highlight_level == 0.0 { y } else { approach(self.highlight_y, y, seconds) };
        }
        let level = if highlight.is_some() { 255.0 } else { 0.0 };
        self.highlight_level = approach(self.highlight_level, level, seconds);
        self.marker_y == marker && self.shift == 0.0 && self.fade == 255.0 && self.highlight_level == level && highlight.is_none_or(|y| self.highlight_y == y)
    }

    fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)).map(|h| h.1)
    }

    /// Moves the row cursor (keyboard) and keeps it in view. Headings are passed over.
    fn move_cursor(&mut self, by: isize) {
        let heading = |row: usize| matches!(self.rows.get(row), Some(Row { field: Field::Heading(_), .. }));
        let direction = if self.cursor.is_none() || by > 0 { 1 } else { -1 };
        let mut next = self.cursor.map_or(0, |c| c.saturating_add_signed(by)).min(self.rows.len().saturating_sub(1));
        while heading(next) {
            next = next.wrapping_add_signed(direction);
        }
        if next >= self.rows.len() {
            return; // nothing but headings that way
        }
        (self.cursor, self.notice) = (Some(next), false);
        // Along with its heading, where that is the row above.
        let first = if next > 0 && heading(next - 1) { next - 1 } else { next };
        self.scroll = self.scroll.clamp((next + 1).saturating_sub(self.visible()), first);
    }
}

fn paint(view: &mut View, canvas: &mut Canvas) {
    let (scale, mouse, [regular, bold]) = (view.scale, view.mouse, view.fonts);
    let s = move |v: i32| (v as f64 * scale).round() as i32;
    let rect = move |left: i32, top: i32, right: i32, bottom: i32| RECT { left: s(left), top: s(top), right: s(right), bottom: s(bottom) };
    let over = move |r: &RECT| (r.left..r.right).contains(&mouse.0) && (r.top..r.bottom).contains(&mouse.1);
    let lit = |r: &RECT, idle: u32, hot: u32| OPAQUE | if over(r) { hot } else { idle };
    let line = s(1).max(1);
    // The page itself, as opposed to what is around it: on its way in while it has just been opened.
    let (dy, level) = (view.shift.round() as i32, (view.fade as u32).min(255));
    let ink = move |color: u32| level << 24 | color;
    let lit_ink = |r: &RECT, idle: u32, hot: u32| ink(if over(r) { hot } else { idle });
    let mut hits = Vec::new();

    canvas.rounded(rect(0, 0, WIDTH, HEIGHT), 0, 0, 0, OPAQUE | BG);
    canvas.rounded(RECT { left: s(NAV), top: 0, right: s(NAV) + line, bottom: s(HEIGHT) }, 0, 0, 0, OPAQUE | RULE);
    canvas.text(bold, "tiler", rect(28, TOP, NAV, TOP + ROW), OPAQUE | accent(), DT_VCENTER);
    // The one accent mark: it travels to the page that is open.
    let marker = view.marker_y.round() as i32;
    canvas.rounded(rect(14, marker + 6, 17, marker + ROW - 6), line, 0, 0, OPAQUE | accent());
    for (i, name) in PAGES.iter().enumerate() {
        let y = NAV_TOP + ROW * i as i32;
        let item = rect(0, y, NAV, y + ROW);
        canvas.text(regular, name, rect(28, y, NAV, y + ROW), if i == view.page { OPAQUE | TEXT } else { lit(&item, MUTED, TEXT) }, DT_VCENTER);
        hits.push((item, Hit::Nav(i)));
    }
    // What the keyboard does, where a terminal program would say it.
    for (i, (key, does)) in [("\u{2191}\u{2193}", "move"), ("\u{2190}\u{2192}", "change"), ("tab", "next page"), ("esc", "close")].iter().enumerate() {
        let y = HEIGHT - 20 - 22 * (4 - i as i32);
        canvas.text(regular, key, rect(28, y, 68, y + 22), OPAQUE | MUTED, DT_VCENTER);
        canvas.text(regular, does, rect(68, y, NAV, y + 22), OPAQUE | DIM, DT_VCENTER);
    }

    // The frames around the edit controls.
    let frame = |canvas: &mut Canvas, r: RECT| canvas.rounded(r, s(6), line, ink(RULE), ink(PANEL));
    match view.page {
        KEYS => frame(canvas, rect(LEFT - 12, TOP + dy, LEFT + 268, TOP + ROW + dy)),
        EXCLUSIONS => {
            canvas.text(regular, "processes", rect(LEFT, TOP + dy, RIGHT, TOP + ROW + dy), ink(MUTED), DT_VCENTER);
            frame(canvas, rect(LEFT - 12, TOP + ROW + dy, RIGHT + 12, TOP + ROW + 156 + dy));
            canvas.text(regular, "window classes", rect(LEFT, TOP + ROW + 168 + dy, RIGHT, TOP + 2 * ROW + 168 + dy), ink(MUTED), DT_VCENTER);
            frame(canvas, rect(LEFT - 12, TOP + 2 * ROW + 168 + dy, RIGHT + 12, TOP + 2 * ROW + 324 + dy));
            // The eyedroppers, one for each list.
            for (list, top) in [TOP, TOP + ROW + 168].into_iter().enumerate() {
                let link = rect(RIGHT - 130, top + dy, RIGHT + 12, top + ROW + dy);
                let color = if view.picking == Some(list) { ink(accent()) } else { lit_ink(&link, MUTED, TEXT) };
                canvas.text(regular, "pick a window", RECT { right: s(RIGHT), ..link }, color, DT_RIGHT | DT_VCENTER);
                hits.push((link, Hit::Pick(list)));
            }
        }
        _ => {}
    }

    // The highlight is one thing that moves from row to row, not a state of each row.
    if view.highlight_level > 0.0 {
        let y = view.highlight_y.round() as i32 + dy;
        canvas.rounded(rect(LEFT - 12, y + 1, RIGHT + 12, y + ROW - 1), s(5), 0, 0, (view.highlight_level as u32 * level / 255) << 24 | HOVER);
    }
    let (top, visible, character) = (view.rows_top() + dy, view.visible(), view.character.max(1));
    for (slot, (index, row)) in view.rows.iter().enumerate().skip(view.scroll).take(visible).enumerate() {
        let y = top + ROW * slot as i32;
        if let Field::Heading(title) = row.field {
            // A section: its name, and a rule from there to the end of the row.
            canvas.text(regular, title, rect(LEFT, y, RIGHT, y + ROW), ink(MUTED), DT_VCENTER);
            let (start, middle) = (s(LEFT + 10) + title.chars().count() as i32 * character, s(y + ROW / 2));
            canvas.rounded(RECT { left: start, top: middle, right: s(RIGHT), bottom: middle + line }, 0, 0, 0, ink(RULE));
            continue;
        }
        hits.push((rect(LEFT - 12, y, RIGHT + 12, y + ROW), Hit::Row(index)));
        // What depends on the setting above it stands under it, greyed out while it cannot be changed.
        let (left, current) = (LEFT + if row.nested { 18 } else { 0 }, view.cursor == Some(index) && row.enabled);
        let tone = |color: u32| ink(if row.enabled { color } else { DIM });
        let value = rect(LEFT + 200, y, VALUE_END, y + ROW);
        // The label gets what its value leaves.
        let label_end = match &row.value {
            Value::None | Value::Toggle(_) => VALUE_END - 40,
            Value::Choice(text) => VALUE_END - 40 - (text.chars().count() as f64 * character as f64 / scale) as i32,
            Value::Color(_) => VALUE_END - 100,
            Value::Keys { .. } => LEFT + 300,
        };
        canvas.text(regular, &row.label, rect(left, y, label_end, y + ROW), tone(if current { 0xFFFFFF } else { TEXT }), DT_VCENTER | DT_END_ELLIPSIS);
        match &row.value {
            Value::None => {}
            Value::Toggle(on) => canvas.text(regular, if *on { "on" } else { "off" }, value, tone(if *on { accent() } else { DIM }), DT_RIGHT | DT_VCENTER),
            Value::Choice(text) => {
                canvas.text(regular, text, value, tone(TEXT), DT_RIGHT | DT_VCENTER);
                if current {
                    // Arrows only where they can be used: around the value of the row under the cursor.
                    let start = value.right - text.chars().count() as i32 * character;
                    let (back, on) = (RECT { left: start - s(22), right: start - s(2), ..value }, RECT { left: value.right + s(2), right: value.right + s(22), ..value });
                    canvas.text(regular, "\u{2039}", back, lit_ink(&back, MUTED, accent()), DT_CENTER | DT_VCENTER);
                    canvas.text(regular, "\u{203A}", on, lit_ink(&on, MUTED, accent()), DT_CENTER | DT_VCENTER);
                    hits.extend([(back, Hit::Back(index)), (on, Hit::On(index))]);
                }
            }
            Value::Color(color) => {
                canvas.rounded(rect(VALUE_END - 80, y + 8, VALUE_END - 68, y + 20), s(3), line, ink(RULE), tone(*color));
                canvas.text(regular, &format!("#{color:06x}"), value, tone(TEXT), DT_RIGHT | DT_VCENTER);
            }
            Value::Keys { text, direct } => {
                let (keys, tag, clear) = (rect(LEFT + 300, y, VALUE_END - 90, y + ROW), rect(VALUE_END - 78, y, VALUE_END - 22, y + ROW), rect(VALUE_END - 16, y, VALUE_END + 6, y + ROW));
                // Only a keybinding can be direct: the activation hotkey is what the others do without.
                let binding = matches!(row.field, Field::Binding(_));
                if view.capturing == Some(row.field) {
                    canvas.text(regular, "press the new keys\u{2026}", keys, ink(accent()), DT_RIGHT | DT_VCENTER);
                } else {
                    let (text, color) = if text.is_empty() { ("none", DIM) } else { (text.as_str(), TEXT) };
                    canvas.text(regular, text, keys, ink(color), DT_RIGHT | DT_VCENTER | DT_END_ELLIPSIS);
                }
                if binding && (*direct || current) {
                    canvas.text(regular, "direct", tag, if *direct { ink(accent()) } else { lit_ink(&tag, DIM, TEXT) }, DT_CENTER | DT_VCENTER);
                }
                if current {
                    canvas.text(regular, "\u{00D7}", clear, lit_ink(&clear, MUTED, TEXT), DT_CENTER | DT_VCENTER);
                    hits.push((clear, Hit::Clear(index)));
                    hits.extend(binding.then_some((tag, Hit::Direct(index))));
                }
            }
        }
    }
    if view.rows.len() > visible {
        let (track, count) = (ROW * visible as i32, view.rows.len() as i32);
        let thumb = rect(RIGHT + 18, top + track * view.scroll as i32 / count, RIGHT + 21, top + track * (view.scroll + visible) as i32 / count);
        canvas.rounded(thumb, line, 0, 0, ink(DIM));
    }

    canvas.rounded(RECT { left: s(LEFT - 12), top: s(FOOT), right: s(RIGHT + 12), bottom: s(FOOT) + line }, 0, 0, 0, OPAQUE | RULE);
    let help = view.cursor.and_then(|c| view.rows.get(c)).map(|row| row.help).filter(|help| !help.is_empty() && !view.notice);
    canvas.text(regular, help.unwrap_or(&view.status), rect(LEFT, FOOT + 10, RIGHT - 150, HEIGHT - 6), OPAQUE | MUTED, DT_WORDBREAK);
    let reset = rect(RIGHT - 140, FOOT + 6, RIGHT + 12, FOOT + 28);
    canvas.text(regular, "reset to defaults", RECT { right: s(RIGHT), ..reset }, lit(&reset, DIM, TEXT), DT_RIGHT | DT_VCENTER);
    hits.push((reset, Hit::Reset));
    view.hits = hits;
}

unsafe extern "system" fn config_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let (x, y) = ((lparam & 0xFFFF) as i16 as i32, (lparam >> 16 & 0xFFFF) as i16 as i32);
    let event = |event: usize, argument: usize| _ = post(Msg::Ui(UiEvent::Config(event, argument as u32)));
    // The cursor row or the page changed: repaint, and let the highlight travel there (the
    // application steps the animation from its frame timer, which this wakes).
    let redraw = || {
        InvalidateRect(hwnd, null(), 0);
        VIEW.with_borrow_mut(|view| _ = view.clock.tick());
        post(Msg::Frame);
    };
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut client = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetClientRect(hwnd, &mut client);
            VIEW.with(|view| {
                // Never painted while the state is being changed; skip the frame if it ever happens.
                if let (Ok(mut view), Some(mut canvas)) = (view.try_borrow_mut(), Canvas::new(client.right, client.bottom)) {
                    paint(&mut view, &mut canvas);
                    BitBlt(dc, 0, 0, client.right, client.bottom, canvas.dc, 0, 0, SRCCOPY);
                }
            });
            EndPaint(hwnd, &ps);
        }
        WM_ERASEBKGND => return 1,
        WM_MOUSEMOVE => {
            let changed = VIEW.with_borrow_mut(|view| {
                let before = view.hit(view.mouse.0, view.mouse.1);
                view.mouse = (x, y);
                let now = view.hit(x, y);
                if let Some(Hit::Row(row) | Hit::Back(row) | Hit::On(row) | Hit::Clear(row) | Hit::Direct(row)) = now {
                    view.notice &= view.cursor == Some(row);
                    view.cursor = Some(row);
                }
                before != now
            });
            if changed {
                redraw();
                let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                TrackMouseEvent(&mut track);
            }
        }
        0x02A3 /* WM_MOUSELEAVE */ => {
            VIEW.with_borrow_mut(|view| view.mouse = (-1, -1));
            redraw();
        }
        WM_LBUTTONDOWN => _ = SetFocus(hwnd),
        WM_LBUTTONUP => match VIEW.with_borrow(|view| view.hit(x, y)) {
            Some(Hit::Nav(page)) => event(EV_NAV, page),
            Some(Hit::Row(row)) => event(EV_PRIMARY, row),
            Some(Hit::Back(row)) => event(EV_BACK, row),
            Some(Hit::On(row)) => event(EV_ON, row),
            Some(Hit::Clear(row)) => event(EV_CLEAR, row),
            Some(Hit::Direct(row)) => event(EV_DIRECT, row),
            Some(Hit::Reset) => event(EV_RESET, 0),
            Some(Hit::Pick(list)) => event(EV_PICK, list),
            None => {}
        },
        WM_MOUSEWHEEL => {
            let up = (wparam >> 16) as i16 > 0;
            VIEW.with_borrow_mut(|view| {
                let last = view.rows.len().saturating_sub(view.visible());
                view.scroll = if up { view.scroll.saturating_sub(3) } else { (view.scroll + 3).min(last) };
            });
            redraw();
        }
        WM_KEYDOWN => {
            let (page, cursor) = VIEW.with_borrow(|view| (view.page, view.cursor));
            match (wparam as u16, cursor) {
                (VK_ESCAPE, _) => event(EV_CLOSE, 0),
                (VK_TAB, _) => event(EV_NAV, (page + if GetKeyState(VK_SHIFT as i32) < 0 { PAGES.len() - 1 } else { 1 }) % PAGES.len()),
                (VK_UP | VK_DOWN, _) => {
                    VIEW.with_borrow_mut(|view| view.move_cursor(if wparam as u16 == VK_UP { -1 } else { 1 }));
                    redraw();
                }
                (VK_LEFT, Some(row)) => event(EV_BACK, row),
                (VK_RIGHT, Some(row)) => event(EV_ON, row),
                (VK_SPACE | VK_RETURN, Some(row)) => event(EV_PRIMARY, row),
                (VK_DELETE, Some(row)) => event(EV_CLEAR, row),
                _ => {}
            }
        }
        WM_COMMAND => match (wparam & 0xFFFF, (wparam >> 16) as u32) {
            (ID_SEARCH, 0x0300 /* EN_CHANGE */) => event(EV_SEARCH, 0),
            (ID_PROCESSES | ID_CLASSES, 0x0200 /* EN_KILLFOCUS */) => event(EV_LISTS, 0),
            _ => {}
        },
        WM_CTLCOLOREDIT => {
            let dc = wparam as HDC;
            SetTextColor(dc, TEXT);
            SetBkColor(dc, PANEL);
            SetDCBrushColor(dc, PANEL);
            return GetStockObject(DC_BRUSH) as LRESULT;
        }
        WM_CLOSE => event(EV_CLOSE, 0),
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    0
}

/// The window behind the eyedropper (see `ConfigWindow::pick`).
unsafe extern "system" fn picker_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // A click picks the window under it; a right click, a key, or the user going elsewhere calls it off.
    let over = matches!(msg, WM_LBUTTONUP | WM_RBUTTONUP | WM_KEYDOWN) || msg == WM_ACTIVATE && wparam & 0xFFFF == WA_INACTIVE as usize;
    if !over {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    // Once only: hiding the window deactivates it, which comes back here.
    if let Some(list) = VIEW.with_borrow_mut(|view| view.picking.take()) {
        ShowWindow(hwnd, SW_HIDE); // what was clicked is underneath
        let mut point = POINT { x: 0, y: 0 };
        GetCursorPos(&mut point);
        let picked = if msg == WM_LBUTTONUP { GetAncestor(WindowFromPoint(point), GA_ROOT) } else { null_mut() };
        VIEW.with_borrow_mut(|view| view.picked = picked as isize);
        _ = post(Msg::Ui(UiEvent::Config(EV_PICKED, list as u32)));
        DestroyWindow(hwnd);
    }
    0
}

pub struct ConfigWindow {
    pub(super) hwnd: HWND,
    /// Search, processes, window classes.
    edits: [HWND; 3],
    draft: Settings,
    saved: Settings,
    autostart: bool,
    saved_autostart: bool,
    custom_colors: [u32; 16],
}

impl Drop for ConfigWindow {
    fn drop(&mut self) {
        keys::capture_keys(false);
        let fonts = VIEW.with_borrow_mut(|view| std::mem::take(view).fonts);
        unsafe {
            DestroyWindow(self.hwnd);
            fonts.iter().for_each(|&font| _ = DeleteObject(font as _));
        }
    }
}

impl ConfigWindow {
    /// `scale` is the DPI scaling of the display the window opens on.
    pub fn open(settings: &Settings, scale: f64) -> ConfigWindow {
        let class_name = wide(CLASS_NAME);
        let s = |v: i32| (v as f64 * scale).round() as i32;
        let hwnd = unsafe {
            let mut class: WNDCLASSW = std::mem::zeroed();
            class.lpfnWndProc = Some(config_proc);
            class.lpszClassName = class_name.as_ptr();
            class.hbrBackground = GetStockObject(BLACK_BRUSH);
            class.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
            RegisterClassW(&class);
            let mut frame = RECT { left: 0, top: 0, right: s(WIDTH), bottom: s(HEIGHT) };
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
            AdjustWindowRectEx(&mut frame, style, 0, 0);
            let (width, height) = (frame.right - frame.left, frame.bottom - frame.top);
            let (x, y) = ((GetSystemMetrics(SM_CXSCREEN) - width) / 2, (GetSystemMetrics(SM_CYSCREEN) - height) / 2);
            let hwnd = CreateWindowExW(0, class_name.as_ptr(), wide("tiler").as_ptr(), style, x.max(0), y.max(0), width, height, null_mut(), null_mut(), null_mut(), null());
            super::set_window_icon(hwnd); // not the class's: it is drawn again when the accent colour changes
            // A dark title bar in the window's own colours, where the system can do that.
            for (attribute, value) in [(DWMWA_USE_IMMERSIVE_DARK_MODE, 1), (DWMWA_CAPTION_COLOR, BG), (DWMWA_TEXT_COLOR, MUTED), (DWMWA_BORDER_COLOR, RULE)] {
                DwmSetWindowAttribute(hwnd, attribute as u32, &value as *const u32 as *const _, 4);
            }
            hwnd
        };
        // Greyscale smoothing (4), which is what `Canvas::text` needs.
        let face = wide(if window::has_rounded_corners() { "Cascadia Mono" } else { "Consolas" });
        let font = |weight| unsafe { CreateFontW(-s(13), 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 4, 0, face.as_ptr()) } as isize;
        let fonts = [font(400), font(700)];
        let edit = |style: u32, x: i32, y: i32, width: i32, height: i32, id: usize| unsafe {
            let style = WS_CHILD | WS_TABSTOP | style;
            let control = CreateWindowExW(0, wide("EDIT").as_ptr(), null(), style, s(x), s(y), s(width), s(height), hwnd, id as HMENU, null_mut(), null());
            SendMessageW(control, WM_SETFONT, fonts[0] as WPARAM, 1);
            SetWindowTheme(control, wide("DarkMode_Explorer").as_ptr(), null()); // dark scroll bars
            control
        };
        const LINES: u32 = WS_VSCROLL | (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32;
        let edits = [
            edit(ES_AUTOHSCROLL as u32, LEFT, EDIT_TOPS[0], 256, 18, ID_SEARCH),
            edit(LINES, LEFT, EDIT_TOPS[1], RIGHT - LEFT + 8, 140, ID_PROCESSES),
            edit(LINES, LEFT, EDIT_TOPS[2], RIGHT - LEFT + 8, 140, ID_CLASSES),
        ];
        unsafe { SendMessageW(edits[0], EM_SETCUEBANNER, 1, wide("search").as_ptr() as LPARAM) };
        // The face is monospaced: one character's width measures everything.
        let character = unsafe {
            let dc = GetDC(hwnd);
            let (old, mut size) = (SelectObject(dc, fonts[0] as HGDIOBJ), SIZE { cx: 0, cy: 0 });
            GetTextExtentPoint32W(dc, wide("0").as_ptr(), 1, &mut size);
            SelectObject(dc, old);
            ReleaseDC(hwnd, dc);
            size.cx
        };
        VIEW.with_borrow_mut(|view| *view = View { scale, fonts, character, status: IDLE.into(), mouse: (-1, -1), marker_y: NAV_TOP as f64, fade: 255.0, ..View::default() });
        let autostart = window::is_autostart_enabled();
        let mut window = ConfigWindow { hwnd, edits, draft: Settings::default(), saved: Settings::default(), autostart, saved_autostart: autostart, custom_colors: [0xFFFFFF; 16] };
        window.reload(settings);
        window.focus();
        window
    }

    /// Brings the window to the front.
    pub fn focus(&self) {
        unsafe {
            ShowWindow(self.hwnd, SW_SHOWNORMAL);
            SetForegroundWindow(self.hwnd);
        }
    }

    /// The edit controls are windows of their own: they travel with the page they are on.
    fn place_edits(&self) {
        let (scale, shift) = VIEW.with_borrow(|view| (view.scale, view.shift));
        let s = |v: f64| (v * scale).round() as i32;
        for (&edit, top) in self.edits.iter().zip(EDIT_TOPS) {
            unsafe { SetWindowPos(edit, null_mut(), s(LEFT as f64), s(top as f64 + shift), 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) };
        }
    }

    /// Moves the page marker, a page on its way in and the row highlight a frame further; `enabled`
    /// false takes them all the way.
    pub fn animate(&mut self, enabled: bool) {
        let repaint = VIEW.with_borrow_mut(|view| {
            if !view.clock.is_running() {
                return false;
            }
            let seconds = if enabled { view.clock.tick() } else { f64::INFINITY };
            if view.step(seconds) {
                view.clock.stop();
            }
            true
        });
        if repaint {
            self.place_edits();
            unsafe { InvalidateRect(self.hwnd, null(), 0) };
        }
    }

    pub fn is_animating(&self) -> bool {
        VIEW.with_borrow(|view| view.clock.is_running())
    }

    /// The settings changed behind the window's back (the file was edited).
    pub fn reload(&mut self, settings: &Settings) {
        (self.draft, self.saved) = (settings.clone(), settings.clone());
        self.show_lists();
        self.refresh();
    }

    /// Puts the draft's ignore lists into their edit controls.
    fn show_lists(&self) {
        for (edit, lines) in [(self.edits[1], &self.draft.process_ignore_list), (self.edits[2], &self.draft.class_ignore_list)] {
            unsafe { SetWindowTextW(edit, wide(&lines.join("\r\n")).as_ptr()) };
        }
    }

    fn text(&self, edit: HWND) -> String {
        let mut buf = vec![0u16; 8192];
        let len = unsafe { GetWindowTextW(edit, buf.as_mut_ptr(), buf.len() as i32) };
        String::from_utf16_lossy(&buf[..len.max(0) as usize])
    }

    fn row(&self, field: Field) -> Row {
        let mut draft = self.draft.clone();
        let lower = |text: &str| text.to_lowercase();
        let (name, label, value) = match field {
            Field::Heading(title) => ("", title.to_string(), Value::None),
            Field::Flag(i) => (FLAGS[i].0, lower(FLAGS[i].1), Value::Toggle(*FLAGS[i].2(&mut draft))),
            Field::Number(i) => (NUMBERS[i].0, lower(NUMBERS[i].1), Value::Choice(NUMBERS[i].2(&mut draft).to_string())),
            Field::Autostart => ("Autostart", "start tiler with windows".into(), Value::Toggle(self.autostart)),
            Field::Activation => {
                let text = draft.activation_hotkey.as_ref().map_or(String::new(), |keys| lower(&keys::keys_label(keys)));
                ("Activation", "activation hotkey".into(), Value::Keys { text, direct: false })
            }
            Field::Policy => ("Policy", "layout for new windows".into(), Value::Choice(lower(POLICIES.iter().find(|p| p.0 == draft.layout_policy).map_or("", |p| p.2)))),
            Field::Grouping => ("Grouping", "show the group".into(), Value::Choice(lower(GROUPINGS.iter().find(|g| g.0 == draft.group_mode).map_or("", |g| g.2)))),
            Field::Look => ("Look", "theme".into(), Value::Choice(lower(LOOKS.iter().find(|l| l.0 == draft.panel_theme).map_or("", |l| l.2)))),
            Field::Corners => ("OutlineCorners", "outline corners".into(), Value::Choice(lower(CORNERS.iter().find(|c| c.0 == draft.outline_corners).map_or("", |c| c.2)))),
            Field::Color(i) => (COLORS[i].0, lower(COLORS[i].1), Value::Color(*COLORS[i].2(&mut draft))),
            Field::Binding(i) => {
                let binding = draft.keybindings[i].1.as_ref();
                let value = Value::Keys { text: binding.map_or(String::new(), |b| lower(&keys::keys_label(&b.keys))), direct: binding.is_some_and(|b| b.is_direct_mode) };
                ("", lower(&Action::all()[i].label), value)
            }
        };
        let help = match field {
            Field::Policy => POLICY_HELP[POLICIES.iter().position(|p| p.0 == draft.layout_policy).unwrap_or(0)],
            Field::Binding(_) => KEYS_HELP,
            _ => HELP.iter().find(|h| h.0 == name).map_or("", |h| h.1),
        };
        let depends = DEPENDS.iter().find(|depends| depends.0 == name);
        Row { field, label, value, help, nested: depends.is_some(), enabled: depends.is_none_or(|depends| depends.1(&draft)) }
    }

    /// The rows of a page; those of the keys page are narrowed down by the search box.
    fn rows(&self, page: usize) -> Vec<Row> {
        let named = |names: &[&'static str]| -> Vec<Row> {
            let field = |name: &&'static str| match *name {
                "Autostart" => Some(Field::Autostart),
                "Activation" => Some(Field::Activation),
                "Policy" => Some(Field::Policy),
                "Grouping" => Some(Field::Grouping),
                "Look" => Some(Field::Look),
                "OutlineCorners" => Some(Field::Corners),
                name => match name.strip_prefix("# ") {
                    Some(title) => Some(Field::Heading(title)),
                    None => (FLAGS.iter().position(|f| f.0 == name).map(Field::Flag))
                        .or_else(|| NUMBERS.iter().position(|n| n.0 == name).map(Field::Number))
                        .or_else(|| COLORS.iter().position(|c| c.0 == name).map(Field::Color)),
                },
            };
            names.iter().filter_map(field).map(|field| self.row(field)).collect()
        };
        match page {
            0 => named(GENERAL),
            1 => named(LAYOUT),
            2 => named(APPEARANCE),
            KEYS => {
                let mut rows = named(ACTIVATION);
                for (index, title) in SECTIONS.into_iter().enumerate() {
                    rows.push(self.row(Field::Heading(title)));
                    let bindings = Action::all().iter().enumerate().filter(|(_, info)| section(info.action) == index);
                    rows.extend(bindings.map(|(i, _)| self.row(Field::Binding(i))));
                }
                let filter = self.text(self.edits[0]).trim().to_lowercase();
                let found = |row: &Row| row.label.contains(&filter) || matches!(&row.value, Value::Keys { text, .. } if text.contains(&filter));
                // From the end, so that a heading stays only while something under it does.
                let mut kept: Vec<Row> = Vec::new();
                for row in rows.into_iter().rev() {
                    let heading = |row: &Row| matches!(row.field, Field::Heading(_));
                    if if heading(&row) { kept.last().is_some_and(|below| !heading(below)) } else { found(&row) } {
                        kept.push(row);
                    }
                }
                kept.reverse();
                kept
            }
            _ => Vec::new(),
        }
    }

    /// Brings what is shown up to date with the draft.
    fn refresh(&self) {
        let page = VIEW.with_borrow(|view| view.page);
        let rows = self.rows(page);
        VIEW.with_borrow_mut(|view| {
            view.rows = rows;
            view.cursor = view.cursor.filter(|&c| c < view.rows.len());
            view.scroll = view.scroll.min(view.rows.len().saturating_sub(view.visible()));
            view.clock.tick(); // the page marker or the highlight may have somewhere to go
        });
        self.place_edits();
        for (edit, on) in self.edits.iter().zip([KEYS, EXCLUSIONS, EXCLUSIONS]) {
            unsafe { ShowWindow(*edit, if page == on { SW_SHOW } else { SW_HIDE }) };
        }
        unsafe { InvalidateRect(self.hwnd, null(), 0) };
    }

    fn status(&self, text: &str) {
        VIEW.with_borrow_mut(|view| view.status = text.to_string());
    }

    /// Other actions that use the same keys in the same mode as this one.
    fn conflicts(&self, index: usize) -> Vec<String> {
        let normalized = |b: &Keybinding| (b.keys.iter().map(|&k| keys::normalize(k)).collect::<BTreeSet<_>>(), b.is_direct_mode);
        let Some(mine) = self.draft.keybindings[index].1.as_ref().map(normalized) else { return Vec::new() };
        let others = self.draft.keybindings.iter().enumerate().filter(|(i, (_, b))| *i != index && b.as_ref().map(normalized).as_ref() == Some(&mine));
        others.map(|(_, (action, _))| action.label().to_lowercase()).collect()
    }

    /// Writes settings.json and the autostart entry. Tests must never touch the user's real ones.
    fn persist(&self) -> bool {
        if cfg!(test) {
            return true;
        }
        if self.draft != self.saved && self.draft.save().is_err() {
            return false;
        }
        if self.autostart != self.saved_autostart {
            window::set_autostart(self.autostart);
        }
        true
    }

    /// Saves what changed since the last time; `Some` with the settings to put into effect.
    fn apply(&mut self) -> Option<Settings> {
        let lines = |text: String| text.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
        self.draft.process_ignore_list = lines(self.text(self.edits[1]));
        self.draft.class_ignore_list = lines(self.text(self.edits[2]));
        if self.draft == self.saved && self.autostart == self.saved_autostart {
            return None;
        }
        if !self.persist() {
            self.status("couldn't save settings.json");
            return None;
        }
        (self.saved, self.saved_autostart) = (self.draft.clone(), self.autostart);
        self.status("saved");
        Some(self.draft.clone())
    }

    fn pick_color(&mut self, color: usize) {
        // COLORREF is 0x00BBGGRR.
        let swap = |c: u32| (c & 0xFF) << 16 | c & 0xFF00 | c >> 16;
        let mut choice: CHOOSECOLORW = unsafe { std::mem::zeroed() };
        choice.lStructSize = size_of::<CHOOSECOLORW>() as u32;
        choice.hwndOwner = self.hwnd;
        choice.rgbResult = swap(*COLORS[color].2(&mut self.draft));
        choice.lpCustColors = self.custom_colors.as_mut_ptr();
        choice.Flags = CC_FULLOPEN | CC_RGBINIT;
        if unsafe { ChooseColorW(&mut choice) } != 0 {
            *COLORS[color].2(&mut self.draft) = swap(choice.rgbResult);
        }
    }

    /// The eyedropper: the next click, wherever it lands, picks that window for an ignore list (0: by
    /// its process, 1: by its window class). A window over every display that is as good as
    /// invisible takes the click, so that it does nothing else.
    fn pick(&mut self, list: usize) {
        let class_name = wide("TilerPicker");
        unsafe {
            let mut class: WNDCLASSW = std::mem::zeroed();
            class.lpfnWndProc = Some(picker_proc);
            class.lpszClassName = class_name.as_ptr();
            class.hCursor = LoadCursorW(null_mut(), IDC_CROSS);
            RegisterClassW(&class); // once is enough; again, it fails
            let [x, y, width, height] = [SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN].map(|metric| GetSystemMetrics(metric));
            let picker = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW, class_name.as_ptr(), null(), WS_POPUP, x, y, width, height, self.hwnd, null_mut(), null_mut(), null());
            SetLayeredWindowAttributes(picker, 0, 1, LWA_ALPHA);
            VIEW.with_borrow_mut(|view| view.picking = Some(list));
            ShowWindow(picker, SW_SHOW);
            SetForegroundWindow(picker);
        }
        self.status("click the window you want to exclude. right-click or press any key to cancel");
    }

    /// The eyedropper is back, with a window or without: its process or its window class goes onto the list.
    pub(super) fn picked(&mut self, list: usize, hwnd: isize) {
        let name = if list == 0 { window::process_name(hwnd) } else { window::class_name(hwnd) };
        // Nothing where there was no window or no telling whose it is, and never tiler itself.
        if hwnd == 0 || name.is_empty() || window::is_own(hwnd) {
            return self.status("nothing was picked");
        }
        let edit = self.edits[1 + list.min(1)];
        let text = self.text(edit);
        if !text.lines().any(|line| line.trim().eq_ignore_ascii_case(&name)) {
            let lines = format!("{}{}{name}", text.trim_end(), if text.trim().is_empty() { "" } else { "\r\n" });
            unsafe { SetWindowTextW(edit, wide(&lines).as_ptr()) };
        }
    }

    /// Changes what a row edits: `step` is -1 or 1 for the arrows and 0 for the row's main action.
    fn change(&mut self, field: Field, step: isize) {
        // The next (or previous) of `count` choices; the main action moves on like the right arrow.
        let turn = |index: usize, count: usize| (index + count).saturating_add_signed(if step < 0 { -1 } else { 1 }) % count;
        match field {
            Field::Flag(i) => {
                let flag = FLAGS[i].2(&mut self.draft);
                *flag = !*flag;
            }
            Field::Autostart => self.autostart = !self.autostart,
            Field::Number(i) => {
                let (_, _, number, min, max) = NUMBERS[i];
                let value = number(&mut self.draft);
                *value = (*value + step as i32).clamp(min, max);
            }
            Field::Policy => self.draft.layout_policy = POLICIES[turn(POLICIES.iter().position(|p| p.0 == self.draft.layout_policy).unwrap_or(0), POLICIES.len())].0,
            Field::Grouping => self.draft.group_mode = GROUPINGS[turn(GROUPINGS.iter().position(|g| g.0 == self.draft.group_mode).unwrap_or(0), GROUPINGS.len())].0,
            Field::Look => self.draft.panel_theme = LOOKS[turn(LOOKS.iter().position(|l| l.0 == self.draft.panel_theme).unwrap_or(0), LOOKS.len())].0,
            Field::Corners => self.draft.outline_corners = CORNERS[turn(CORNERS.iter().position(|c| c.0 == self.draft.outline_corners).unwrap_or(0), CORNERS.len())].0,
            Field::Color(color) if step == 0 => self.pick_color(color),
            Field::Binding(_) | Field::Activation if step == 0 => {
                keys::capture_keys(true);
                VIEW.with_borrow_mut(|view| view.capturing = Some(field));
            }
            _ => {}
        }
    }

    /// Handles a `UiEvent::Config`: one of the `EV_` events and its page or row.
    pub fn on_event(&mut self, event: usize, argument: u32) -> ConfigOutcome {
        // A greyed-out row takes no input.
        let field = VIEW.with_borrow_mut(|view| {
            view.notice = false;
            view.rows.get(argument as usize).filter(|row| row.enabled).map(|row| row.field)
        });
        match (event, field) {
            (EV_NAV, _) => VIEW.with_borrow_mut(|view| {
                let page = (argument as usize).min(PAGES.len() - 1);
                if page != view.page {
                    // The page comes in from the side of the list it was chosen on.
                    (view.shift, view.fade) = (if page > view.page { PAGE_SLIDE } else { -PAGE_SLIDE }, 0.0);
                }
                (view.page, view.cursor, view.scroll) = (page, None, 0);
                view.status = if view.page == EXCLUSIONS { "windows listed here are never tiled. one per line, regular expressions work" } else { IDLE }.into();
            }),
            (EV_PRIMARY, Some(field)) => self.change(field, 0),
            (EV_BACK, Some(field)) => self.change(field, -1),
            (EV_ON, Some(field)) => self.change(field, 1),
            (EV_CLEAR, Some(Field::Binding(action))) => self.draft.keybindings[action].1 = None,
            (EV_CLEAR, Some(Field::Activation)) => self.draft.activation_hotkey = None,
            (EV_DIRECT, Some(Field::Binding(action))) => {
                if let Some(binding) = &mut self.draft.keybindings[action].1 {
                    binding.is_direct_mode = !binding.is_direct_mode;
                }
            }
            (EV_PICK, _) => self.pick(argument as usize),
            (EV_PICKED, _) => {
                let hwnd = VIEW.with_borrow_mut(|view| std::mem::take(&mut view.picked));
                self.picked(argument as usize, hwnd);
            }
            (EV_RESET, _) => {
                let question = wide("Reset all settings and keybindings to their defaults?");
                if unsafe { MessageBoxW(self.hwnd, question.as_ptr(), wide("tiler").as_ptr(), MB_OKCANCEL | MB_ICONQUESTION) } == IDOK {
                    self.draft = Settings::default();
                    self.show_lists();
                }
            }
            (EV_CLOSE, _) => {
                return match self.apply() {
                    Some(settings) => ConfigOutcome::Saved { settings, close: true },
                    None => ConfigOutcome::Close,
                };
            }
            _ => {} // the search box or a list changed, or the row is gone
        }
        let outcome = self.apply().map_or(ConfigOutcome::Nothing, |settings| ConfigOutcome::Saved { settings, close: false });
        self.refresh();
        outcome
    }

    /// The key combination asked for with the main action of a keybinding or of the activation hotkey arrived.
    pub fn on_captured(&mut self, keys: BTreeSet<Key>) -> ConfigOutcome {
        let mut note = None;
        match VIEW.with_borrow_mut(|view| view.capturing.take()) {
            Some(Field::Binding(action)) if action < self.draft.keybindings.len() => {
                let is_direct_mode = self.draft.keybindings[action].1.as_ref().is_some_and(|b| b.is_direct_mode);
                self.draft.keybindings[action].1 = Some(Keybinding { keys, is_direct_mode });
                let conflicts = self.conflicts(action);
                note = (!conflicts.is_empty()).then(|| format!("saved, but these use the same keys: {}", conflicts.join(", ")));
            }
            Some(Field::Activation) => {
                // Either side will do for a modifier.
                let keys: BTreeSet<Key> = keys.into_iter().map(keys::normalize).collect();
                if settings::is_activation(&keys) {
                    self.draft.activation_hotkey = Some(keys);
                } else {
                    note = Some("not changed. use ctrl, alt, shift or win, plus at most one other key".to_string());
                }
            }
            _ => return ConfigOutcome::Nothing,
        }
        let outcome = self.apply().map_or(ConfigOutcome::Nothing, |settings| ConfigOutcome::Saved { settings, close: false });
        if let Some(note) = note {
            self.status(&note);
            VIEW.with_borrow_mut(|view| view.notice = true);
        }
        self.refresh();
        outcome
    }

    /// How many rows the current page has (after searching).
    #[cfg(test)]
    pub(super) fn row_count(&self) -> usize {
        VIEW.with_borrow(|view| view.rows.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The foot of the window has room for two lines of about fifty characters.
    #[test]
    fn help_fits_its_place() {
        let texts = HELP.iter().map(|help| help.1).chain(POLICY_HELP).chain([KEYS_HELP, IDLE]);
        assert_eq!(None, texts.filter(|text| text.chars().count() > 96).max_by_key(|text| text.len()));
        // And every row that is listed has one.
        for name in GENERAL.iter().chain(LAYOUT).chain(APPEARANCE).chain(ACTIVATION).filter(|name| **name != "Policy" && !name.starts_with('#')) {
            assert!(HELP.iter().any(|help| help.0 == *name), "{name}");
        }
        // What depends on another setting is listed under one: not first on its page, nor right under a heading.
        for (name, _) in DEPENDS {
            let follows = |page: &&[&str]| page.windows(2).any(|pair| pair[1] == *name && !pair[0].starts_with('#'));
            assert!([GENERAL, LAYOUT, APPEARANCE].iter().any(follows), "{name}");
        }
    }

    /// The arrow keys go from setting to setting: past the headings, and no further than the last one.
    #[test]
    fn the_cursor_passes_over_headings() {
        let row = |field| Row { field, label: String::new(), value: Value::None, help: "", nested: false, enabled: true };
        let rows = vec![row(Field::Heading("a")), row(Field::Autostart), row(Field::Heading("b")), row(Field::Look), row(Field::Heading("c"))];
        let mut view = View { rows, ..View::default() };
        let mut press = |by| {
            view.move_cursor(by);
            view.cursor
        };
        assert_eq!([Some(1), Some(3), Some(3), Some(1), Some(1)], [press(1), press(1), press(1), press(-1), press(-1)]);
    }
}
