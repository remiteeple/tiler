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
use windows_sys::Win32::UI::Controls::Dialogs::{ChooseColorW, ChooseFontW, CC_FULLOPEN, CC_RGBINIT, CF_INITTOLOGFONTSTRUCT, CF_NOVERTFONTS, CF_SCREENFONTS, CHOOSECOLORW, CHOOSEFONTW};
use windows_sys::Win32::UI::Controls::{SetWindowTheme, EM_SETCUEBANNER};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::overlay::{bar_face, Canvas, OPAQUE};
use super::window::{self, wide};
use super::{post, Msg};
use crate::keys::{self, Action, Key};
use crate::layout::{self, GROUPINGS, LAYOUTS};
use crate::segments::{Place, Segments, Wide, MOST_COLUMNS, MOST_ROWS};
use crate::settings::{self, Keybinding, Settings, COLORS, FLAGS, NUMBERS};
// The greys of the palette read the same as COLORREFs, which is how the edit controls take them.
use crate::theme::ink::{accent, BG, DIM, HOVER, MUTED, PANEL, RULE, TEXT};
use crate::theme::{self, Theme, CORNERS, LOOKS};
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
/// A button of the editor: 0 leaves it, 1 puts back what was there, 2 takes what was typed.
pub(super) const EV_EDIT: usize = 13;
/// The path below the editor: show the file.
const EV_FILE: usize = 14;
/// The window came to the front: what is on the clipboard may be something else by now.
const EV_LOOK: usize = 15;
/// The picture of the segments was used: a place was chosen in it, or the segments were given another shape there.
pub(super) const EV_SEGMENTS: usize = 16;

const ID_SEARCH: usize = 1;
const ID_PROCESSES: usize = 2;
const ID_CLASSES: usize = 3;
const ID_SOURCE: usize = 4;
/// Never shown: text goes to the clipboard and comes from it by way of this one.
const ID_CODE: usize = 5;

pub(super) const CLASS_NAME: &str = "TilerSettings";
const PAGES: [&str; 7] = ["general", "layout", "segmentation", "appearance", "keys", "exclusions", "sharing"];
pub(super) const LAYOUTS_PAGE: usize = 1;
pub(super) const SEGMENTS: usize = 2;
/// Appearance, which the theme is part of.
pub(super) const THEME: usize = 3;
pub(super) const KEYS: usize = 4;
pub(super) const EXCLUSIONS: usize = 5;
pub(super) const SHARING: usize = 6;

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
/// The box of the editor, which takes the place of the rows; below it, a line for the path of the file.
const EDITOR_TOP: i32 = TOP + ROW + 8;
const EDITOR_BOTTOM: i32 = FOOT - ROW - 2;

/// What is on each page: headings ("# ...") and under them the settings, by JSON name where there is one.
const GENERAL: &[&str] = &["# startup", "Autostart", "ShowStartupWindow", "NotifyVirtualDesktopServiceIncompatibility", "# commands", "ShowContextHints", "SoundOnFailure", "# mouse", "ModifierMoveWindow", "ModifierMoveWindowAutoFocus", "# displays", "MultiMonitorSupport"];
const LAYOUT: &[&str] = &["# new windows", "Policy", "Rules", "LayoutFile", "NewLayout", "ResetLayout", "AutoSplitCount", "AutoFloatNewWindows", "FloatGames", "GroupSimilarWindows", "Grouping", "# tiles", "AllocateNewPanelSpace", "AutoCollapsePanels", "WindowPadding", "# dragging", "DelayReposition", "SplitDelay", "ShowAffectedWindows", "ShowTiles"];
/// The theme and what it is made of are here too: one page for how things look.
const APPEARANCE: &[&str] = &[
    "# theme", "Theme", "ThemeText", "ThemeFile", "NewTheme", "ResetTheme",
    "# colors", "SystemAccentColor", "OverrideAccentColor", "CustomAccentColor",
    "# tab bars", "PanelHeight", "ThemeFont", "ThemeColor0", "ThemeColor1", "ThemeColor2", "ThemeColor3", "ThemeColor4", "ThemeLength0", "ThemeLength1",
    "# outline", "ShowFocus", "ShowFocusDuringAction", "ThemeColor5", "ThemeColor6", "ThemeLength2", "OutlineCorners",
    "# motion", "AnimateWindowMovement",
];
/// What a new way of splitting the display up starts as, where there is none to be like.
fn usual_segments() -> Segments {
    Segments::grid(3, 1, Wide::None, 50)
}

/// What the picture of the segments takes of the segmentation page, above its rows.
const PICTURE: i32 = 196;
/// Settings the rows of the theme stand in for: they belong to the appearance page when a code is imported page by page.
const BEHIND_THE_THEME: &[&str] = &["PanelFontSize", "OutlineWidth", "OverrideOutlineColor", "OutlineColor"];
/// The keys page starts with these; the keybindings follow, by `SECTIONS`.
const ACTIVATION: &[&str] = &["# activation", "Activation", "ActivateOnCapsLock"];

type Allowed = fn(&Settings) -> bool;

/// Settings that only matter while another allows it. They are listed under that one, indented, and
/// greyed out while it rules them out.
const DEPENDS: &[(&str, Allowed)] = &[
    ("ModifierMoveWindowAutoFocus", |s| s.modifier_move_window),
    ("AutoSplitCount", |s| s.layout == "Classic" || layout::built_in(&s.layout).is_none()),
    ("Grouping", |s| s.group_similar_windows),
    ("SplitDelay", |s| s.delay_reposition),
    ("CustomAccentColor", |s| s.override_accent_color),
];

type Shade = fn(&mut Theme) -> &mut u32;
type Length = fn(&mut Theme) -> &mut i32;

/// The colours of a theme, as the theme page lists them: the first five under the tab bars, the rest under the outline.
const THEME_COLORS: [(&str, Shade); 7] = [
    ("tab bar background", |t| &mut t.bar_background),
    ("tab bar border", |t| &mut t.bar_border),
    ("tab text", |t| &mut t.tab_text),
    ("active tab", |t| &mut t.active_tab_background),
    ("active tab text", |t| &mut t.active_tab_text),
    ("outline of the focused window", |t| &mut t.focus_border),
    ("drop preview", |t| &mut t.preview_border),
];
/// Its lengths, in unscaled pixels: two of the tab bars, one of the outline.
const THEME_LENGTHS: [(&str, Length); 3] = [("tab bar corners (px)", |t| &mut t.bar_radius), ("tab bar border (px)", |t| &mut t.bar_border_width), ("outline thickness (px)", |t| &mut t.focus_border_width)];

/// The sections of the keybindings, in the order they are listed.
const SECTIONS: [&str; 9] = ["general", "focus", "windows", "panels", "resize", "desktops", "move to desktop", "displays", "move to display"];

/// The section (of `SECTIONS`) an action is listed in.
fn section(action: Action) -> usize {
    use Action::*;
    match action {
        ToggleManager | RefreshWorkspace | Cancel | ShowDesktop | NextSegmentation => 0,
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
    ("Autostart", "Start tiler automatically when you sign in."),
    ("MultiMonitorSupport", "Turn this off to tile only your main display."),
    ("ModifierMoveWindow", "Hold Alt and drag anywhere in a window to move it."),
    ("ModifierMoveWindowAutoFocus", "Also focus the window when you move it this way."),
    ("ShowContextHints", "After you press the hotkey, a popup lists the commands you can use."),
    ("ShowStartupWindow", "Shows a reminder of the hotkey each time tiler starts."),
    ("SoundOnFailure", "Plays a beep when a command can't be done."),
    ("NotifyVirtualDesktopServiceIncompatibility", "Some versions of the system don't let tiler switch virtual desktops."),
    ("AutoSplitCount", "Classic layout only. Once a panel has this many windows, the next one splits a window."),
    ("AllocateNewPanelSpace", "New panels start with an empty slot for the next window you open."),
    ("AutoCollapsePanels", "When a panel is down to one window, that window replaces the panel."),
    ("DelayReposition", "On a window: they swap. Held at its edge: goes beside. Shift: tabs, or tiles a floating window."),
    ("SplitDelay", "How long to hold a window at another's edge before it goes beside it. 0: at once."),
    ("AutoFloatNewWindows", "New windows float until you tile them: drag to a screen edge or press the float key."),
    ("FloatGames", "Games open floating, like dialogs. Press the float key if you want one tiled."),
    ("GroupSimilarWindows", "New windows open next to other windows from the same app."),
    ("Grouping", "Put them side by side in one panel, or as tabs in one tile."),
    ("WindowPadding", "How much space to leave between windows."),
    ("Theme", "Terminal looks like this window, System like the system itself. The rest are yours."),
    ("ThemeText", "Everything this theme sets, as text you can change."),
    ("ThemeFile", "Where this theme is kept. Click to show it in the file browser."),
    ("NewTheme", "Makes a theme of your own that starts as a copy of this one."),
    ("ResetTheme", "Puts a built-in theme back as it came, or deletes one of yours. It asks first."),
    ("Rules", "The rules this layout places new windows by, as text you can change."),
    ("LayoutFile", "Where this layout is kept. Click to show it in the file browser."),
    ("NewLayout", "Makes a layout of your own that starts as a copy of this one."),
    ("ResetLayout", "Puts a built-in layout back as it came, or deletes one of yours. It asks first."),
    ("Segmentation", "Fixed places that are there before their windows and stay, empty, when a window goes."),
    ("SegmentEven", "Gives every column the same width, and the places of a column the same height."),
    ("SegmentNew", "Adds a way to split the display up. The next segmentation key goes through them all."),
    ("SegmentRemove", "Takes this one off the list. It asks first."),
    ("Place", "Click a place in the picture, or go through them here. Drag one onto another to trade."),
    ("PlaceColumn", "How much of the display its column takes. You can also drag the line beside it."),
    ("PlaceRow", "How much of its column this place takes. You can also drag the line beside it."),
    ("PlaceAddColumn", "Halves its column and puts a new one after it. A display has up to six."),
    ("PlaceAddRow", "Halves this place and puts a new one after it. A column has up to four."),
    ("PlaceRemove", "Takes this place away. The one before it gets its room."),
    ("Export", "Copies a code that holds your settings, your theme and your layout."),
    ("Clipboard", "The code found on the clipboard. Copy one anywhere, then click here to look again."),
    ("Import", "Takes this much of the code in place of what you have. It asks first."),
    ("ThemeFont", "Click to choose the font of the tab titles and its size."),
    ("ThemeColor", "Click to pick a color."),
    ("ThemeLength", "In pixels, before the scaling of the display."),
    ("AnimateWindowMovement", "Windows, outlines and tabs slide into place instead of jumping."),
    ("ShowFocus", "Draws an outline around the window you're working in."),
    ("ShowFocusDuringAction", "Shows the outline from the hotkey until you pick a command."),
    ("ShowAffectedWindows", "Pause while dragging to see where the other windows will end up."),
    ("ShowTiles", "While you drag, shows every tile and every empty space."),
    ("PanelHeight", "Height of the tab strip above a panel. Set it to 0 to hide the tabs."),
    ("OutlineCorners", "Match the window copies each window's corners. A theme's border-radius overrides this."),
    ("SystemAccentColor", "It gets lightened where it would be too dark to read."),
    ("OverrideAccentColor", "Uses your color instead of the system accent color."),
    ("CustomAccentColor", "Click to pick a color."),
];

/// What each layout that is built in does, in the order of `LAYOUTS`.
const POLICY_HELP: [&str; 5] = [
    "Picks for you: columns on wide or large displays, otherwise a main window and a stack.",
    "New windows open beside the focused one. Full panels split.",
    "Fills the width with columns first, then adds rows inside them.",
    "Each new window takes half of the focused tile.",
    "One big main window, with the others stacked next to it.",
];
const OWN_LAYOUT_HELP: &str = "A layout of your own. Its rules are one row down.";
const KEYS_HELP: &str = "Enter sets new keys, Del clears them. Direct means it works without the hotkey.";
const IDLE: &str = "changes save automatically";
/// Where the edit controls sit (search, processes, window classes), from the top.
const EDIT_TOPS: [i32; 4] = [TOP + 5, TOP + ROW + 8, TOP + 2 * ROW + 176, EDITOR_TOP + 8];
/// How far the rows of a page travel when it is opened.
const PAGE_SLIDE: f64 = 14.0;

/// What the rows about a layout or a theme as a whole are about.
#[derive(Clone, Copy, PartialEq)]
enum Subject {
    Layout,
    Theme,
}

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
    Corners,
    Color(usize),
    Binding(usize),
    /// Which theme is in use, and what the one in use is made of (see `THEME_COLORS`, `THEME_LENGTHS`).
    Theme,
    ThemeFont,
    ThemeColor(usize),
    ThemeLength(usize),
    /// Of the layout or the theme in use: its text in the editor, its file, a copy of it to make
    /// one's own, and what was changed about it undone (or, if it is one's own, the whole of it).
    Edit(Subject),
    File(Subject),
    New(Subject),
    Reset(Subject),
    /// The sharing page: the settings as a code, the code that is on the clipboard, and that code
    /// taken in: all of it (0) or only the page before that number.
    Export,
    Clipboard,
    Import(usize),
    /// The segmentation page: which way of splitting the display up is in use, its places made
    /// alike, another way like it, and it taken off the list. Then the place of it that is chosen:
    /// which, the share its column has (0) and the share it has of its column (1), a column after
    /// it (0) or a place after it in its column (1), and it taken away.
    Segmentation,
    SegmentEven,
    SegmentNew,
    SegmentRemove,
    Place,
    PlaceShare(usize),
    PlaceAdd(usize),
    PlaceRemove,
}

enum Value {
    /// A heading has none.
    None,
    Toggle(bool),
    /// One of several, or a number: shown between arrows.
    Choice(String),
    /// Something a click does, said on a button.
    Button(String),
    /// A path, or something else that is long: a click on it goes there.
    Link(String),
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
    /// Clicked once, and waiting to be clicked again before it does what cannot be undone.
    armed: bool,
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
    /// A button of the editor (see `EV_EDIT`), and the path below it.
    Edit(usize),
    File,
    /// In the picture of the segments: a place (its column and its row), and the line after a
    /// column or after a row of it.
    Place(usize, usize),
    Line(usize, Option<usize>),
}

/// What the mouse holds in the picture of the segments.
#[derive(Clone, Copy, PartialEq)]
enum Grab {
    /// The line after this column, or after this row of it.
    Line(usize, Option<usize>),
    /// A place: where the mouse took hold of it, and whether it has been carried off yet.
    Place(usize, usize, (i32, i32), bool),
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
    /// The first row shown, where there are more than fit; how far the rows are scrolled as drawn
    /// now (unscaled pixels), which glides there; and what the wheel turned that was not yet a row.
    scroll: usize,
    scroll_y: f64,
    wheel: i32,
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
    /// The layout page or the appearance page shows its editor in place of its rows: what it is
    /// editing, and the file that is kept in.
    editing: bool,
    editor_title: String,
    editor_path: String,
    /// "Reset to defaults" was clicked once, and waits to be clicked again.
    reset_armed: bool,
    /// The segmentation page draws the display as it is split up, to be clicked and dragged: the
    /// size of the display and whether its columns are side by side; the way it is split up (while
    /// a line is dragged, as that makes it) and its places in the order windows are put into them;
    /// the place that is chosen; where the display is drawn; what the mouse holds; and what the
    /// mouse made of the segments, for the application to take.
    display: (i32, i32),
    sideways: bool,
    segments: Option<Segments>,
    places: Vec<Place>,
    selected: Option<(usize, usize)>,
    picture: RECT,
    grab: Option<Grab>,
    edited: Option<Segments>,
    /// Where things were painted last, topmost last.
    hits: Vec<(RECT, Hit)>,
}

thread_local! {
    static VIEW: RefCell<View> = RefCell::new(View::default());
}

impl View {
    /// The editor is open in place of the rows.
    fn editor(&self) -> bool {
        self.editing && (self.page == LAYOUTS_PAGE || self.page == THEME)
    }

    fn rows_top(&self) -> i32 {
        match self.page {
            KEYS => TOP + ROW + 12,
            SEGMENTS => TOP + PICTURE + 10,
            _ => TOP,
        }
    }

    fn visible(&self) -> usize {
        if self.editor() { 0 } else { ((FOOT - 6 - self.rows_top()) / ROW) as usize }
    }

    /// Where the highlight belongs: the top of the row under the cursor, if that row is in view.
    fn highlight_goal(&self) -> Option<f64> {
        let slot = self.cursor?.checked_sub(self.scroll).filter(|&slot| slot < self.visible())?;
        Some((self.rows_top() + ROW * slot as i32) as f64)
    }

    /// Moves marker, page, rows and highlight a step towards where they belong; true once they are there.
    fn step(&mut self, seconds: f64) -> bool {
        let (marker, highlight, scroll) = ((NAV_TOP + ROW * self.page as i32) as f64, self.highlight_goal(), (ROW * self.scroll as i32) as f64);
        self.marker_y = approach(self.marker_y, marker, seconds);
        self.scroll_y = approach(self.scroll_y, scroll, seconds);
        (self.shift, self.fade) = (approach(self.shift, 0.0, seconds), approach(self.fade, 255.0, seconds));
        // Appearing, the highlight starts where it belongs; from row to row it travels.
        if let Some(y) = highlight {
            self.highlight_y = if self.highlight_level == 0.0 { y } else { approach(self.highlight_y, y, seconds) };
        }
        let level = if highlight.is_some() { 255.0 } else { 0.0 };
        self.highlight_level = approach(self.highlight_level, level, seconds);
        self.marker_y == marker && self.scroll_y == scroll && self.shift == 0.0 && self.fade == 255.0 && self.highlight_level == level && highlight.is_none_or(|y| self.highlight_y == y)
    }

    fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)).map(|h| h.1)
    }

    /// The mouse moved while it holds something in the picture of the segments: a line goes along,
    /// a place is carried. False where it holds nothing.
    fn carry(&mut self, x: i32, y: i32) -> bool {
        let Some(grab) = self.grab else { return false };
        self.mouse = (x, y);
        match (grab, self.segments) {
            (Grab::Line(column, row), Some(mut segments)) => {
                // Where on the display the mouse is, along the way this line moves.
                let (size, along_x) = ((self.picture.right - self.picture.left).max(1) as f64 / self.display.0.max(1) as f64, row.is_none() == self.sideways);
                let at = if along_x { (x - self.picture.left) as f64 / size } else { (y - self.picture.top) as f64 / size };
                // The two it runs between, from where the one starts to where the other ends.
                let place = |column: usize, row: usize| self.places.iter().find(|place| (place.column, place.row) == (column, row)).map(|place| place.rect);
                let pair = match row {
                    None => place(column, 0).zip(place(column + 1, 0)),
                    Some(row) => place(column, row).zip(place(column, row + 1)),
                };
                if let Some((first, second)) = pair {
                    let (from, to) = if along_x { (first.left, second.right) } else { (first.top, second.bottom) };
                    segments.divide(column, row, (at - from as f64) / (to - from).max(1) as f64);
                    (self.segments, self.places) = (Some(segments), segments.preview(crate::geom::Rect::new(0, 0, self.display.0.max(1), self.display.1.max(1))));
                }
            }
            (Grab::Place(column, row, from, carried), _) => {
                // A few pixels are a click that was not quite still.
                let off = (x - from.0).abs().max((y - from.1).abs()) > 4;
                self.grab = Some(Grab::Place(column, row, from, carried || off));
            }
            _ => {}
        }
        true
    }

    /// The mouse let go of what it held in the picture. A line stays where it was taken to. A place
    /// that was carried onto another trades places with it; one that was only clicked is the chosen one.
    fn let_go(&mut self, x: i32, y: i32) {
        match self.grab.take() {
            Some(Grab::Line(..)) => self.edited = self.segments,
            Some(Grab::Place(column, row, _, false)) => self.selected = Some((column, row)),
            Some(Grab::Place(column, row, ..)) => {
                let under = |r: &RECT| (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y);
                let onto = self.hits.iter().find_map(|(r, hit)| match *hit {
                    Hit::Place(c, r2) if under(r) && (c, r2) != (column, row) => Some((c, r2)),
                    _ => None,
                });
                if let (Some(onto), Some(mut segments)) = (onto, self.segments) {
                    segments.trade((column, row), onto);
                    // It is still the chosen one, where it is now.
                    (self.edited, self.selected) = (Some(segments), Some(if onto.0 == column { onto } else { (onto.0, row) }));
                }
            }
            None => {}
        }
    }

    /// Puts the cursor on the row under the mouse: the one that is there once the rows have come to
    /// rest, so that the highlight stays with the mouse while they scroll.
    fn hover(&mut self) {
        let (x, y) = ((self.mouse.0 as f64 / self.scale) as i32, (self.mouse.1 as f64 / self.scale) as i32);
        let slot = (y - self.rows_top()).div_euclid(ROW);
        let row = self.scroll + slot.max(0) as usize;
        if (LEFT - 12..RIGHT + 12).contains(&x) && (0..self.visible() as i32).contains(&slot) && self.rows.get(row).is_some_and(|row| !matches!(row.field, Field::Heading(_))) {
            self.notice &= self.cursor == Some(row);
            self.cursor = Some(row);
        }
    }

    /// Moves the row cursor (keyboard) and keeps it in view. Headings are passed over.
    fn move_cursor(&mut self, by: isize) {
        if self.visible() == 0 {
            return; // the editor is open
        }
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

    // The highlight is one thing that moves from row to row, not a state of each row.
    if view.highlight_level > 0.0 {
        let y = view.highlight_y.round() as i32 + dy;
        canvas.rounded(rect(LEFT - 12, y + 1, RIGHT + 12, y + ROW - 1), s(5), 0, 0, (view.highlight_level as u32 * level / 255) << 24 | HOVER);
    }
    let (top, visible, character) = (view.rows_top() + dy, view.visible(), view.character.max(1));
    let (bottom, scrolled) = (top + ROW * visible as i32, view.scroll_y.round() as i32);
    for (index, row) in view.rows.iter().enumerate() {
        let y = top + ROW * index as i32 - scrolled;
        if y + ROW <= top || y >= bottom {
            continue;
        }
        if let Field::Heading(title) = row.field {
            // A section: its name, and a rule from there to the end of the row.
            canvas.text(regular, title, rect(LEFT, y, RIGHT, y + ROW), ink(MUTED), DT_VCENTER);
            let (start, middle) = (s(LEFT + 10) + title.chars().count() as i32 * character, s(y + ROW / 2));
            canvas.rounded(RECT { left: start, top: middle, right: s(RIGHT), bottom: middle + line }, 0, 0, 0, ink(RULE));
            continue;
        }
        hits.push((rect(LEFT - 12, y.max(top), RIGHT + 12, (y + ROW).min(bottom)), Hit::Row(index)));
        // What depends on the setting above it stands under it, greyed out while it cannot be changed.
        let (left, current) = (LEFT + if row.nested { 18 } else { 0 }, view.cursor == Some(index) && row.enabled);
        let tone = |color: u32| ink(if row.enabled { color } else { DIM });
        let value = rect(LEFT + 200, y, VALUE_END, y + ROW);
        // The label gets what its value leaves.
        let label_end = match &row.value {
            Value::None | Value::Toggle(_) => VALUE_END - 40,
            Value::Choice(text) | Value::Button(text) => VALUE_END - 40 - (text.chars().count() as f64 * character as f64 / scale) as i32,
            Value::Link(_) => left + (row.label.chars().count() as f64 * character as f64 / scale) as i32 + 4,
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
            Value::Button(label) => {
                let width = (label.chars().count() as f64 * character as f64 / scale) as i32 + 26;
                let chip = rect(VALUE_END - width, y + 4, VALUE_END, y + ROW - 4);
                canvas.rounded(chip, s(5), line, ink(if row.armed { accent() } else { RULE }), ink(if current { BG } else { PANEL }));
                canvas.text(regular, label, chip, if row.armed { ink(accent()) } else { tone(TEXT) }, DT_CENTER | DT_VCENTER);
            }
            Value::Link(text) => canvas.text(regular, text, RECT { left: s(label_end + 16), ..value }, tone(if current { TEXT } else { MUTED }), DT_RIGHT | DT_VCENTER | DT_PATH_ELLIPSIS),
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
        let thumb = rect(RIGHT + 18, top + track * scrolled / (ROW * count), RIGHT + 21, top + track * (scrolled + ROW * visible as i32) / (ROW * count));
        canvas.rounded(thumb, line, 0, 0, ink(DIM));
    }

    // Rows on their way into view or out of it are cut off where the list ends: what is above and
    // below the list is painted after them.
    for (from, to) in [(0, s(top)), (s(bottom), s(HEIGHT))] {
        canvas.rounded(RECT { left: s(NAV) + line, top: from, right: s(WIDTH), bottom: to }, 0, 0, 0, OPAQUE | BG);
    }

    // The frames around the edit controls.
    let frame = |canvas: &mut Canvas, r: RECT| canvas.rounded(r, s(6), line, ink(RULE), ink(PANEL));
    match view.page {
        LAYOUTS_PAGE | THEME if view.editing => {
            // The editor: the buttons that end it, what is being edited, the box, and where the text is kept.
            let (mut right, character) = (RIGHT + 12, view.character.max(1));
            for (which, label) in [(2, "apply"), (1, "discard"), (0, "back")] {
                let width = (label.len() as f64 * character as f64 / scale) as i32 + 26;
                let chip = rect(right - width, TOP + 3 + dy, right, TOP + ROW - 3 + dy);
                canvas.rounded(chip, s(5), line, ink(RULE), ink(if over(&chip) { HOVER } else { PANEL }));
                canvas.text(regular, label, chip, ink(if which == 2 { accent() } else { TEXT }), DT_CENTER | DT_VCENTER);
                hits.push((chip, Hit::Edit(which)));
                right -= width + 8;
            }
            canvas.text(bold, &view.editor_title, rect(LEFT, TOP + dy, right, TOP + ROW + dy), ink(TEXT), DT_VCENTER | DT_END_ELLIPSIS);
            frame(canvas, rect(LEFT - 12, EDITOR_TOP + dy, RIGHT + 12, EDITOR_BOTTOM + dy));
            let path = rect(LEFT - 12, EDITOR_BOTTOM + 2 + dy, RIGHT + 12, EDITOR_BOTTOM + ROW - 2 + dy);
            canvas.text(regular, &view.editor_path, RECT { left: s(LEFT), right: s(RIGHT), ..path }, lit_ink(&path, MUTED, TEXT), DT_VCENTER | DT_PATH_ELLIPSIS);
            hits.push((path, Hit::File));
        }
        SEGMENTS => {
            // The display, as large as fits above the rows, and the places it is split up into:
            // numbered in the order windows are put into them, and there to be clicked and dragged.
            frame(canvas, rect(LEFT - 12, TOP + dy, RIGHT + 12, TOP + PICTURE + dy));
            let (wide, high) = (view.display.0.max(1), view.display.1.max(1));
            let size = (s(RIGHT - LEFT) as f64 / wide as f64).min(s(PICTURE - 20) as f64 / high as f64);
            let (width, height) = ((wide as f64 * size) as i32, (high as f64 * size) as i32);
            let (left, top) = (s(LEFT) + (s(RIGHT - LEFT) - width) / 2, s(TOP + 10 + dy) + (s(PICTURE - 20) - height) / 2);
            let picture = RECT { left, top, right: left + width, bottom: top + height };
            let at = |along: i32| (along as f64 * size) as i32;
            let on = |r: &crate::geom::Rect| RECT { left: left + at(r.left), top: top + at(r.top), right: left + at(r.right), bottom: top + at(r.bottom) };
            let inset = |r: RECT, by: i32| RECT { left: r.left + by, top: r.top + by, right: r.right - by, bottom: r.bottom - by };
            let carried = match view.grab {
                Some(Grab::Place(column, row, from, true)) => Some((column, row, from)),
                _ => None,
            };
            for (order, place) in view.places.iter().enumerate() {
                let (whole, here) = (on(&place.rect), (place.column, place.row));
                let (chosen, moving) = (view.selected == Some(here), carried.is_some_and(|(column, row, _)| (column, row) == here));
                // What a carried place is over is where it would go; otherwise what the mouse is over can be taken.
                let lit = over(&whole) && !moving && (carried.is_some() || view.grab.is_none());
                let tile = inset(whole, s(3));
                canvas.rounded(tile, s(4), if chosen { 2 * line } else { line }, ink(if chosen || lit && carried.is_some() { accent() } else { RULE }), ink(if lit { HOVER } else { BG }));
                canvas.text(regular, &(order + 1).to_string(), tile, ink(if moving { DIM } else if chosen { accent() } else { MUTED }), DT_CENTER | DT_VCENTER);
                hits.push((whole, Hit::Place(place.column, place.row)));
            }
            // The lines between the columns and between the rows of a column, above the places they run between.
            let place = |column: usize, row: usize| view.places.iter().find(|place| (place.column, place.row) == (column, row)).map(|place| on(&place.rect));
            let grip = s(4);
            let columns = view.segments.map_or(Vec::new(), |segments| segments.columns().iter().map(|column| column.rows().len()).collect());
            for (column, &rows) in columns.iter().enumerate() {
                let mut lines: Vec<(RECT, Option<usize>)> = Vec::new();
                if let Some(r) = place(column, 0).filter(|_| column + 1 < columns.len()) {
                    lines.push((if view.sideways { RECT { left: r.right - grip, right: r.right + grip, top: picture.top, bottom: picture.bottom } } else { RECT { top: r.bottom - grip, bottom: r.bottom + grip, left: picture.left, right: picture.right } }, None));
                }
                for row in 0..rows.saturating_sub(1) {
                    if let Some(r) = place(column, row) {
                        lines.push((if view.sideways { RECT { top: r.bottom - grip, bottom: r.bottom + grip, ..r } } else { RECT { left: r.right - grip, right: r.right + grip, ..r } }, Some(row)));
                    }
                }
                for (r, row) in lines {
                    // Shown where the mouse can take it, and while it has.
                    if view.grab == Some(Grab::Line(column, row)) || view.grab.is_none() && over(&r) {
                        let along_x = row.is_none() == view.sideways;
                        canvas.rounded(if along_x { RECT { left: r.left + grip - line, right: r.left + grip + line, ..r } } else { RECT { top: r.top + grip - line, bottom: r.top + grip + line, ..r } }, line, 0, 0, ink(accent()));
                    }
                    hits.push((r, Hit::Line(column, row)));
                }
            }
            // A place that is carried goes with the mouse.
            if let Some((column, row, from)) = carried {
                if let Some(r) = place(column, row) {
                    let (r, by) = (inset(r, s(3)), (mouse.0 - from.0, mouse.1 - from.1));
                    canvas.rounded(RECT { left: r.left + by.0, top: r.top + by.1, right: r.right + by.0, bottom: r.bottom + by.1 }, s(4), 2 * line, ink(accent()), (level * 150 / 255) << 24 | HOVER);
                }
            }
            if view.places.is_empty() {
                canvas.text(regular, "not split up: tiles are made as windows come", picture, ink(DIM), DT_CENTER | DT_VCENTER);
            }
            view.picture = picture;
        }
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

    canvas.rounded(RECT { left: s(LEFT - 12), top: s(FOOT), right: s(RIGHT + 12), bottom: s(FOOT) + line }, 0, 0, 0, OPAQUE | RULE);
    let help = view.cursor.and_then(|c| view.rows.get(c)).map(|row| row.help).filter(|help| !help.is_empty() && !view.notice && !view.editor());
    canvas.text(regular, help.unwrap_or(&view.status), rect(LEFT, FOOT + 10, RIGHT - 150, HEIGHT - 6), OPAQUE | MUTED, DT_WORDBREAK);
    let reset = rect(RIGHT - 140, FOOT + 6, RIGHT + 12, FOOT + 28);
    let (label, color) = if view.reset_armed { ("click again", OPAQUE | accent()) } else { ("reset to defaults", lit(&reset, DIM, TEXT)) };
    canvas.text(regular, label, RECT { right: s(RIGHT), ..reset }, color, DT_RIGHT | DT_VCENTER);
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
        // What the mouse holds in the picture of the segments goes with it.
        WM_MOUSEMOVE if VIEW.with_borrow_mut(|view| view.carry(x, y)) => _ = InvalidateRect(hwnd, null(), 0),
        WM_MOUSEMOVE => {
            let changed = VIEW.with_borrow_mut(|view| {
                let before = view.hit(view.mouse.0, view.mouse.1);
                view.mouse = (x, y);
                let (now, cursor) = (view.hit(x, y), view.cursor);
                view.hover();
                before != now || cursor != view.cursor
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
        WM_LBUTTONDOWN => {
            SetFocus(hwnd);
            // A line or a place of the picture is taken hold of, wherever the mouse goes with it.
            let held = VIEW.with_borrow_mut(|view| {
                view.grab = match view.hit(x, y) {
                    Some(Hit::Line(column, row)) => Some(Grab::Line(column, row)),
                    Some(Hit::Place(column, row)) => Some(Grab::Place(column, row, (x, y), false)),
                    _ => None,
                };
                view.grab.is_some()
            });
            if held {
                SetCapture(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
        }
        WM_LBUTTONUP if VIEW.with_borrow(|view| view.grab.is_some()) => {
            VIEW.with_borrow_mut(|view| view.let_go(x, y));
            ReleaseCapture();
            event(EV_SEGMENTS, 0);
        }
        // Taken from us in the middle of it (0x0215: WM_CAPTURECHANGED): nothing is held, nothing changed.
        0x0215 => {
            if VIEW.with_borrow_mut(|view| view.grab.take().is_some()) {
                event(EV_SEGMENTS, 0);
            }
        }
        // A line shows which way it goes.
        WM_SETCURSOR if lparam & 0xFFFF == HTCLIENT as isize => {
            // (Asked before the move itself arrives: where the mouse is now, not where it was last seen.)
            let mut at = POINT { x: 0, y: 0 };
            GetCursorPos(&mut at);
            ScreenToClient(hwnd, &mut at);
            let line = VIEW.with_borrow(|view| match (view.grab, view.hit(at.x, at.y)) {
                (Some(Grab::Line(_, row)), _) | (None, Some(Hit::Line(_, row))) => Some(row.is_none() == view.sideways),
                _ => None,
            });
            match line {
                Some(along_x) => _ = SetCursor(LoadCursorW(null_mut(), if along_x { IDC_SIZEWE } else { IDC_SIZENS })),
                None => return DefWindowProcW(hwnd, msg, wparam, lparam),
            }
            return 1;
        }
        WM_LBUTTONUP => match VIEW.with_borrow(|view| view.hit(x, y)) {
            Some(Hit::Nav(page)) => event(EV_NAV, page),
            Some(Hit::Row(row)) => event(EV_PRIMARY, row),
            Some(Hit::Back(row)) => event(EV_BACK, row),
            Some(Hit::On(row)) => event(EV_ON, row),
            Some(Hit::Clear(row)) => event(EV_CLEAR, row),
            Some(Hit::Direct(row)) => event(EV_DIRECT, row),
            Some(Hit::Reset) => event(EV_RESET, 0),
            Some(Hit::Pick(list)) => event(EV_PICK, list),
            Some(Hit::Edit(which)) => event(EV_EDIT, which),
            Some(Hit::File) => event(EV_FILE, 0),
            Some(Hit::Place(..) | Hit::Line(..)) | None => {}
        },
        WM_MOUSEWHEEL => {
            VIEW.with_borrow_mut(|view| {
                // A notch of the wheel (120) is three rows. A touchpad sends it in small parts, which add up.
                view.wheel += (wparam >> 16) as i16 as i32;
                let rows = view.wheel / 40;
                view.wheel -= rows * 40;
                let last = view.rows.len().saturating_sub(view.visible());
                view.scroll = view.scroll.saturating_add_signed(-rows as isize).min(last);
                view.hover();
            });
            redraw();
        }
        WM_KEYDOWN => {
            let (page, cursor) = VIEW.with_borrow(|view| (view.page, view.cursor));
            match (wparam as u16, cursor) {
                // Out of the editor first, then out of the window.
                (VK_ESCAPE, _) if VIEW.with_borrow(|view| view.editor()) => event(EV_EDIT, 0),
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
        WM_ACTIVATE => {
            if wparam & 0xFFFF != WA_INACTIVE as usize {
                event(EV_LOOK, 0);
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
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

#[derive(Clone, Copy, PartialEq)]
enum Armed {
    Row(Field),
    /// "Reset to defaults".
    Everything,
}

pub struct ConfigWindow {
    pub(super) hwnd: HWND,
    /// Search, processes, window classes, the source of the theme or the layout, and one for the clipboard.
    edits: [HWND; 5],
    /// The style sheet of the draft's theme, as it is stored.
    css: String,
    /// The rules of the draft's layout, as they are written.
    rules: String,
    /// The theme changed and the settings did not: the application has to be told all the same.
    theme_changed: bool,
    /// What was clicked once and has to be clicked again, because it cannot be undone.
    armed: Option<Armed>,
    /// What is on the clipboard, and the settings, style sheet and rules it holds if it is a code.
    code: String,
    shared: Option<(Settings, Option<String>, Option<String>)>,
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
            edit(LINES, LEFT, EDIT_TOPS[3], RIGHT - LEFT + 8, EDITOR_BOTTOM - EDITOR_TOP - 16, ID_SOURCE),
            edit(LINES, 0, 0, 10, 10, ID_CODE),
        ];
        // 0xC5: EM_SETLIMITTEXT. A code with a theme and a layout in it is longer than an edit control takes by default.
        unsafe { SendMessageW(edits[4], 0xC5, 0, 0) };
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
        let mut window = ConfigWindow { hwnd, edits, css: String::new(), rules: String::new(), theme_changed: false, armed: None, code: String::new(), shared: None, draft: Settings::default(), saved: Settings::default(), autostart, saved_autostart: autostart, custom_colors: [0xFFFFFF; 16] };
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
        self.read_css();
        self.read_rules();
        self.show_lists();
        // What is being typed in the editor is not taken away (0xB8: EM_GETMODIFY).
        if unsafe { SendMessageW(self.edits[3], 0xB8, 0, 0) } == 0 {
            self.show_source();
        }
        self.refresh();
    }

    /// Puts the draft's ignore lists into their edit controls.
    fn show_lists(&self) {
        for (edit, lines) in [(self.edits[1], &self.draft.process_ignore_list), (self.edits[2], &self.draft.class_ignore_list)] {
            unsafe { SetWindowTextW(edit, wide(&lines.join("\r\n")).as_ptr()) };
        }
    }

    fn text(&self, edit: HWND) -> String {
        let mut buf = vec![0u16; unsafe { GetWindowTextLengthW(edit) }.max(0) as usize + 1];
        let len = unsafe { GetWindowTextW(edit, buf.as_mut_ptr(), buf.len() as i32) };
        String::from_utf16_lossy(&buf[..len.max(0) as usize])
    }

    fn row(&self, field: Field) -> Row {
        let mut draft = self.draft.clone();
        let lower = |text: &str| text.to_lowercase();
        let button = |label: &str| Value::Button(label.to_string());
        // A button that undoes or replaces says so once it has been clicked, and does it when clicked again.
        let armed = self.armed == Some(Armed::Row(field));
        let sure = |label: &str| button(if armed { "click again" } else { label });
        let (name, label, value) = match field {
            Field::Heading(title) => ("", title.to_string(), Value::None),
            Field::Flag(i) => (FLAGS[i].0, lower(FLAGS[i].1), Value::Toggle(*FLAGS[i].2(&mut draft))),
            Field::Number(i) => (NUMBERS[i].0, lower(NUMBERS[i].1), Value::Choice(NUMBERS[i].2(&mut draft).to_string())),
            Field::Autostart => ("Autostart", "start tiler when you sign in".into(), Value::Toggle(self.autostart)),
            Field::Activation => {
                let text = draft.activation_hotkey.as_ref().map_or(String::new(), |keys| lower(&keys::keys_label(keys)));
                ("Activation", "activation hotkey".into(), Value::Keys { text, direct: false })
            }
            Field::Policy => ("Policy", "layout for new windows".into(), Value::Choice(lower(LAYOUTS.iter().find(|l| l.0 == draft.layout).map_or(draft.layout.as_str(), |l| l.1)))),
            Field::Grouping => ("Grouping", "show the group".into(), Value::Choice(lower(GROUPINGS.iter().find(|g| g.0 == draft.group_mode).map_or("", |g| g.2)))),
            Field::Theme => ("Theme", "theme".into(), Value::Choice(lower(&draft.theme))),
            Field::ThemeFont => {
                let theme = self.theme();
                let size = theme.font_size.unwrap_or(draft.panel_font_size);
                ("ThemeFont", "tab font".into(), button(&format!("{} {size}", lower(theme.font.as_deref().unwrap_or(bar_face(theme.mono))))))
            }
            Field::ThemeColor(i) => ("ThemeColor", THEME_COLORS[i].0.into(), Value::Color(*THEME_COLORS[i].1(&mut self.theme()))),
            Field::ThemeLength(i) => ("ThemeLength", THEME_LENGTHS[i].0.into(), Value::Choice(THEME_LENGTHS[i].1(&mut self.theme()).to_string())),
            Field::Corners => ("OutlineCorners", "outline corners".into(), Value::Choice(lower(CORNERS.iter().find(|c| c.0 == draft.outline_corners).map_or("", |c| c.2)))),
            Field::Color(i) => (COLORS[i].0, lower(COLORS[i].1), Value::Color(*COLORS[i].2(&mut draft))),
            Field::Binding(i) => {
                let binding = draft.keybindings[i].1.as_ref();
                let value = Value::Keys { text: binding.map_or(String::new(), |b| lower(&keys::keys_label(&b.keys))), direct: binding.is_some_and(|b| b.is_direct_mode) };
                ("", lower(&Action::all()[i].label), value)
            }
            Field::Edit(Subject::Layout) => ("Rules", "its rules".into(), button("edit")),
            Field::Edit(Subject::Theme) => ("ThemeText", "the theme as text".into(), button("edit")),
            Field::File(subject) => (if subject == Subject::Layout { "LayoutFile" } else { "ThemeFile" }, "its file".into(), Value::Link(self.file(subject).display().to_string())),
            Field::New(Subject::Layout) => ("NewLayout", "a layout of your own from it".into(), button("new")),
            Field::New(Subject::Theme) => ("NewTheme", "a theme of your own from it".into(), button("new")),
            Field::Reset(subject) => {
                let (name, what) = if subject == Subject::Layout { ("ResetLayout", "layout") } else { ("ResetTheme", "theme") };
                let own = self.own(subject);
                (name, if own { format!("delete this {what}") } else { format!("undo your changes to this {what}") }, sure(if own { "delete" } else { "reset" }))
            }
            Field::Export => ("Export", "your settings as a code".into(), button("copy")),
            Field::Clipboard => {
                let found = self.shared.as_ref().map(|_| format!("{}\u{2026}", &self.code[..self.code.len().min(22)]));
                ("Clipboard", "code on the clipboard".into(), Value::Link(found.unwrap_or("none found".into())))
            }
            Field::Segmentation => ("Segmentation", "split the display up".into(), Value::Choice(draft.segments().map_or("not at all".into(), |segments| segments.label()))),
            Field::SegmentEven => ("SegmentEven", "every place the same size".into(), button("even")),
            Field::SegmentNew => ("SegmentNew", "another way to split it up".into(), button("new")),
            Field::SegmentRemove => ("SegmentRemove", "remove this one".into(), sure("remove")),
            Field::Place => {
                let places = self.places();
                let at = self.chosen().and_then(|(_, column, row)| places.iter().position(|place| (place.column, place.row) == (column, row)));
                ("Place", "place".into(), Value::Choice(at.map_or("none".into(), |at| format!("{} of {}", at + 1, places.len()))))
            }
            Field::PlaceShare(part) => {
                let share = self.chosen().map_or(0, |(segments, column, row)| segments.share(column, (part == 1).then_some(row)));
                (["PlaceColumn", "PlaceRow"][part.min(1)], ["its column's share of the display", "its share of its column"][part.min(1)].into(), Value::Choice(format!("{share}%")))
            }
            Field::PlaceAdd(part) => (["PlaceAddColumn", "PlaceAddRow"][part.min(1)], ["a column after it", "a place after it in its column"][part.min(1)].into(), button("add")),
            Field::PlaceRemove => ("PlaceRemove", "remove this place".into(), button("remove")),
            Field::Import(0) => ("Import", "everything in it".into(), sure("import")),
            Field::Import(part) => ("Import", format!("only {}", PAGES[(part - 1).min(PAGES.len() - 1)]), sure("import")),
        };
        let help = match field {
            Field::Policy => LAYOUTS.iter().position(|l| l.0 == draft.layout).map_or(OWN_LAYOUT_HELP, |i| POLICY_HELP[i]),
            Field::Binding(_) => KEYS_HELP,
            _ => HELP.iter().find(|h| h.0 == name).map_or("", |h| h.1),
        };
        let depends = DEPENDS.iter().find(|depends| depends.0 == name);
        let mut row = Row { field, label, value, help, nested: depends.is_some(), enabled: depends.is_none_or(|depends| depends.1(&draft)), armed };
        // What is about the layout, the theme or the code as a whole stands under the row that names it.
        match field {
            Field::Edit(_) | Field::File(_) | Field::New(_) => row.nested = true,
            // Nothing to undo about what is as it came, and nothing to import where no code is.
            Field::Reset(subject) => (row.nested, row.enabled) = (true, self.changed(subject)),
            Field::Import(_) => (row.nested, row.enabled) = (true, self.shared.is_some()),
            // What is done to a way of splitting the display up needs one in use, and what is done to
            // a place of it needs the place: more than one of what is to be shared out or taken away,
            // and room for what is to be added.
            Field::SegmentEven => (row.nested, row.enabled) = (true, self.draft.segments().is_some()),
            Field::SegmentNew => (row.nested, row.enabled) = (true, self.draft.segmentations.len() < settings::MOST_SEGMENTATIONS),
            Field::SegmentRemove => (row.nested, row.enabled) = (true, self.draft.segments().is_some()),
            Field::Place => row.enabled = self.draft.segments().is_some(),
            Field::PlaceShare(part) | Field::PlaceAdd(part) => {
                let counts = self.chosen().map(|(segments, column, _)| (segments.columns().len(), segments.columns()[column].rows().len()));
                let count = counts.map(|(columns, rows)| if part == 0 { columns } else { rows });
                let most = if part == 0 { MOST_COLUMNS } else { MOST_ROWS };
                (row.nested, row.enabled) = (true, count.is_some_and(|count| if matches!(field, Field::PlaceAdd(_)) { count < most } else { count > 1 }));
            }
            Field::PlaceRemove => (row.nested, row.enabled) = (true, self.chosen().is_some_and(|_| self.places().len() > 1)),
            _ => {}
        }
        row
    }

    /// The rows of a page; those of the keys page are narrowed down by the search box.
    fn rows(&self, page: usize) -> Vec<Row> {
        let named = |names: &[&'static str]| -> Vec<Row> {
            let field = |name: &&'static str| match *name {
                "Autostart" => Some(Field::Autostart),
                "Activation" => Some(Field::Activation),
                "Policy" => Some(Field::Policy),
                "Grouping" => Some(Field::Grouping),
                "OutlineCorners" => Some(Field::Corners),
                "Theme" => Some(Field::Theme),
                "ThemeFont" => Some(Field::ThemeFont),
                "Rules" => Some(Field::Edit(Subject::Layout)),
                "LayoutFile" => Some(Field::File(Subject::Layout)),
                "NewLayout" => Some(Field::New(Subject::Layout)),
                "ResetLayout" => Some(Field::Reset(Subject::Layout)),
                "ThemeText" => Some(Field::Edit(Subject::Theme)),
                "ThemeFile" => Some(Field::File(Subject::Theme)),
                "NewTheme" => Some(Field::New(Subject::Theme)),
                "ResetTheme" => Some(Field::Reset(Subject::Theme)),
                name => match name.strip_prefix("# ") {
                    Some(title) => Some(Field::Heading(title)),
                    None => (name.strip_prefix("ThemeColor").and_then(|i| i.parse().ok()).filter(|&i| i < THEME_COLORS.len()).map(Field::ThemeColor))
                        .or_else(|| name.strip_prefix("ThemeLength").and_then(|i| i.parse().ok()).filter(|&i| i < THEME_LENGTHS.len()).map(Field::ThemeLength))
                        .or_else(|| FLAGS.iter().position(|f| f.0 == name).map(Field::Flag))
                        .or_else(|| NUMBERS.iter().position(|n| n.0 == name).map(Field::Number))
                        .or_else(|| COLORS.iter().position(|c| c.0 == name).map(Field::Color)),
                },
            };
            names.iter().filter_map(field).map(|field| self.row(field)).collect()
        };
        match page {
            0 => named(GENERAL),
            LAYOUTS_PAGE => named(LAYOUT),
            THEME => named(APPEARANCE),
            SEGMENTS => {
                let fields = [Field::Segmentation, Field::SegmentEven, Field::SegmentNew, Field::SegmentRemove, Field::Place, Field::PlaceShare(0), Field::PlaceShare(1), Field::PlaceAdd(0), Field::PlaceAdd(1), Field::PlaceRemove];
                fields.into_iter().map(|field| self.row(field)).collect()
            }
            SHARING => {
                let fields = [Field::Heading("export"), Field::Export, Field::Heading("import"), Field::Clipboard].into_iter().chain((0..PAGES.len()).map(Field::Import));
                fields.map(|field| self.row(field)).collect()
            }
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
        let (page, editor) = VIEW.with_borrow(|view| (view.page, view.editor()));
        let subject = Self::subject(page);
        // The segments as they are drawn, for the main display as it is. One of their places is the
        // chosen one: the first to take a window, until another is clicked. (Not while the mouse
        // holds something there: what it holds is what is drawn.)
        let (display, places) = (Self::display(), if page == SEGMENTS { self.places() } else { Vec::new() });
        VIEW.with_borrow_mut(|view| {
            (view.display, view.sideways) = (display, display.0 >= display.1);
            if view.grab.is_none() {
                let there = |at: &(usize, usize)| places.iter().any(|place| (place.column, place.row) == *at);
                view.selected = view.selected.filter(there).or(places.first().map(|place| (place.column, place.row)));
                (view.segments, view.places) = (self.draft.segments().filter(|_| page == SEGMENTS), places);
            }
        });
        let (rows, title, path) = (self.rows(page), self.editor_title(subject), self.file(subject).display().to_string());
        VIEW.with_borrow_mut(|view| {
            (view.editor_title, view.editor_path, view.reset_armed) = (title, path, self.armed == Some(Armed::Everything));
            view.rows = rows;
            view.cursor = view.cursor.filter(|&c| c < view.rows.len());
            view.scroll = view.scroll.min(view.rows.len().saturating_sub(view.visible()));
            view.clock.tick(); // the page marker or the highlight may have somewhere to go
        });
        self.place_edits();
        for (edit, shown) in self.edits.iter().zip([page == KEYS, page == EXCLUSIONS, page == EXCLUSIONS, editor]) {
            unsafe { ShowWindow(*edit, if shown { SW_SHOW } else { SW_HIDE }) };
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

    /// Asks for a colour in place of `color`; none if the dialog is called off.
    fn pick_color(&mut self, color: u32) -> Option<u32> {
        // COLORREF is 0x00BBGGRR.
        let swap = |c: u32| (c & 0xFF) << 16 | c & 0xFF00 | c >> 16;
        let mut choice: CHOOSECOLORW = unsafe { std::mem::zeroed() };
        choice.lStructSize = size_of::<CHOOSECOLORW>() as u32;
        choice.hwndOwner = self.hwnd;
        choice.rgbResult = swap(color);
        choice.lpCustColors = self.custom_colors.as_mut_ptr();
        choice.Flags = CC_FULLOPEN | CC_RGBINIT;
        (unsafe { ChooseColorW(&mut choice) } != 0).then(|| swap(choice.rgbResult))
    }

    /// Asks for the font of the tab titles and its size, in the system's dialog.
    fn pick_font(&mut self) {
        let mut theme = self.theme();
        let dpi = unsafe {
            let dc = GetDC(self.hwnd);
            let dpi = GetDeviceCaps(dc, LOGPIXELSY as i32);
            ReleaseDC(self.hwnd, dc);
            dpi
        };
        let mut font: LOGFONTW = unsafe { std::mem::zeroed() };
        font.lfHeight = -(theme.font_size.unwrap_or(self.draft.panel_font_size) * dpi / 96);
        // 32 characters, the last of them the end of the name.
        for (to, from) in font.lfFaceName.iter_mut().take(31).zip(wide(theme.font.as_deref().unwrap_or(bar_face(theme.mono)))) {
            *to = from;
        }
        let mut choice: CHOOSEFONTW = unsafe { std::mem::zeroed() };
        choice.lStructSize = size_of::<CHOOSEFONTW>() as u32;
        choice.hwndOwner = self.hwnd;
        choice.lpLogFont = &mut font;
        choice.Flags = CF_SCREENFONTS | CF_INITTOLOGFONTSTRUCT | CF_NOVERTFONTS;
        if unsafe { ChooseFontW(&mut choice) } != 0 {
            let name = &font.lfFaceName;
            theme.font = Some(String::from_utf16_lossy(&name[..name.iter().position(|&c| c == 0).unwrap_or(name.len())]));
            // Tenths of a point to unscaled pixels.
            theme.font_size = Some((choice.iPointSize * 96 / 720).clamp(6, 64));
            self.store_theme(&theme);
        }
    }

    /// The theme of the draft before its style sheet is applied.
    fn base_theme(&self) -> Theme {
        Theme::from_settings(&self.draft, theme::accent_of(&self.draft, window::accent_color()), window::is_dark_mode(), window::has_rounded_corners(), window::text_scale())
    }

    /// The theme of the draft: what the rows of the theme page show and change.
    fn theme(&self) -> Theme {
        let mut theme = self.base_theme();
        theme.apply_css(&self.css);
        theme
    }

    /// Whether the draft's theme is one the user made, not one that is built in.
    fn own_theme(&self) -> bool {
        !LOOKS.iter().any(|look| look.1 == self.draft.theme)
    }

    /// Reads the style sheet of the draft's theme. Tests never look at the user's.
    fn read_css(&mut self) {
        if !cfg!(test) {
            self.css = std::fs::read_to_string(theme::path(&self.draft.theme)).unwrap_or_default();
        }
    }

    /// The work area of the main display, which the segments are drawn for.
    fn display() -> (i32, i32) {
        window::displays().iter().find(|display| display.primary).map_or((1920, 1080), |display| (display.work_area.width().max(1), display.work_area.height().max(1)))
    }

    /// The places of the way the display is split up, in the order windows are put into them.
    fn places(&self) -> Vec<Place> {
        let display = Self::display();
        self.draft.segments().map_or(Vec::new(), |segments| segments.preview(crate::geom::Rect::new(0, 0, display.0, display.1)))
    }

    /// The way the display is split up, and the place of it that is chosen in the picture.
    fn chosen(&self) -> Option<(Segments, usize, usize)> {
        let (segments, (column, row)) = (self.draft.segments()?, VIEW.with_borrow(|view| view.selected)?);
        (row < segments.columns().get(column)?.rows().len()).then_some((segments, column, row))
    }

    /// Changes the way of splitting the display up that is in use.
    fn segment(&mut self, change: impl FnOnce(&mut Segments)) {
        if let Some(segments) = self.draft.segmentations.get_mut((self.draft.segmentation as usize).wrapping_sub(1)) {
            change(segments);
        }
    }

    /// What the editor of a page edits: the theme on the appearance page, the layout elsewhere.
    fn subject(page: usize) -> Subject {
        if page == THEME { Subject::Theme } else { Subject::Layout }
    }

    /// Whether the layout or the theme of the draft is one the user made, not one that is built in.
    fn own(&self, subject: Subject) -> bool {
        match subject {
            Subject::Layout => layout::built_in(&self.draft.layout).is_none(),
            Subject::Theme => self.own_theme(),
        }
    }

    /// Whether there is something to undo: it is the user's own, or built in and not as it came.
    fn changed(&self, subject: Subject) -> bool {
        self.own(subject)
            || match subject {
                Subject::Layout => layout::built_in(&self.draft.layout).is_some_and(|built_in| built_in.trim() != self.rules.trim()),
                Subject::Theme => !self.css.is_empty(),
            }
    }

    /// Where it is kept, or would be once it is changed.
    fn file(&self, subject: Subject) -> std::path::PathBuf {
        match subject {
            Subject::Layout => layout::path(&self.draft.layout),
            Subject::Theme => theme::path(&self.draft.theme),
        }
    }

    fn editor_title(&self, subject: Subject) -> String {
        match subject {
            Subject::Layout => format!("rules of {}", LAYOUTS.iter().find(|l| l.0 == self.draft.layout).map_or(self.draft.layout.as_str(), |l| l.1).to_lowercase()),
            Subject::Theme => format!("the {} theme as text", self.draft.theme.to_lowercase()),
        }
    }

    /// Puts the rules of the layout, or the theme, all of it, into the editor: as they are stored,
    /// whatever was typed there.
    fn show_source(&self) {
        let text = if VIEW.with_borrow(|view| view.page) == LAYOUTS_PAGE { self.rules.clone() } else { self.theme().to_css(None) };
        unsafe { SetWindowTextW(self.edits[3], wide(&text.replace("\r\n", "\n").replace('\n', "\r\n")).as_ptr()) };
    }

    /// Takes what was typed in the editor as the layout or the theme (0xB8: EM_GETMODIFY); true if
    /// there was anything. Rules that cannot be read stay in the editor, and what is wrong with them
    /// is the error. A theme is read onto its base, so that what the text leaves out is as the base has it.
    fn apply_text(&mut self, subject: Subject) -> Result<bool, String> {
        if unsafe { SendMessageW(self.edits[3], 0xB8, 0, 0) } == 0 {
            return Ok(false);
        }
        let text = self.text(self.edits[3]).replace("\r\n", "\n");
        match subject {
            Subject::Layout => {
                layout::Rules::parse(&text, &Self::other_layout)?;
                self.store_rules(text);
            }
            Subject::Theme => {
                let mut theme = self.base_theme();
                theme.apply_css(&text);
                self.store_theme(&theme);
            }
        }
        Ok(true)
    }

    /// A layout or a theme of the user's own that starts as a copy of the one in use, under the
    /// first name that is free.
    fn copy_as_new(&mut self, subject: Subject) -> String {
        let (word, names) = if subject == Subject::Layout { ("layout", layout::names()) } else { ("theme", theme::names()) };
        let Some(name) = (1..100).map(|n| format!("{word} {n}")).find(|name| !names.contains(name)) else { return String::new() };
        match subject {
            Subject::Layout => {
                self.draft.layout = name.clone();
                self.store_rules(self.rules.clone());
            }
            Subject::Theme => {
                // All of it, said outright: the font and the colour of the bar too.
                let mut theme = self.theme();
                theme.font.get_or_insert_with(|| bar_face(theme.mono).to_string());
                theme.bar_backdrop = false;
                self.draft.theme = name.clone();
                self.store_theme(&theme);
            }
        }
        format!("made \"{name}\". to rename it, rename its file")
    }

    /// Undoes what was changed about a layout or a theme that is built in; deletes one of the user's own.
    fn undo(&mut self, subject: Subject) -> String {
        let (own, name) = (self.own(subject), if subject == Subject::Layout { self.draft.layout.clone() } else { self.draft.theme.clone() });
        Self::keep(self.file(subject), "");
        match subject {
            Subject::Layout => {
                if own {
                    self.draft.layout = LAYOUTS[0].0.to_string();
                }
                self.read_rules();
            }
            Subject::Theme => {
                if own {
                    self.draft.theme = LOOKS[0].1.to_string();
                }
                self.css.clear();
                self.read_css();
            }
        }
        self.theme_changed = true;
        if own { format!("deleted \"{name}\"") } else { format!("{} is as it came", name.to_lowercase()) }
    }

    /// The settings as a code, on the clipboard. What is the user's own goes along: the sheet of
    /// the theme, and rules that are not as built in.
    fn export(&mut self) -> String {
        self.read_css();
        if !cfg!(test) {
            self.read_rules();
        }
        let sheet = Some(self.css.as_str()).filter(|css| !css.is_empty());
        let rules = self.changed(Subject::Layout).then_some(self.rules.as_str());
        let code = self.draft.export(sheet, rules);
        unsafe {
            SetWindowTextW(self.edits[4], wide(&code).as_ptr());
            // Tests leave the clipboard alone. 0xB1: EM_SETSEL, here all of it.
            if !cfg!(test) {
                SendMessageW(self.edits[4], 0xB1, 0, -1);
                SendMessageW(self.edits[4], WM_COPY, 0, 0);
            }
        }
        self.look_at_clipboard();
        format!("copied a code of {} characters. paste it to someone, or import it in another tiler", code.len())
    }

    /// Reads the clipboard (by way of an edit control, which knows how) and what it holds, if that is a code.
    fn look_at_clipboard(&mut self) {
        if !cfg!(test) {
            unsafe {
                SetWindowTextW(self.edits[4], wide("").as_ptr());
                SendMessageW(self.edits[4], WM_PASTE, 0, 0);
            }
        }
        self.code = self.text(self.edits[4]).trim().to_string();
        self.shared = Settings::import(&self.code);
    }

    /// Takes the code on the clipboard in place of the settings: all of it, or what the page
    /// before `part` shows. A theme and a layout that come with it replace those of the same names.
    fn import(&mut self, part: usize) -> String {
        self.look_at_clipboard();
        let Some((mut from, sheet, rules)) = self.shared.clone() else { return "there is no tiler code on the clipboard any more".into() };
        let page = part.wrapping_sub(1);
        if part == 0 {
            self.draft = from.clone();
        } else {
            // What the page lists, and the settings its rows stand in for.
            let names: &[&str] = [GENERAL, LAYOUT, &[], APPEARANCE, ACTIVATION, &[]][page.min(5)];
            let listed = |name: &str| names.contains(&name) || page == THEME && BEHIND_THE_THEME.contains(&name);
            FLAGS.iter().filter(|flag| listed(flag.0)).for_each(|flag| *flag.2(&mut self.draft) = *flag.2(&mut from));
            NUMBERS.iter().filter(|number| listed(number.0)).for_each(|number| *number.2(&mut self.draft) = *number.2(&mut from));
            COLORS.iter().filter(|color| listed(color.0)).for_each(|color| *color.2(&mut self.draft) = *color.2(&mut from));
        }
        if part == 0 || page == LAYOUTS_PAGE {
            (self.draft.layout, self.draft.group_mode) = (from.layout.clone(), from.group_mode);
            // Rules that cannot be read are left behind: the layout is then as it is here.
            match rules.filter(|rules| layout::Rules::parse(rules, &Self::other_layout).is_ok()) {
                Some(rules) => self.store_rules(rules),
                None => {
                    if !self.own(Subject::Layout) {
                        Self::keep(layout::path(&self.draft.layout), "");
                    }
                    self.read_rules();
                }
            }
        }
        if part == 0 || page == THEME {
            (self.draft.theme, self.draft.outline_corners) = (from.theme.clone(), from.outline_corners);
            match sheet {
                Some(sheet) => {
                    Self::keep(theme::path(&self.draft.theme), &sheet);
                    self.css = sheet;
                }
                None if !self.own_theme() => {
                    Self::keep(theme::path(&self.draft.theme), "");
                    self.css.clear();
                }
                None => self.read_css(),
            }
        }
        if page == SEGMENTS {
            (self.draft.segmentations, self.draft.segmentation) = (from.segmentations.clone(), from.segmentation);
        }
        if part == 0 || page == KEYS {
            (self.draft.activation_hotkey, self.draft.keybindings) = (from.activation_hotkey.clone(), from.keybindings.clone());
        }
        if part == 0 || page == EXCLUSIONS {
            (self.draft.process_ignore_list, self.draft.class_ignore_list) = (from.process_ignore_list.clone(), from.class_ignore_list.clone());
            self.show_lists();
        }
        self.theme_changed = true;
        if part == 0 { "imported everything".into() } else { format!("imported the {} settings", PAGES[page.min(PAGES.len() - 1)]) }
    }

    /// The rules of another layout, for one that uses it. Tests never look at the user's.
    fn other_layout(name: &str) -> Option<String> {
        if cfg!(test) { layout::built_in(name).map(String::from) } else { layout::source(name) }
    }

    /// Reads the rules of the draft's layout. Tests never look at the user's.
    fn read_rules(&mut self) {
        let name = &self.draft.layout;
        self.rules = Self::other_layout(name).unwrap_or_default();
    }

    /// Writes a file of the user's (a theme, a layout), or removes it where there is nothing to keep. Not in tests.
    fn keep(path: std::path::PathBuf, text: &str) -> bool {
        let gone = |e: std::io::Error| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) };
        let kept = if cfg!(test) {
            Ok(())
        } else if text.is_empty() {
            std::fs::remove_file(&path).or_else(gone)
        } else {
            std::fs::create_dir_all(path.parent().unwrap_or(&path)).and_then(|_| std::fs::write(&path, text))
        };
        kept.is_ok()
    }

    /// Makes `rules` (which were read without fault) the rules of the draft's layout and stores them: a layout
    /// that is built in has a file only while it is not as built in.
    fn store_rules(&mut self, rules: String) {
        let as_built = layout::built_in(&self.draft.layout).is_some_and(|built_in| built_in.trim() == rules.trim());
        let stored = Self::keep(layout::path(&self.draft.layout), if as_built { "" } else { &rules });
        (self.rules, self.theme_changed) = (rules, true);
        self.status(if stored { "saved" } else { "couldn't save the layout" });
        self.show_source();
    }

    /// Makes `theme` the theme of the draft and stores it: all of a theme the user made; of one that
    /// is built in, what was changed about it (its file goes when that is nothing).
    /// shortcut: the file is written anew in tiler's own words, so comments in it are lost; keep a
    /// commented theme out of this page, or make `Theme::to_css` carry them over.
    fn store_theme(&mut self, theme: &Theme) {
        let base = self.base_theme();
        self.css = theme.to_css(if self.own_theme() { None } else { Some(&base) });
        self.theme_changed = true;
        let stored = Self::keep(theme::path(&self.draft.theme), &self.css);
        self.status(if stored { "saved" } else { "couldn't save the theme" });
        self.show_source();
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
                let (_, _, number, min, max, by) = NUMBERS[i];
                let value = number(&mut self.draft);
                *value = (*value + step as i32 * by).clamp(min, max);
            }
            Field::Policy => {
                let names = layout::names();
                self.draft.layout = names[turn(names.iter().position(|name| *name == self.draft.layout).unwrap_or(0), names.len())].clone();
                self.read_rules();
            }
            Field::Grouping => self.draft.group_mode = GROUPINGS[turn(GROUPINGS.iter().position(|g| g.0 == self.draft.group_mode).unwrap_or(0), GROUPINGS.len())].0,
            Field::Theme => {
                let names = theme::names();
                self.draft.theme = names[turn(names.iter().position(|name| *name == self.draft.theme).unwrap_or(0), names.len())].clone();
                self.read_css();
                self.show_source();
            }
            Field::ThemeFont if step == 0 => self.pick_font(),
            Field::ThemeColor(i) if step == 0 => {
                let mut theme = self.theme();
                if let Some(color) = self.pick_color(*THEME_COLORS[i].1(&mut theme)) {
                    *THEME_COLORS[i].1(&mut theme) = color;
                    // A bar with a colour of its own is no longer drawn on the system's backdrop.
                    theme.bar_backdrop &= i != 0;
                    self.store_theme(&theme);
                }
            }
            Field::ThemeLength(i) => {
                let mut theme = self.theme();
                let length = THEME_LENGTHS[i].1(&mut theme);
                *length = (*length + if step < 0 { -1 } else { 1 }).clamp(0, 64);
                self.store_theme(&theme);
            }
            Field::Segmentation => self.draft.segmentation = turn(self.draft.segmentation as usize, self.draft.segmentations.len() + 1) as i32,
            Field::Place => {
                // Through the places, in the order windows are put into them.
                let places = self.places();
                let at = self.chosen().and_then(|(_, column, row)| places.iter().position(|place| (place.column, place.row) == (column, row)));
                if let Some(next) = places.get(at.map_or(0, |at| turn(at, places.len().max(1)))) {
                    VIEW.with_borrow_mut(|view| view.selected = Some((next.column, next.row)));
                }
            }
            Field::PlaceShare(part) => {
                // A hundredth of the whole at a time.
                if let Some((_, column, row)) = self.chosen() {
                    self.segment(|segments| segments.nudge(column, (part == 1).then_some(row), 10 * step as i64));
                }
            }
            Field::Corners => self.draft.outline_corners = CORNERS[turn(CORNERS.iter().position(|c| c.0 == self.draft.outline_corners).unwrap_or(0), CORNERS.len())].0,
            Field::Color(color) if step == 0 => {
                let now = *COLORS[color].2(&mut self.draft);
                if let Some(picked) = self.pick_color(now) {
                    *COLORS[color].2(&mut self.draft) = picked;
                }
            }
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
            // Nor does a row the editor is open over.
            view.rows.get(argument as usize).filter(|row| row.enabled && !view.editor()).map(|row| row.field)
        });
        let (page, editing) = VIEW.with_borrow(|view| (view.page, view.editor()));
        let subject = Self::subject(page);
        // They may have been edited elsewhere. (Tests write no files: what they changed is only here.)
        if !cfg!(test) && !editing {
            match page {
                THEME => self.read_css(),
                LAYOUTS_PAGE => self.read_rules(),
                _ => {}
            }
        }
        // What was clicked once and waits to be clicked again waits no longer, unless this is that click.
        let armed = self.armed.take();
        // Something to say about what was done, in place of "saved".
        let mut note: Option<String> = None;
        match (event, field) {
            // What cannot be undone is done at the second click.
            (EV_PRIMARY, Some(field @ (Field::Reset(_) | Field::Import(_) | Field::SegmentRemove))) if armed != Some(Armed::Row(field)) => {
                self.armed = Some(Armed::Row(field));
                note = Some(match field {
                    Field::Reset(subject) if self.own(subject) => "click again to delete it. that can't be undone".to_string(),
                    Field::Reset(_) => "click again to undo everything you changed about it".to_string(),
                    Field::SegmentRemove => "click again to take it off the list".to_string(),
                    Field::Import(0) => "click again to replace all your settings with what the code holds".to_string(),
                    Field::Import(part) => format!("click again to replace your {} settings with what the code holds", PAGES[(part - 1).min(PAGES.len() - 1)]),
                    _ => String::new(),
                });
            }
            (EV_PRIMARY, Some(Field::Reset(subject))) => note = Some(self.undo(subject)),
            (EV_PRIMARY, Some(Field::Import(part))) => note = Some(self.import(part)),
            // A place was chosen in the picture, or the segments were given another shape there.
            (EV_SEGMENTS, _) => {
                if let Some(edited) = VIEW.with_borrow_mut(|view| view.edited.take()) {
                    self.segment(|segments| *segments = edited);
                }
            }
            (EV_PRIMARY, Some(Field::SegmentEven)) => self.segment(Segments::even),
            (EV_PRIMARY, Some(Field::PlaceAdd(part))) => {
                if let Some((_, column, row)) = self.chosen() {
                    let mut added = false;
                    self.segment(|segments| added = if part == 0 { segments.add_column(column) } else { segments.add_row(column, row) });
                    // The new one is the chosen one, to be given its size.
                    match added {
                        true => VIEW.with_borrow_mut(|view| view.selected = Some(if part == 0 { (column + 1, 0) } else { (column, row + 1) })),
                        false => note = Some("half of this would be too small for another one".to_string()),
                    }
                }
            }
            (EV_PRIMARY, Some(Field::PlaceRemove)) => {
                if let Some((segments, column, row)) = self.chosen() {
                    self.segment(|segments| _ = segments.remove(column, row));
                    // The one that got its room is the chosen one now.
                    let alone = segments.columns()[column].rows().len() == 1;
                    VIEW.with_borrow_mut(|view| view.selected = Some(if alone { (column.saturating_sub(1), 0) } else { (column, row.saturating_sub(1)) }));
                }
            }
            (EV_PRIMARY, Some(Field::SegmentNew)) => {
                // Like the one in use, where one is; and in use itself, to be given its shape.
                self.draft.segmentations.push(self.draft.segments().unwrap_or_else(usual_segments));
                self.draft.segmentation = self.draft.segmentations.len() as i32;
                note = Some("added, and in use. give it its shape in the picture".to_string());
            }
            (EV_PRIMARY, Some(Field::SegmentRemove)) => {
                let at = (self.draft.segmentation as usize).wrapping_sub(1);
                if at < self.draft.segmentations.len() {
                    self.draft.segmentations.remove(at);
                    self.draft.segmentation = 0;
                    note = Some("removed. the display is not split up now".to_string());
                }
            }
            (EV_PRIMARY, Some(Field::Export)) => note = Some(self.export()),
            (EV_PRIMARY, Some(Field::Clipboard)) => {
                self.look_at_clipboard();
                note = Some(if self.shared.is_some() { "found a code. choose what to take from it" } else { "no tiler code there. copy one, then click again" }.to_string());
            }
            (EV_LOOK, _) if page == SHARING => self.look_at_clipboard(),
            (EV_PRIMARY, Some(Field::New(subject))) => note = Some(self.copy_as_new(subject)).filter(|note| !note.is_empty()),
            (EV_PRIMARY, Some(Field::File(subject))) => super::reveal(&self.file(subject)),
            (EV_FILE, _) => super::reveal(&self.file(subject)),
            (EV_PRIMARY, Some(Field::Edit(_))) => {
                VIEW.with_borrow_mut(|view| view.editing = true);
                self.show_source();
                unsafe { SetFocus(self.edits[3]) };
                note = Some("change the text, then apply. back also applies; discard puts back what was there".to_string());
            }
            (EV_EDIT, _) if editing && argument == 1 => {
                self.show_source();
                note = Some("put back as it was".to_string());
            }
            // Apply, and back, which applies as well: what cannot be read keeps the editor open.
            (EV_EDIT, _) if editing => match self.apply_text(subject) {
                Ok(applied) => {
                    if argument == 0 {
                        VIEW.with_borrow_mut(|view| view.editing = false);
                        unsafe { SetFocus(self.hwnd) };
                    }
                    note = applied.then(|| "applied".to_string());
                }
                Err(problem) => note = Some(problem),
            },
            (EV_NAV, _) => {
                // Leaving the editor is going back from it: what cannot be read keeps the page.
                let stays = editing.then(|| self.apply_text(subject).err()).flatten();
                note = stays.as_ref().map(|problem| format!("{problem}. put it right or discard it first"));
                let page = if stays.is_some() { page } else { (argument as usize).min(PAGES.len() - 1) };
                if page == SHARING {
                    self.look_at_clipboard();
                }
                VIEW.with_borrow_mut(|view| {
                    if page != view.page {
                        // The page comes in from the side of the list it was chosen on.
                        (view.shift, view.fade) = (if page > view.page { PAGE_SLIDE } else { -PAGE_SLIDE }, 0.0);
                        // (Another page starts at its top: nothing scrolls there.)
                        (view.cursor, view.scroll, view.scroll_y, view.editing) = (None, 0, 0.0, false);
                    }
                    view.page = page;
                    view.status = match view.page {
                        EXCLUSIONS => "windows listed here are never tiled. one per line, regular expressions work",
                        SEGMENTS => "windows go in by number. click a place to choose it, drag a line or a place to shape it",
                        SHARING => "a code holds your settings, your theme and your layout. only what you changed is in it",
                        _ => IDLE,
                    }
                    .into();
                });
            }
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
            (EV_RESET, _) if armed != Some(Armed::Everything) => {
                self.armed = Some(Armed::Everything);
                note = Some("click again to put every setting and key back as it came. your themes and layouts stay".to_string());
            }
            (EV_RESET, _) => {
                self.draft = Settings::default();
                self.read_css();
                self.read_rules();
                self.show_lists();
                note = Some("every setting is as it came".to_string());
            }
            (EV_CLOSE, _) => {
                // What is in the editor is taken along if it can be read.
                if editing {
                    let _ = self.apply_text(subject);
                }
                return match self.apply() {
                    Some(settings) => ConfigOutcome::Saved { settings: Box::new(settings), close: true },
                    None => ConfigOutcome::Close,
                };
            }
            _ => {} // the search box or a list changed, the window came to the front, or the row is gone
        }
        // A theme or a layout that changed is put into effect like settings that did.
        let settings = self.apply().or(std::mem::take(&mut self.theme_changed).then(|| self.draft.clone()));
        if let Some(note) = note {
            self.status(&note);
            VIEW.with_borrow_mut(|view| view.notice = true);
        }
        self.refresh();
        settings.map_or(ConfigOutcome::Nothing, |settings| ConfigOutcome::Saved { settings: Box::new(settings), close: false })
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
                    note = Some(format!("not changed. use ctrl, alt, shift or {}, plus at most one other key", super::SUPER_KEY.to_lowercase()));
                }
            }
            _ => return ConfigOutcome::Nothing,
        }
        let outcome = self.apply().map_or(ConfigOutcome::Nothing, |settings| ConfigOutcome::Saved { settings: Box::new(settings), close: false });
        if let Some(note) = note {
            self.status(&note);
            VIEW.with_borrow_mut(|view| view.notice = true);
        }
        self.refresh();
        outcome
    }

    /// What the editor holds.
    #[cfg(test)]
    pub(super) fn source(&self) -> String {
        self.text(self.edits[3])
    }

    /// The row of the current page with this label, as an event takes it.
    #[cfg(test)]
    pub(super) fn row_of(&self, label: &str) -> u32 {
        VIEW.with_borrow(|view| view.rows.iter().position(|row| row.label == label)).unwrap_or_else(|| panic!("no row \"{label}\"")) as u32
    }

    /// What the row with this label shows as its value.
    #[cfg(test)]
    pub(super) fn value_of(&self, label: &str) -> String {
        VIEW.with_borrow(|view| match view.rows.iter().find(|row| row.label == label).map(|row| &row.value) {
            Some(Value::Choice(text) | Value::Button(text) | Value::Link(text)) => text.clone(),
            _ => String::new(),
        })
    }

    /// Where in the window a place of the picture of the segments is (or, with no row, the line
    /// after a column), as a mouse message says it.
    #[cfg(test)]
    pub(super) fn spot(&self, column: usize, row: Option<usize>) -> LPARAM {
        let wanted = row.map_or(Hit::Line(column, None), |row| Hit::Place(column, row));
        let r = VIEW.with_borrow(|view| view.hits.iter().find(|hit| hit.1 == wanted).map(|hit| hit.0)).expect("it is in the picture");
        ((((r.top + r.bottom) / 2) << 16) | ((r.left + r.right) / 2)) as LPARAM
    }

    /// What is said at the foot of the window.
    #[cfg(test)]
    pub(super) fn said(&self) -> String {
        VIEW.with_borrow(|view| view.status.clone())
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
        let texts = HELP.iter().map(|help| help.1).chain(POLICY_HELP).chain([KEYS_HELP, OWN_LAYOUT_HELP, IDLE]);
        assert_eq!(None, texts.filter(|text| text.chars().count() > 96).max_by_key(|text| text.len()));
        // And every row that is listed has one.
        for name in GENERAL.iter().chain(LAYOUT).chain(APPEARANCE).chain(ACTIVATION).filter(|name| **name != "Policy" && !name.starts_with('#')) {
            // The colours and lengths of a theme are numbered, and share what is said about them.
            assert!(HELP.iter().any(|help| help.0 == name.trim_end_matches(char::is_numeric)), "{name}");
        }
        // What depends on another setting is listed under one: not first on its page, nor right under a heading.
        for (name, _) in DEPENDS {
            let follows = |page: &&[&str]| page.windows(2).any(|pair| pair[1] == *name && !pair[0].starts_with('#'));
            assert!([GENERAL, LAYOUT, APPEARANCE].iter().any(follows), "{name}");
        }
    }

    /// The rows glide to where they are scrolled to, and are there when the animation is over.
    #[test]
    fn scrolling_glides() {
        let mut view = View { scroll: 5, fade: 255.0, ..View::default() };
        assert!(!view.step(0.016) && view.scroll_y > 0.0 && view.scroll_y < (5 * ROW) as f64, "{}", view.scroll_y);
        assert!(view.step(f64::INFINITY) && view.scroll_y == (5 * ROW) as f64);
    }

    /// The arrow keys go from setting to setting: past the headings, and no further than the last one.
    #[test]
    fn the_cursor_passes_over_headings() {
        let row = |field| Row { field, label: String::new(), value: Value::None, help: "", nested: false, enabled: true, armed: false };
        let rows = vec![row(Field::Heading("a")), row(Field::Autostart), row(Field::Heading("b")), row(Field::Theme), row(Field::Heading("c"))];
        let mut view = View { rows, ..View::default() };
        let mut press = |by| {
            view.move_cursor(by);
            view.cursor
        };
        assert_eq!([Some(1), Some(3), Some(3), Some(1), Some(1)], [press(1), press(1), press(1), press(-1), press(-1)]);
    }
}
