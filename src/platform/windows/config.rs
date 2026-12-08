//! The settings window: compact and drawn by hand in the palette and font of the theme, in the manner
//! of a terminal UI (the terminal look borrows from OpenCode: near-black, monospace, lower case, one
//! warm accent). Rows are painted by `render::settings`; only text entry uses real (edit) controls.
//! Changes are written to settings.json as they are made.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Controls::Dialogs::{ChooseColorW, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW};
use windows_sys::Win32::UI::Controls::{SetWindowTheme, EM_SETCUEBANNER};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::IsUserAnAdmin;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::overlay::{colorref, show};
#[cfg(test)]
use super::overlay::Bitmap;
use super::window::{self, wide};
use super::{post, Msg};
use crate::geom::{Point, Rect};
use crate::grid::{Cell, Grid, Wide, MOST_COLUMNS, MOST_ROWS};
use crate::keys::{self, Action, Key};
use crate::layout::{self, LAYOUTS};
use crate::platform::Display;
use crate::render::settings::{add_beside, nav_y, page_name, paint, NO_GRID_HERE, Button, Field, Grab, Hit, Row, Screen, Subject, Thumb, Tool, Value, View, ABOUT, TOOLS, BOX_LEFT, BOX_RIGHT, EDITOR_BOTTOM, EDITOR_TOP, EDIT_TOPS, EXPERIMENTS, GRID, HEIGHT, HOME, KEYS, LAYOUTS_PAGE, LEFT, PAGES, RIGHT, ROW, RULES, SEARCH, SEARCH_BOX, SHARING, THEME, WELCOME, WIDTH};
use crate::render::Canvas;
use crate::settings::{self, Does, Keybinding, Matcher, Matchers, Rule, Settings, COLORS, DOES, FLAGS, NUMBERS, PRESETS};
use crate::theme::ink::{bg, muted, rule, surface, text};
use crate::theme::{self, Theme, CORNERS, LOOKS};
use crate::ui::{ConfigOutcome, MenuItem, UiEvent};

// What the window reports as `UiEvent::Config(event, argument)`; the argument is a page or a row.
pub(super) const EV_NAV: usize = 1;
/// The row's main action: flip a toggle, take the next choice, ask for new keys, pick a colour.
pub(super) const EV_PRIMARY: usize = 2;
pub(super) const EV_BACK: usize = 3;
pub(super) const EV_ON: usize = 4;
pub(super) const EV_CLEAR: usize = 5;
/// The tag of a row: a keybinding's "direct", a rule's on or off.
pub(super) const EV_DIRECT: usize = 6;
pub(super) const EV_RESET: usize = 7;
pub(super) const EV_CLOSE: usize = 8;
pub(super) const EV_SEARCH: usize = 9;
/// What is typed in a text box of the rule that is open changed (0), or the box was left (1).
pub(super) const EV_TYPED: usize = 10;
/// The eyedropper came back, with a window or without.
const EV_PICKED: usize = 11;
/// A button of the editor: 0 leaves it, 1 puts back what was there, 2 takes what was typed.
pub(super) const EV_EDIT: usize = 13;
/// The path below the editor: show the file.
const EV_FILE: usize = 14;
/// The window came to the front: what is on the clipboard may be something else by now.
const EV_LOOK: usize = 15;
/// The picture of the grid was used: a cell was chosen in it, or the grid was given another shape there.
pub(super) const EV_GRID: usize = 16;
/// A tool of the grid page (see `TOOLS`), from a control, its menu or a key.
pub(super) const EV_TOOL: usize = 17;
/// A display was clicked on the grid page: which, counted from 0.
pub(super) const EV_DISPLAY: usize = 18;
/// The menu of the grid page was asked for: the grid's, and the chosen cell's too (1); at the mouse, or (2) where the keyboard is.
pub(super) const EV_MENU: usize = 19;
/// Ctrl+Z (0) and Ctrl+Y (1) on the grid page; on the rules page, Ctrl+Z brings back the rule removed last.
pub(super) const EV_UNDO: usize = 20;
/// A rule moves up or down the list: its row, times two, and one more for down.
pub(super) const EV_ORDER: usize = 21;
/// A grid of the grid page's gallery was clicked: its number on the list (0 for none).
pub(super) const EV_CHOOSE: usize = 22;

const ID_SEARCH: usize = 1;
/// The app and the window class of the rule that is open.
const ID_APP: usize = 2;
const ID_CLASS: usize = 3;
const ID_SOURCE: usize = 4;
/// Never shown: text goes to the clipboard and comes from it by way of this one.
const ID_CODE: usize = 5;

pub(super) const CLASS_NAME: &str = "TilerSettings";
/// What is on each page: headings ("# ...") and under them the settings, by JSON name where there is one.
const GENERAL: &[&str] = &["# startup", "Autostart", "ShowStartupWindow", "NotifyVirtualDesktopServiceIncompatibility", "# commands", "ShowCommandPrompt", "ShowContextHints", "SoundOnFailure", "# mouse", "ModifierMoveWindowAutoFocus"];
/// The grid page starts with these; the rows of the chosen display's grid follow.
const GRID_SETTINGS: &[&str] = &["MultiMonitorSupport"];
const LAYOUT: &[&str] = &["# new windows", "Policy", "LayoutText", "LayoutFile", "NewLayout", "ResetLayout", "AutoSplitCount", "AutoFloatNewWindows", "FloatGames", "GroupSimilarWindows", "# tiles", "WindowPadding", "# dragging", "DelayReposition", "ShowAffectedWindows", "ShowTiles"];
/// The theme and what it is made of are here too: one page for how things look.
const APPEARANCE: &[&str] = &[
    "# theme", "Theme", "ThemeText", "ThemeFile", "NewTheme", "ResetTheme",
    "# colors", "ThemeColor0", "ThemeColor1", "ThemeColor2", "ThemeColor3", "ThemeColor4", "ThemeColor5", "ThemeColor6", "AccentColor", "CustomAccentColor",
    "# outline", "ShowFocus", "ShowFocusDuringAction", "ThemeColor7", "ThemeColor8", "ThemeLength0", "OutlineCorners",
    "# pop-ups", "ThemeColor9", "ThemeLength1", "ThemeLength2",
    "# motion", "AnimateWindowMovement",
];
/// What a new grid starts as, where there is none to be like.
fn usual_grid() -> Grid {
    Grid::regular(3, 1, Wide::None, 50)
}

/// What the tools of the grid page are called in its menu, and what the foot of the window says they
/// do. A cell is added on a side as the display is seen: across its columns (one above the other on an
/// upright display, where the page calls them rows) that is a whole column beside the cell's own.
const ADD_COLUMN: [(&str, &str); 2] = [("add a column to the left", "Adds a column to the left of this cell's column. Ctrl+Left does it too."), ("add a column to the right", "Adds a column to the right of this cell's column. Ctrl+Right does it too.")];
const ADD_ROW: [(&str, &str); 2] = [("add a row above", "Adds a row above this cell's row. Ctrl+Up does it too."), ("add a row below", "Adds a row below this cell's row. Ctrl+Down does it too.")];
const ADD_CELL: [(&str, &str); 4] = [
    ("add a cell above", "Adds a cell above this one, in its column. Ctrl+Up does it too."),
    ("add a cell below", "Adds a cell below this one, in its column. Ctrl+Down does it too."),
    ("add a cell to the left", "Adds a cell to the left of this one, in its row. Ctrl+Left does it too."),
    ("add a cell to the right", "Adds a cell to the right of this one, in its row. Ctrl+Right does it too."),
];
const DELETE_CELL: (&str, &str) = ("delete cell", "Deletes this cell. The one next to it takes its room. Del does it too.");
const NEW_GRID: (&str, &str) = ("new grid", "Copies this grid to a new one that only this display uses.");
const FIRST_GRID: [(&str, &str); 2] = [("new grid", "Adds a grid of three columns that only this display uses."), ("new grid", "Adds a grid of three rows that only this display uses.")];
const EVEN_OUT: (&str, &str) = ("even out", "Makes the cells the same size, as far as the way they're split up allows.");
const DELETE_GRID: (&str, &str) = ("delete grid", "Takes this grid off the list. Displays that used it have no grid then.");
/// Why a button cannot be used, said in place of what it does; and what was done.
const NO_GRID: &str = "There's no grid on this display. Choose one of the grids, or click new grid.";
const NO_CELL: &str = "Click a cell in the picture first.";
const LAST_CELL: &str = "A grid keeps its last cell. To have no grid here, delete the grid instead.";
const TOO_SMALL: &str = "This is too small to split any further.";
const MOST: [&str; 4] = ["A display has up to six columns.", "A column has up to four cells.", "A display has up to six rows.", "A row has up to four cells."];
const ALL_GRIDS: &str = "There can be up to twelve grids. Delete one to make another.";
const NEW_GRID_NOTE: &str = "Added a grid that only this display uses. Shape it in the picture.";
const DELETED_CELL: &str = "Deleted the cell. Ctrl+Z brings it back.";
const DELETED_GRID: &str = "Deleted the grid. Displays that used it have none now. Ctrl+Z brings it back.";

/// The grids, the one a display uses by default and those the displays chose: what Ctrl+Z on the grid page takes back.
type Grids = (Vec<Grid>, i32, std::collections::BTreeMap<String, i32>);

/// Settings the rows of the theme and the accent colour stand in for: they belong to the appearance
/// page when a code is imported page by page.
const BEHIND_THE_THEME: &[&str] = &["OutlineWidth", "OverrideOutlineColor", "OutlineColor", "SystemAccentColor", "OverrideAccentColor"];

/// Where the accent colour comes from, as the appearance page offers it, with the two settings that
/// say so: `SystemAccentColor` and `OverrideAccentColor`.
const ACCENTS: [(&str, bool, bool); 3] = [("from the theme", false, false), ("from the system", true, false), ("custom", false, true)];

/// Which of `ACCENTS` the settings have, whichever pair of the two they hold: a custom colour wins
/// over the system's (see `theme::accent_of`).
fn accent(settings: &Settings) -> usize {
    if settings.override_accent_color { 2 } else { settings.system_accent_color as usize }
}
/// The keys page starts with these; the keybindings follow, by `SECTIONS`.
const ACTIVATION: &[&str] = &["# activation", "Preset", "Activation", "ActivateOnCapsLock", "# mouse", "DragModifier"];
/// The tour a first start opens, step by step: what the step is called, what it says, and the settings
/// it offers, as a page lists them. The first is the welcome.
const TOUR: [(&str, &str, &[&str]); 5] = [
    ("welcome", "This looks like the first time tiler runs here. A short tour shows how it works and lets you pick the settings that matter most. Everything in it can be changed later, on the pages listed on the left.", &[]),
    ("keys", "Windows open as tiles, side by side, and fill the display. To move and arrange them, press the hotkey, then a command key: a pop-up lists the commands. Or pick the keys of a window manager you know. Those work at once, without the hotkey.", &["# your keys", "Preset", "Activation"]),
    ("windows", "A layout decides where a new window goes; the foot of this window says what each one does. With the mouse, drag a window onto another to swap them, or onto an edge to put it beside. Drag the line between two tiles to resize both.", &["# new windows", "Policy", "WindowPadding", "MultiMonitorSupport"]),
    ("look", "One theme styles everything tiler draws: this window, the pop-up after the hotkey, and the outline around the focused window. Terminal is dark and monospaced; System follows the system.", &["# how it looks", "Theme", "AccentColor", "ShowFocus", "AnimateWindowMovement"]),
    ("start", "tiler stays in the system tray: click its icon for these settings, right-click it for the menu. The box at the top left searches every setting. That's the tour: close this window, open a few windows and try the keys.", &["# starting up", "Autostart", "ShowStartupWindow"]),
];

/// Settings that need nothing of the page they are on: what the search finds of them is changed
/// where it is found. The others are changed on their page, and found, are ways there.
fn portable(field: Field) -> bool {
    matches!(field, Field::Flag(_) | Field::Number(_) | Field::Autostart | Field::Activation | Field::Policy | Field::Corners | Field::Accent | Field::Color(_) | Field::Binding(_) | Field::Theme | Field::ThemeColor(_) | Field::ThemeLength(_) | Field::DragKeys | Field::Preset)
}
/// What is still being tried out, and may change or go, by the system it belongs to. (Headings are
/// lower case, where "windows" alone would read as the windows tiler tiles.)
const EXPERIMENTAL: &[&str] = &["# microsoft windows", "NativeSnap"];

type Allowed = fn(&Settings) -> bool;

/// Settings that only matter while another allows it. They are listed under that one, indented, and
/// greyed out while it rules them out; those of `ELSEWHERE` are greyed out by one on another page.
const DEPENDS: &[(&str, Allowed)] = &[
    ("WindowPadding", |s| !s.native_snap),
    ("ModifierMoveWindowAutoFocus", |s| !s.drag_modifier.is_empty()),
    ("AutoSplitCount", |s| s.layout == "Classic" || layout::built_in(&s.layout).is_none()),
    ("CustomAccentColor", |s| s.override_accent_color),
];

/// What hangs on a setting of another page, and so is not indented: the gap between windows on the snapped
/// look (experimental), focusing a window dragged from anywhere on the keys for that (keys).
const ELSEWHERE: [&str; 2] = ["WindowPadding", "ModifierMoveWindowAutoFocus"];

type Shade = fn(&mut Theme) -> &mut u32;
type Length = fn(&mut Theme) -> &mut i32;

/// The colours of a theme, as the theme page lists them: first the palette everything is painted
/// with (the accent has rows of its own), then those of the outlines, then the pop-ups' border, which
/// is the palette's lines and borders until the theme gives it its own.
const THEME_COLORS: [(&str, Shade); 10] = [
    ("background", |t| &mut t.palette.background),
    ("raised surface", |t| &mut t.palette.surface),
    ("hover", |t| &mut t.palette.hover),
    ("lines and borders", |t| &mut t.palette.border),
    ("text", |t| &mut t.palette.text),
    ("muted text", |t| &mut t.palette.muted),
    ("dim text", |t| &mut t.palette.dim),
    ("outline color", |t| &mut t.focus_border),
    ("drop preview color", |t| &mut t.preview_border),
    ("border color", |t| t.hint_border.get_or_insert(t.palette.border)),
];
/// Its lengths, in unscaled pixels, and the most each can be.
const THEME_LENGTHS: [(&str, Length, i32); 3] = [
    ("outline thickness (px)", |t| &mut t.focus_border_width, 64),
    ("border thickness (px)", |t| &mut t.hint_border_width, theme::THICKEST_HINT_BORDER),
    ("corner radius (px)", |t| &mut t.hint_radius, 64),
];

/// What a setting does, shown at the bottom while it is under the cursor: one short sentence.
const HELP: &[(&str, &str)] = &[
    ("Activation", "Press this, then a command key. It needs a modifier key, like Ctrl or Alt."),
    ("Preset", "Keys of your own. The arrows go through the presets, and come back to these."),
    ("Step", "Goes to that step of the tour. What it offers is on the pages on the left too."),
    ("DoorTour", "Opens the tour of the first start again: the basics, and the settings that matter most."),
    ("ActivateOnCapsLock", "Tapping Caps Lock also starts a command."),
    ("Autostart", "Start tiler automatically when you sign in."),
    ("MultiMonitorSupport", "Turn this off to tile only your main display."),
    ("DragModifier", "Hold these keys and drag anywhere in a window to move it. Del turns it off."),
    ("ModifierMoveWindowAutoFocus", "Also focus a window you drag from anywhere. Set the keys for that on the keys page."),
    ("ShowCommandPrompt", "After you press the hotkey, a pop-up asks you to press a command key."),
    ("ShowContextHints", "After you press the hotkey, a pop-up lists the commands you can use."),
    ("ShowStartupWindow", "Shows a reminder of the hotkey each time tiler starts."),
    ("SoundOnFailure", "Plays a beep when a command can't be done."),
    ("NotifyVirtualDesktopServiceIncompatibility", "Some versions of the system don't let tiler switch virtual desktops."),
    ("AutoSplitCount", "Classic layout only. With this many windows in a row or column, the next splits a window."),
    ("DelayReposition", "Shows where a dragged window will go. The others move when you drop it, not before."),
    ("AutoFloatNewWindows", "New windows open floating. To tile one, drag it to a screen edge or press the float key."),
    ("FloatGames", "Games and 3D apps open floating, like dialogs. Press the float key to tile one."),
    ("GroupSimilarWindows", "New windows open next to other windows from the same app."),
    ("WindowPadding", "How much space to leave between windows."),
    ("Theme", "Terminal is dark and monospaced, System looks like the system itself. The rest are yours."),
    ("ThemeText", "Opens everything this theme sets as text you can change."),
    ("ThemeFile", "Where this theme is kept. Click to show it in the file browser."),
    ("NewTheme", "Copies this theme to a new one of your own, and uses the copy."),
    ("ResetTheme", "Puts a built-in theme back as it came, or deletes one of yours. It asks first."),
    ("LayoutText", "Opens everything this layout says about new windows as text you can change."),
    ("LayoutFile", "Where this layout is kept. Click to show it in the file browser."),
    ("NewLayout", "Copies this layout to a new one of your own, and uses the copy."),
    ("ResetLayout", "Puts a built-in layout back as it came, or deletes one of yours. It asks first."),
    ("Display", "Choose the display to shape: click it, press its number, or use the arrows."),
    ("Grid", "The grid on this display. The arrows choose another, and Enter opens the grid's menu."),
    ("Cell", "The arrows choose a cell, and Enter opens its menu. Ctrl+arrows add a cell on that side."),
    ("ColumnWidth", "Its column's share of the display's width. You can also drag the line beside it."),
    ("CellHeight", "Its share of its column's height. You can also drag the line below it."),
    ("RowHeight", "Its row's share of the display's height. You can also drag the line below it."),
    ("CellWidth", "Its share of its row's width. You can also drag the line beside it."),
    ("Export", "Copies a code that holds your settings, your theme and your layout."),
    ("Clipboard", "The code found on the clipboard. Copy one anywhere, then click here to look again."),
    ("Import", "Takes this much of the code in place of what you have. It asks first."),
    ("ThemeColor", "Click to pick a color."),
    ("ThemeLength", "In pixels, before the scaling of the display."),
    ("AnimateWindowMovement", "Windows and outlines slide into place instead of jumping."),
    ("ShowFocus", "Draws an outline around the window you're working in."),
    ("ShowFocusDuringAction", "Shows the outline from the hotkey until you pick a command."),
    ("ShowAffectedWindows", "Pause while dragging to see where the other windows end up. A swap always shows both."),
    ("ShowTiles", "While you drag, shows every tile."),
    ("OutlineCorners", "Match the window copies each window's corners. A border-radius in the theme wins."),
    ("AccentColor", "From the theme, the system, or the custom color below. Lightened if too dark to read."),
    ("CustomAccentColor", "Click to pick a color."),
    ("NativeSnap", "Square corners and no gaps between tiles. The snap keys put a window on half the display."),
    ("Rule", "Enter opens this rule. The arrows change what it does, and Space turns it on or off."),
    ("PickWindow", "Click this, then a window: a rule for its app goes at the top of the list."),
    ("AddRule", "Adds an empty rule at the top of the list, to type the app or window class it matches."),
    ("Match", "What of the window you picked this rule matches: its app, its window class, or both."),
    ("App", "The app's name, or a regular expression. Empty means any app."),
    ("Class", "The window class, or a regular expression. Empty means any window class."),
    ("Does", "Never tile them, open them floating, or tile them even where tiler would float them."),
    ("RuleOn", "A rule that is off is skipped, as if it weren't there."),
    ("Place", "The first rule that matches a window decides. The arrows move this one up or down."),
    ("RemoveRule", "Removes this rule. Ctrl+Z on the list brings it back."),
    ("DoorKeys", "Opens the keys page: the hotkey, and the key for each command."),
    ("DoorGrid", "Opens the grid page: the cells windows fill on each display."),
    ("DoorRules", "Opens the rules page: what tiler does with the windows of an app."),
    ("DoorTheme", "Opens the appearance page: the theme, its colors, and the outline."),
];

/// What each layout that is built in does, in the order of `LAYOUTS`.
const POLICY_HELP: [&str; 5] = [
    "Picks for you: columns on wide or large displays, else a main window and a column.",
    "New windows open beside the focused one. Full rows and columns split.",
    "Fills the width with columns first, then adds rows inside them.",
    "Each new window takes half of the focused tile.",
    "One big main window, with the others in a column next to it.",
];
const OWN_LAYOUT_HELP: &str = "A layout of your own. Edit it as text one row down.";
const KEYS_HELP: &str = "Keys marked direct work without the hotkey. The arrows or a click on direct switch it.";
const IDLE: &str = "Changes save automatically.";
const HOME_HELP: &str = "Tab goes through every page, and Ctrl+F searches all of them.";
const SEARCH_HELP: &str = "Every setting, key and page that matches. Esc clears the search and goes back.";
const PAGE_HELP: &str = "Opens this page.";
const TOUR_HELP: &str = "The arrows change a setting, and Enter goes on. Changes save automatically.";
/// What the about pop-up of the tray menu said, before it opened this page.
const ABOUT_HELP: &str = "A tiling window manager, open source under the MIT license.";
/// What the keys page says of keys it won't take, and why.
const IS_HOTKEY: &str = "The keys didn't change: they're the activation hotkey.";
const DRAG_SHIFT: &str = "The keys didn't change: Shift+drag already moves a whole row or column.";
const HOTKEY_DRAGS: &str = "The hotkey didn't change: holding those keys drags a window from anywhere.";
const NO_KEYS_YET: &str = "Set its keys first, then make them direct.";
fn direct_needs() -> String {
    format!("a direct key needs Ctrl, Alt, Shift or {} and one other key", super::SUPER_KEY)
}
fn drag_needs() -> String {
    format!("The keys didn't change: only Ctrl, Alt and {} can be held to drag a window.", super::SUPER_KEY)
}

/// The license tiler is under, and where the project is.
const LICENSE: &str = include_str!("../../../LICENSE");
const PROJECT: &str = "https://github.com/remiteeple/tiler";
/// What tiler is built with, as Cargo.toml lists it, and the license of each as `cargo metadata` gives it.
const BUILT_WITH: [(&str, &str); 5] = [("cosmic-text", "MIT or Apache-2.0"), ("regex-lite", "MIT or Apache-2.0"), ("serde_json", "MIT or Apache-2.0"), ("tiny-skia", "BSD-3-Clause"), ("windows-sys", "MIT or Apache-2.0")];

/// What a line of the about page opens when it is clicked.
#[derive(Clone, Debug, PartialEq)]
enum Opens {
    Nothing,
    Web(String),
    License,
    Path(PathBuf),
}

/// The lines of the about page: the section each is in, what it says and shows, what a click on it
/// opens, and what the foot of the window says of it.
fn facts() -> Vec<(&'static str, &'static str, String, Opens, &'static str)> {
    let web = |path: &str| (format!("{}{path}", PROJECT.trim_start_matches("https://")), Opens::Web(format!("{PROJECT}{path}")));
    let build = super::desktops::os_build();
    let copyright = LICENSE.lines().find_map(|line| line.strip_prefix("Copyright ")).unwrap_or_default();
    let (folder, file) = (settings::path().parent().map(Path::to_path_buf).unwrap_or_default(), settings::path());
    let log = file.with_file_name("tiler.log");
    let mut facts = vec![
        ("tiler", "version", env!("CARGO_PKG_VERSION").to_string(), Opens::Nothing, "The version of tiler that is running. Releases, below, has the newest."),
        ("tiler", "built for", std::env::consts::ARCH.to_string(), Opens::Nothing, "The kind of processor this copy of tiler runs on."),
        ("tiler", "running on", format!("Windows {} (build {build})", if build >= 22000 { 11 } else { 10 }), Opens::Nothing, "The system tiler is running on, as it names itself."),
        ("tiler", "runs as administrator", (if unsafe { IsUserAnAdmin() } != 0 { "yes" } else { "no" }).into(), Opens::Nothing, "As administrator, tiler can tile the windows of programs that run that way too."),
    ];
    let (project, releases, issues) = (web(""), web("/releases"), web("/issues"));
    facts.extend([
        ("made by", "author", "Remi Teeple".to_string(), Opens::Nothing, "Who made tiler."),
        ("made by", "project page", project.0, project.1, "Opens the project page in your browser: the code, and how tiler is made."),
        ("made by", "releases", releases.0, releases.1, "Opens the releases in your browser, to get the newest version."),
        ("made by", "report a problem", issues.0, issues.1, "Opens the project's issues in your browser, to report a problem or ask for something."),
        ("open source", "license", "MIT".to_string(), Opens::License, "tiler is free to use, change and share under the MIT license. Click to read it."),
        ("open source", "copyright", copyright.to_string(), Opens::Nothing, "Who holds the copyright, as the license says."),
    ]);
    let crate_page = |name: &str| Opens::Web(format!("https://crates.io/crates/{name}"));
    facts.extend(BUILT_WITH.map(|(name, license)| ("built with", name, license.to_string(), crate_page(name), "A library tiler is built with, and its license. Click to see it in your browser.")));
    facts.extend([
        ("files", "settings folder", folder.display().to_string(), Opens::Path(folder), "Opens the folder your settings, themes and layouts are kept in."),
        ("files", "settings.json", file.display().to_string(), Opens::Path(file), "Opens your settings as a file. What you change here is written there."),
        ("files", "log", log.display().to_string(), Opens::Path(log), "Opens what tiler noted as it ran. It helps to send it along when you report a problem."),
    ]);
    facts
}
/// What the pages say at the foot while there is nothing else to say.
const RULES_HELP: &str = "Rules say what tiler does with an app's windows. The first one that matches decides.";
const GRID_HELP: &str = "Drag a line to resize, or a cell onto another to swap them. Right-click a cell for more.";
/// What the gallery says of none while it is not in use.
const NONE_HELP: &str = "Takes the grid off this display. The layout places its windows then.";
const SHARING_HELP: &str = "A code holds your settings, your theme and your layout. Only what you changed is in it.";
/// What the rules page says of what was done.
const PICKING: &str = "Click the window to make a rule for. Right-click or press any key to cancel.";
const PICKED: &str = "Added a rule that never tiles windows like it. Choose what it matches and what it does.";
const CANCELLED: &str = "Cancelled: nothing was added.";
const OWN_WINDOW: &str = "That's tiler's own window, which is never tiled anyway.";
const NO_NAME: &str = "Couldn't tell which app that window belongs to, so nothing was added.";
const ADDED: &str = "Added an empty rule at the top. Type the app or window class it matches.";
const REMOVED: &str = "Removed the rule. Ctrl+Z brings it back.";
const RESTORED: &str = "The rule is back where it was.";
/// The row of the rules page the rules start at, under the buttons that make a new one and their headings.
const FIRST_RULE: usize = 4;
/// How far the rows of a page travel when it is opened.
const PAGE_SLIDE: f64 = 14.0;

thread_local! {
    static VIEW: RefCell<View> = RefCell::new(View::default());
    /// The window opens on the page it was closed on; the first time after tiler starts, on home.
    static LAST_PAGE: std::cell::Cell<usize> = const { std::cell::Cell::new(HOME) };
}

/// What is wrong with text in the editor, as a sentence at the foot of the window.
fn sentence(problem: &str) -> String {
    let mut letters = problem.chars();
    letters.next().map_or(String::new(), |first| first.to_uppercase().chain(letters).collect::<String>() + ".")
}

/// What a rule matches, as the list says it: "firefox", "class Chrome_WidgetWin_1", "steam, class SDL_app".
fn matches_text(app: &str, class: &str) -> String {
    match (app.is_empty(), class.is_empty()) {
        (true, true) => "nothing yet".into(),
        (false, true) => app.into(),
        (true, false) => format!("class {class}"),
        (false, false) => format!("{app}, class {class}"),
    }
}

/// The rule a picked window makes: it never tiles the window's app, or where that cannot be told, its
/// window class. Or why it makes none: it is tiler's own, or there is no telling what it is.
fn picked_rule(own: bool, app: &str, class: &str) -> Result<Rule, &'static str> {
    match (own, app.is_empty(), class.is_empty()) {
        (true, ..) => Err(OWN_WINDOW),
        (_, true, true) => Err(NO_NAME),
        (_, true, false) => Ok(Rule { app: String::new(), class: class.into(), does: Does::NeverTile, on: true }),
        _ => Ok(Rule { app: app.into(), class: String::new(), does: Does::NeverTile, on: true }),
    }
}

/// What is said under a rule that is open: a pattern that is matched as a plain name, which of the
/// windows that are open it matches (a few of their names), and how many of those a rule above it
/// decides first.
fn rule_note(rules: &[Rule], at: usize, open: &[(String, String)]) -> String {
    let Some(rule) = rules.get(at) else { return String::new() };
    let mut lines: Vec<String> = [&rule.app, &rule.class].into_iter().filter(|pattern| Matcher::new(pattern).is_plain()).map(|pattern| format!("\"{pattern}\" isn't a valid regular expression, so it's matched as a plain name.")).collect();
    if rule.app.is_empty() && rule.class.is_empty() {
        lines.push("With both boxes empty, this rule matches nothing.".into());
    } else {
        let (this, above) = (Matchers::new(&[Rule { on: true, ..rule.clone() }]), Matchers::new(&rules[..at]));
        let matched: Vec<&(String, String)> = open.iter().filter(|(app, class)| this.first(app, class).is_some()).collect();
        let mut names: Vec<&str> = Vec::new();
        for (app, class) in &matched {
            let name = if app.is_empty() { class } else { app };
            if !names.contains(&name.as_str()) {
                names.push(name);
            }
        }
        let more = if names.len() > 4 { format!(" and {} more", names.len() - 3) } else { String::new() };
        let names = names.iter().take(if more.is_empty() { 4 } else { 3 }).copied().collect::<Vec<_>>().join(", ");
        lines.push(match matched.len() {
            0 => "It matches none of the windows that are open now.".into(),
            1 => format!("It matches 1 window that is open now: {names}."),
            count => format!("It matches {count} windows that are open now: {names}{more}."),
        });
        lines.extend(match (matched.iter().filter(|(app, class)| above.first(app, class).is_some()).count(), matched.len()) {
            (0, _) => None,
            (_, 1) => Some("A rule above this one matches it first, and decides.".into()),
            (first, all) if first == all => Some("Rules above this one match all of them first, and decide.".into()),
            (first, _) => Some(format!("Rules above this one match {first} of them first, and decide.")),
        });
    }
    if !rule.on {
        lines.push("It is off, so it decides nothing.".into());
    }
    lines.join("\n")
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
                    show(dc, &canvas, client);
                }
            });
            EndPaint(hwnd, &ps);
        }
        WM_ERASEBKGND => return 1,
        // What the mouse holds in the picture of the grid goes with it.
        WM_MOUSEMOVE if VIEW.with_borrow_mut(|view| view.carry(x, y)) => _ = InvalidateRect(hwnd, null(), 0),
        WM_MOUSEMOVE => {
            let changed = VIEW.with_borrow_mut(|view| {
                let before = view.hit(view.mouse.0, view.mouse.1);
                view.mouse = (x, y);
                let (now, cursor) = (view.hit(x, y), view.cursor);
                view.hover();
                // A tool or a grid that comes under the mouse says what it does, in place of what was just done.
                view.notice &= before == now || !matches!(now, Some(Hit::Tool(..) | Hit::Grid(_)));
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
            // A line or a cell of the picture is taken hold of, wherever the mouse goes with it.
            let held = VIEW.with_borrow_mut(|view| {
                view.grab = match view.hit(x, y) {
                    Some(Hit::Line(column, row)) => Some(Grab::Line(column, row)),
                    Some(Hit::Cell(column, row)) => Some(Grab::Cell(column, row, (x, y), false)),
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
            event(EV_GRID, 0);
        }
        // Taken from us in the middle of it (0x0215: WM_CAPTURECHANGED): nothing is held, nothing changed.
        0x0215 => {
            if VIEW.with_borrow_mut(|view| view.grab.take().is_some()) {
                event(EV_GRID, 0);
            }
        }
        // A line shows which way it goes, and a cell that is carried that it is held.
        WM_SETCURSOR if lparam & 0xFFFF == HTCLIENT as isize => {
            // (Asked before the move itself arrives: where the mouse is now, not where it was last seen.)
            let mut at = POINT { x: 0, y: 0 };
            GetCursorPos(&mut at);
            ScreenToClient(hwnd, &mut at);
            let shape = VIEW.with_borrow(|view| match (view.grab, view.hit(at.x, at.y)) {
                (Some(Grab::Line(_, row)), _) | (None, Some(Hit::Line(_, row))) => Some(if row.is_none() == view.sideways { IDC_SIZEWE } else { IDC_SIZENS }),
                (Some(Grab::Cell(.., true)), _) => Some(IDC_SIZEALL),
                _ => None,
            });
            match shape {
                Some(shape) => _ = SetCursor(LoadCursorW(null_mut(), shape)),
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
            Some(Hit::Order(row, down)) => event(EV_ORDER, row << 1 | down as usize),
            Some(Hit::Edit(which)) => event(EV_EDIT, which),
            Some(Hit::File) => event(EV_FILE, 0),
            Some(Hit::Display(display)) => event(EV_DISPLAY, display),
            Some(Hit::Grid(number)) => event(EV_CHOOSE, number),
            // A control of a cell is for that cell, which is then the chosen one.
            Some(Hit::Tool(tool, cell)) => {
                if let Some(cell) = cell {
                    VIEW.with_borrow_mut(|view| view.selected = Some(cell));
                }
                event(EV_TOOL, tool as usize);
            }
            Some(Hit::Cell(..) | Hit::Line(..)) | None => {}
        },
        // The menu of the grid page: a right click on a cell, which is then the chosen one, or on the
        // picture around the cells or the grid in use; or the menu key or Shift+F10 (-1), for the chosen
        // cell, or for the grid where the keyboard is on the grids.
        WM_CONTEXTMENU => {
            let which = VIEW.with_borrow_mut(|view| {
                let mut at = POINT { x, y };
                ScreenToClient(hwnd, &mut at);
                let picture = view.picture;
                match view.hit(at.x, at.y) {
                    _ if view.page != GRID => None,
                    _ if lparam == -1 => Some(2 | (!view.cells.is_empty() && cursor_field(view) != Some(Field::Grid)) as usize),
                    Some(Hit::Cell(column, row) | Hit::Tool(_, Some((column, row)))) => {
                        view.selected = Some((column, row));
                        Some(1)
                    }
                    Some(Hit::Grid(number)) => (number == view.in_use).then_some(0),
                    _ => ((picture.left..picture.right).contains(&at.x) && (picture.top..picture.bottom).contains(&at.y)).then_some(0),
                }
            });
            match which {
                Some(which) => {
                    InvalidateRect(hwnd, null(), 0);
                    event(EV_MENU, which);
                }
                None => return DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }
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
            // A key that goes from row to row, or out, takes the keyboard out of a text box it comes from (see
            // the message loop), and the cursor goes on from the box's row.
            let (key, focus, ctrl) = (wparam as u16, GetFocus(), GetKeyState(VK_CONTROL as i32) < 0);
            let typing = !focus.is_null() && GetParent(focus) == hwnd;
            if typing && matches!(key, VK_UP | VK_DOWN | VK_RETURN | VK_TAB) {
                let box_row = Field::Pattern((GetDlgCtrlID(focus) as usize).wrapping_sub(ID_APP));
                VIEW.with_borrow_mut(|view| view.cursor = view.rows.iter().position(|row| row.field == box_row).or(view.cursor));
                SetFocus(hwnd);
            }
            let (page, cursor, open, field) = VIEW.with_borrow(|view| (view.page, view.cursor, view.rule.is_some(), cursor_field(view)));
            match (key, cursor) {
                // A drag in the picture of the grid is called off: what it held goes back where it was.
                (VK_ESCAPE, _) if VIEW.with_borrow_mut(|view| view.grab.take().is_some()) => {
                    ReleaseCapture();
                    event(EV_GRID, 0);
                }
                // Out of the editor or the rule first, then out of the window.
                (VK_ESCAPE, _) if open || page == SEARCH || VIEW.with_borrow(|view| view.editor()) => event(EV_EDIT, 0),
                (VK_ESCAPE, _) => event(EV_CLOSE, 0),
                // Ctrl+F goes to the search box, with what it holds selected (0xB1: EM_SETSEL); Enter there
                // goes on to what it found, as the arrow down does.
                (0x46 /* F */, _) if ctrl => {
                    let search = GetDlgItem(hwnd, ID_SEARCH as i32);
                    SetFocus(search);
                    SendMessageW(search, 0xB1, 0, -1);
                }
                (VK_RETURN, _) if typing && GetDlgCtrlID(focus) as usize != ID_SEARCH => {}
                (VK_TAB, _) => {
                    // Home, the pages as they are listed, then about, and round again.
                    let order: Vec<usize> = [HOME].into_iter().chain(0..PAGES.len()).chain([ABOUT]).collect();
                    let at = order.iter().position(|&shown| shown == page).unwrap_or(0);
                    event(EV_NAV, order[(at + if GetKeyState(VK_SHIFT as i32) < 0 { order.len() - 1 } else { 1 }) % order.len()]);
                }
                // On the grid page a digit chooses a display, the chosen cell goes, and what was changed
                // there is taken back or done again.
                (key @ 0x31..=0x39, _) if page == GRID => event(EV_DISPLAY, (key - 0x31) as usize),
                (VK_DELETE | VK_BACK, _) if page == GRID => event(EV_TOOL, Tool::DeleteCell as usize),
                // Ctrl and an arrow add a cell on that side of the chosen one; Enter on the grids or the
                // picture opens the menu of the grid, or of the chosen cell.
                (VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN, _) if page == GRID && ctrl => event(EV_TOOL, [Tool::AddLeft, Tool::AddAbove, Tool::AddRight, Tool::AddBelow][(key - VK_LEFT) as usize] as usize),
                (VK_SPACE | VK_RETURN, Some(_)) if matches!(field, Some(Field::Grid | Field::Cell)) => event(EV_MENU, 2 | (field == Some(Field::Cell)) as usize),
                (0x5A /* Z */, _) if (page == GRID || page == RULES) && ctrl => event(EV_UNDO, (GetKeyState(VK_SHIFT as i32) < 0) as usize),
                (0x59 /* Y */, _) if page == GRID && GetKeyState(VK_CONTROL as i32) < 0 => event(EV_UNDO, 1),
                // On the rules page, Ctrl moves the rule up or down the list, and space turns it on or off.
                (VK_UP | VK_DOWN, Some(row)) if page == RULES && ctrl => event(EV_ORDER, row << 1 | (key == VK_DOWN) as usize),
                (VK_SPACE, Some(row)) if matches!(field, Some(Field::Rule(_))) => event(EV_DIRECT, row),
                (VK_UP | VK_DOWN, _) | (VK_RETURN, None) => {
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
            // What the search box found is shown again when the keyboard comes back to it (0x0100: EN_SETFOCUS).
            (ID_SEARCH, 0x0300 /* EN_CHANGE */ | 0x0100) => event(EV_SEARCH, 0),
            (ID_APP | ID_CLASS, 0x0300 /* EN_CHANGE */) => event(EV_TYPED, 0),
            (ID_APP | ID_CLASS, 0x0200 /* EN_KILLFOCUS */) => event(EV_TYPED, 1),
            _ => {}
        },
        // A box that can only be read (the license) asks as a static control does.
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
            let dc = wparam as HDC;
            SetTextColor(dc, colorref(text()));
            SetBkColor(dc, colorref(surface()));
            SetDCBrushColor(dc, colorref(surface()));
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

/// What the row under the cursor edits.
fn cursor_field(view: &View) -> Option<Field> {
    view.rows.get(view.cursor?).map(|row| row.field)
}

/// The window behind the eyedropper (see `ConfigWindow::pick`).
unsafe extern "system" fn picker_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // A click picks the window under it; a right click, a key, or the user going elsewhere calls it off.
    let over = matches!(msg, WM_LBUTTONUP | WM_RBUTTONUP | WM_KEYDOWN) || msg == WM_ACTIVATE && wparam & 0xFFFF == WA_INACTIVE as usize;
    if !over {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    // Once only: hiding the window deactivates it, which comes back here.
    if VIEW.with_borrow_mut(|view| std::mem::take(&mut view.picking)) {
        ShowWindow(hwnd, SW_HIDE); // what was clicked is underneath
        let mut point = POINT { x: 0, y: 0 };
        GetCursorPos(&mut point);
        let picked = if msg == WM_LBUTTONUP { GetAncestor(WindowFromPoint(point), GA_ROOT) } else { null_mut() };
        VIEW.with_borrow_mut(|view| view.picked = picked as isize);
        _ = post(Msg::Ui(UiEvent::Config(EV_PICKED, 0)));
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
    /// Search, the app and the window class of the rule that is open, the source of the theme or the
    /// layout, and one for the clipboard.
    edits: [HWND; 5],
    /// The style sheet of the draft's theme, as it is stored.
    css: String,
    /// The draft's layout as text, as it is written.
    layout_text: String,
    /// The theme changed and the settings did not: the application has to be told all the same.
    theme_changed: bool,
    /// What was clicked once and has to be clicked again, because it cannot be undone.
    armed: Option<Armed>,
    /// What is on the clipboard, and the settings, style sheet and layout it holds if it is a code.
    code: String,
    shared: Option<(Settings, Option<String>, Option<String>)>,
    draft: Settings,
    saved: Settings,
    autostart: bool,
    saved_autostart: bool,
    custom_colors: [u32; 16],
    /// The font of the edit controls, which are the system's and take one of its making.
    font: std::cell::Cell<isize>,
    /// Every display that is connected, as the commands number them.
    displays: Vec<Display>,
    /// What the grids were before each change made on the grid page, and after each that was taken back.
    undo: Vec<Grids>,
    redo: Vec<Grids>,
    /// The rules removed on the rules page, and where they were: Ctrl+Z puts the last one back.
    removed: Vec<(usize, Rule)>,
    /// The app and window class of the window the rule that is open was made for, while it is open.
    picked: Option<(String, String)>,
    /// The apps and window classes of the windows that were open when the rule was opened.
    pub(super) open_windows: Vec<(String, String)>,
    /// The page the search was started from, to go back to.
    back: usize,
    /// The keys that were no preset's when a preset took their place: one more to choose, while the window is open.
    own_keys: Option<Vec<(Action, Option<Keybinding>)>>,
}

impl Drop for ConfigWindow {
    fn drop(&mut self) {
        keys::capture_keys(false);
        // (What was searched for and the tour are not pages to come back to.)
        LAST_PAGE.set(Some(VIEW.take().page).filter(|&page| page <= ABOUT).unwrap_or(HOME));
        unsafe {
            DestroyWindow(self.hwnd);
            DeleteObject(self.font.get() as _);
        }
    }
}

impl ConfigWindow {
    /// `scale` is the DPI scaling of the display the window opens on.
    pub fn open(settings: &Settings, scale: f64) -> ConfigWindow {
        let window = Self::hidden(settings, scale);
        window.focus();
        window
    }

    /// The window, made but not yet shown.
    pub(super) fn hidden(settings: &Settings, scale: f64) -> ConfigWindow {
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
            // A test's is a tool window: never on the taskbar, and nothing tiler would tile.
            let hwnd = CreateWindowExW(if cfg!(test) { WS_EX_TOOLWINDOW } else { 0 }, class_name.as_ptr(), wide("tiler").as_ptr(), style, x.max(0), y.max(0), width, height, null_mut(), null_mut(), null_mut(), null());
            super::set_window_icon(hwnd); // not the class's: it is drawn again when the accent colour changes
            hwnd
        };
        // Their font and colours are those of the theme (see `dress`).
        let edit = |style: u32, x: i32, y: i32, width: i32, height: i32, id: usize| unsafe { CreateWindowExW(0, wide("EDIT").as_ptr(), null(), WS_CHILD | WS_TABSTOP | style, s(x), s(y), s(width), s(height), hwnd, id as HMENU, null_mut(), null()) };
        const LINES: u32 = WS_VSCROLL | (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32;
        let edits = [
            edit(ES_AUTOHSCROLL as u32, SEARCH_BOX.0, EDIT_TOPS[0], SEARCH_BOX.1, 18, ID_SEARCH),
            edit(ES_AUTOHSCROLL as u32, BOX_LEFT, 0, BOX_RIGHT - BOX_LEFT, 18, ID_APP),
            edit(ES_AUTOHSCROLL as u32, BOX_LEFT, 0, BOX_RIGHT - BOX_LEFT, 18, ID_CLASS),
            edit(LINES, LEFT, EDIT_TOPS[1], RIGHT - LEFT + 8, EDITOR_BOTTOM - EDITOR_TOP - 16, ID_SOURCE),
            edit(LINES, 0, 0, 10, 10, ID_CODE),
        ];
        // 0xC5: EM_SETLIMITTEXT. A code with a theme and a layout in it is longer than an edit control takes by default.
        unsafe { SendMessageW(edits[4], 0xC5, 0, 0) };
        // What an empty box means, said in it.
        for (edit, cue) in [(edits[0], "search\u{2026}"), (edits[1], "any app"), (edits[2], "any window class")] {
            unsafe { SendMessageW(edit, EM_SETCUEBANNER, 1, wide(cue).as_ptr() as LPARAM) };
        }
        // Home opens with the tiles of the logo coming together.
        let page = LAST_PAGE.get();
        VIEW.with_borrow_mut(|view| *view = View { scale, page, status: IDLE.into(), mouse: (-1, -1), marker_y: nav_y(page) as f64, apart: if page == HOME { 100.0 } else { 0.0 }, fade: 255.0, ..View::default() });
        let autostart = window::is_autostart_enabled();
        let mut window = ConfigWindow { hwnd, edits, css: String::new(), layout_text: String::new(), theme_changed: false, armed: None, code: String::new(), shared: None, draft: Settings::default(), saved: Settings::default(), autostart, saved_autostart: autostart, custom_colors: [0xFFFFFF; 16], font: std::cell::Cell::new(0), displays: Vec::new(), undo: Vec::new(), redo: Vec::new(), removed: Vec::new(), picked: None, open_windows: Vec::new(), back: HOME, own_keys: None };
        window.read_displays();
        window.reload(settings);
        window.status(window.idle());
        window
    }

    /// Opens the about page, as the tray menu asks.
    pub fn show_about(&mut self) {
        self.focus();
        self.on_event(EV_NAV, ABOUT as u32);
    }

    /// Opens the tour, as the first start does.
    pub fn show_tour(&mut self) {
        self.focus();
        self.on_event(EV_NAV, WELCOME as u32);
    }

    /// Brings the window to the front.
    pub fn focus(&self) {
        unsafe {
            ShowWindow(self.hwnd, SW_SHOWNORMAL);
            SetForegroundWindow(self.hwnd);
        }
    }

    /// The edit controls are windows of their own: they travel with the page they are on, and the text
    /// boxes of a rule with their rows.
    fn place_edits(&self) {
        let (scale, shift, rows) = VIEW.with_borrow(|view| {
            let top = |part| view.rows.iter().position(|row| row.field == Field::Pattern(part)).map_or(0.0, |at| (view.rows_top() + ROW * at as i32 + 5) as f64 - view.scroll_y);
            (view.scale, view.shift, [top(0), top(1)])
        });
        let s = |v: f64| (v * scale).round() as i32;
        // (The search box is on no page: it stays where it is.)
        let places = [(SEARCH_BOX.0, EDIT_TOPS[0] as f64 - shift), (BOX_LEFT, rows[0]), (BOX_LEFT, rows[1]), (LEFT, EDIT_TOPS[1] as f64)];
        for (&edit, (left, top)) in self.edits.iter().zip(places) {
            unsafe { SetWindowPos(edit, null_mut(), s(left as f64), s(top + shift), 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) };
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
        // What was done to the grids and the rules before is not what is there now.
        (self.undo, self.redo, self.removed) = (Vec::new(), Vec::new(), Vec::new());
        self.read_css();
        self.read_layout();
        if VIEW.with_borrow(|view| view.rule).is_some_and(|at| at >= self.draft.window_rules.len()) {
            self.open_rule(None, None);
        }
        self.show_rule();
        // What is being typed in the editor is not taken away (0xB8: EM_GETMODIFY).
        if unsafe { SendMessageW(self.edits[3], 0xB8, 0, 0) } == 0 {
            self.show_source();
        }
        self.refresh();
    }

    /// Puts the app and window class of the rule that is open into the text boxes.
    fn show_rule(&self) {
        let open = self.opened().map(|(_, rule)| [rule.app.as_str(), rule.class.as_str()]).unwrap_or_default();
        // Only where it differs: each change is reported as typed.
        for (edit, pattern) in [self.edits[1], self.edits[2]].into_iter().zip(open).filter(|(edit, pattern)| self.text(*edit) != *pattern) {
            unsafe { SetWindowTextW(edit, wide(pattern).as_ptr()) };
        }
    }

    /// Takes what is typed in the text boxes as the app and window class of the rule that is open.
    fn take_typed(&mut self) {
        let typed = [self.edits[1], self.edits[2]].map(|edit| self.text(edit).trim().to_string());
        if let Some(rule) = VIEW.with_borrow(|view| view.rule).and_then(|at| self.draft.window_rules.get_mut(at)) {
            [rule.app, rule.class] = typed;
        }
    }

    /// The rule that is open, and where it is on the list.
    fn opened(&self) -> Option<(usize, &Rule)> {
        let at = VIEW.with_borrow(|view| view.rule)?;
        Some((at, self.draft.window_rules.get(at)?))
    }

    /// Opens a rule in place of the list, or with none, goes back to the list, to the rule that was open;
    /// `picked` is the window it was made for. What it matches is told among the windows that are open now.
    fn open_rule(&mut self, at: Option<usize>, picked: Option<(String, String)>) {
        let last = self.draft.window_rules.len().saturating_sub(1);
        VIEW.with_borrow_mut(|view| {
            let cursor = match at {
                Some(_) => Some(0),
                None => view.rule.map(|was| FIRST_RULE + was.min(last)),
            };
            view.rule = at;
            // Back on the list, the rule that was open is in view.
            let scroll = cursor.filter(|_| at.is_none()).map_or(0, |row| (row + 1).saturating_sub(view.visible()));
            (view.cursor, view.scroll, view.scroll_y) = (cursor, scroll, scroll as f64 * ROW as f64);
        });
        self.picked = picked;
        if at.is_some() {
            self.look_at_windows();
        }
        self.show_rule();
    }

    /// Notes the apps and window classes of the windows that are open, as tiler sees them: all but its own. Tests never look at the user's.
    fn look_at_windows(&mut self) {
        if !cfg!(test) {
            let desktops = super::Desktops::new();
            let open = window::top_level_windows().into_iter().filter(|&hwnd| window::is_top_level_visible(hwnd, &desktops) && !window::is_own(hwnd));
            self.open_windows = open.map(|hwnd| (window::process_name(hwnd), window::class_name(hwnd))).collect();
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
            Field::Theme => ("Theme", "theme".into(), Value::Choice(lower(&draft.theme))),
            Field::ThemeColor(i) => ("ThemeColor", THEME_COLORS[i].0.into(), Value::Color(*THEME_COLORS[i].1(&mut self.theme()))),
            Field::ThemeLength(i) => ("ThemeLength", THEME_LENGTHS[i].0.into(), Value::Choice(THEME_LENGTHS[i].1(&mut self.theme()).to_string())),
            Field::Corners => ("OutlineCorners", "outline corners".into(), Value::Choice(lower(CORNERS.iter().find(|c| c.0 == draft.outline_corners).map_or("", |c| c.2)))),
            Field::Accent => ("AccentColor", "accent color".into(), Value::Choice(ACCENTS[accent(&draft)].0.into())),
            Field::Color(i) => (COLORS[i].0, lower(COLORS[i].1), Value::Color(*COLORS[i].2(&mut draft))),
            Field::Binding(i) => {
                let binding = draft.keybindings[i].1.as_ref();
                let value = Value::Keys { text: binding.map_or(String::new(), |b| lower(&keys::keys_label(&b.keys))), direct: binding.is_some_and(|b| b.is_direct_mode) };
                ("", lower(&Action::all()[i].label), value)
            }
            Field::Edit(Subject::Layout) => ("LayoutText", "layout as text".into(), button("edit")),
            Field::Edit(Subject::Theme) => ("ThemeText", "theme as text".into(), button("edit")),
            Field::File(subject) => (if subject == Subject::Layout { "LayoutFile" } else { "ThemeFile" }, "file".into(), Value::Link(self.file(subject).display().to_string())),
            Field::New(Subject::Layout) => ("NewLayout", "copy it to a layout of your own".into(), button("copy")),
            Field::New(Subject::Theme) => ("NewTheme", "copy it to a theme of your own".into(), button("copy")),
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
            // The grid page's displays, grids and picture: what they show is drawn, not said.
            Field::Display => ("Display", "display".into(), Value::None),
            Field::Grid => ("Grid", "grid".into(), Value::None),
            Field::Cell => ("Cell", "cell".into(), Value::None),
            Field::CellShare(part) => {
                let share = self.chosen().map_or(0, |(grid, column, row)| grid.share(column, (part == 1).then_some(row)));
                let cells = self.cells();
                let number = self.chosen().and_then(|(_, column, row)| cells.iter().position(|cell| (cell.column, cell.row) == (column, row))).map_or(0, |at| at + 1);
                // As it is seen: on an upright display a column is a row, and its share is a height.
                let (name, what) = [[("RowHeight", "height"), ("CellWidth", "width")], [("ColumnWidth", "width"), ("CellHeight", "height")]][self.sideways() as usize][part.min(1)];
                (name, format!("{what} of cell {number}"), Value::Choice(format!("{share}%")))
            }
            Field::Import(0) => ("Import", "everything in it".into(), sure("import")),
            Field::Import(part) => ("Import", format!("only {}", PAGES[(part - 1).min(PAGES.len() - 1)]), sure("import")),
            Field::Rule(at) => {
                let rule = &self.draft.window_rules[at];
                ("Rule", matches_text(&rule.app, &rule.class), Value::Rule { on: rule.on, does: DOES[rule.does as usize].2.into() })
            }
            Field::PickWindow => ("PickWindow", "for a window you click".into(), button("pick a window")),
            Field::AddRule => ("AddRule", "by typing what it matches".into(), button("add a rule")),
            // As the list says it, but an app is named as one: "app explorer" next to "class Progman".
            Field::Match => {
                let said = |(app, class): &(String, String)| if app.is_empty() { matches_text(app, class) } else { format!("app {}", matches_text(app, class)) };
                let chosen = self.match_choices().and_then(|choices| self.matched(&choices).map(|now| said(&choices[now])));
                ("Match", "match".into(), Value::Choice(chosen.unwrap_or("as typed".into())))
            }
            Field::Pattern(0) => ("App", "app".into(), Value::Typed),
            Field::Pattern(_) => ("Class", "window class".into(), Value::Typed),
            Field::Does => ("Does", "what tiler does".into(), Value::Choice(self.opened().map_or("", |(_, rule)| DOES[rule.does as usize].2).into())),
            Field::RuleOn => ("RuleOn", "use this rule".into(), Value::Toggle(self.opened().is_some_and(|(_, rule)| rule.on))),
            Field::Place => ("Place", "place in the list".into(), Value::Choice(format!("{} of {}", self.opened().map_or(0, |(at, _)| at) + 1, self.draft.window_rules.len()))),
            Field::RemoveRule => ("RemoveRule", "remove this rule".into(), button("remove")),
            Field::DragKeys => {
                let text = if draft.drag_modifier.is_empty() { String::new() } else { lower(&keys::keys_label(&draft.drag_modifier)) + " + drag" };
                ("DragModifier", "drag a window from anywhere".into(), Value::Keys { text, direct: false })
            }
            Field::Preset => ("Preset", "keys as in".into(), Value::Choice(self.preset().map_or("your own".into(), |preset| lower(PRESETS[preset].name)))),
            // Where it goes, as seen from the step that is open: on, back, or out of the tour.
            Field::Step(to) => {
                let step = VIEW.with_borrow(|view| view.step);
                let (label, does) = match TOUR.get(to) {
                    None if step == 0 => ("skip it, and use tiler as it comes".to_string(), "skip"),
                    None => ("that's all: go to home".into(), "finish"),
                    Some(_) if step == 0 => ("take the tour".into(), "start"),
                    Some(next) if to > step => (format!("next: {}", next.0), "next"),
                    Some(before) => (format!("back: {}", before.0), "back"),
                };
                ("Step", label, button(does))
            }
            // What each opens, as it is now.
            Field::Door(page) => match page {
                KEYS => {
                    let hotkey = draft.activation_hotkey.as_ref().map(keys::keys_label).or(draft.activate_on_caps_lock.then(|| "Caps Lock".into()));
                    ("DoorKeys", "change the keys".into(), Value::Link(hotkey.map_or("no hotkey yet".into(), |hotkey| lower(&hotkey))))
                }
                GRID => ("DoorGrid", "shape a grid".into(), Value::Link(self.grid().map_or("none".into(), |grid| grid.label(!self.sideways())))),
                RULES => ("DoorRules", "add a rule".into(), Value::Link(match self.draft.window_rules.len() {
                    0 => "none yet".into(),
                    1 => "1 rule".into(),
                    rules => format!("{rules} rules"),
                })),
                WELCOME => ("DoorTour", "take the tour".into(), Value::Link(format!("{} steps", TOUR.len() - 1))),
                _ => ("DoorTheme", "pick a theme".into(), Value::Link(lower(&draft.theme))),
            },
            // Made with the about page (see `rows`).
            Field::About(_) => ("", String::new(), Value::None),
        };
        let help = match field {
            Field::Policy => LAYOUTS.iter().position(|l| l.0 == draft.layout).map_or(OWN_LAYOUT_HELP, |i| POLICY_HELP[i]),
            Field::Binding(_) => KEYS_HELP,
            Field::Preset if self.preset().is_some() => PRESETS[self.preset().unwrap_or(0)].help,
            _ => HELP.iter().find(|h| h.0 == name).map_or("", |h| h.1),
        };
        let depends = DEPENDS.iter().find(|depends| depends.0 == name);
        let mut row = Row { field, label, value, help, nested: depends.is_some_and(|depends| !ELSEWHERE.contains(&depends.0)), enabled: depends.is_none_or(|depends| depends.1(&draft)), armed };
        // What is about the layout, the theme or the code as a whole stands under the row that names it.
        match field {
            Field::Edit(_) | Field::File(_) | Field::New(_) => row.nested = true,
            // Nothing to undo about what is as it came, and nothing to import where no code is.
            Field::Reset(subject) => (row.nested, row.enabled) = (true, self.changed(subject)),
            Field::Import(_) => (row.nested, row.enabled) = (true, self.shared.is_some()),
            // Waiting for a window to be clicked; one rule has no other place to go.
            Field::PickWindow => row.armed = VIEW.with_borrow(|view| view.picking),
            Field::Place => row.enabled = self.draft.window_rules.len() > 1,
            _ => {}
        }
        row
    }

    /// Which preset the keys of the draft are, if they are one.
    fn preset(&self) -> Option<usize> {
        PRESETS.iter().position(|preset| preset.keybindings() == self.draft.keybindings)
    }

    /// The rows of a page.
    fn rows(&self, page: usize) -> Vec<Row> {
        let named = |names: &[&'static str]| -> Vec<Row> {
            let field = |name: &&'static str| match *name {
                "Autostart" => Some(Field::Autostart),
                "Activation" => Some(Field::Activation),
                "Policy" => Some(Field::Policy),
                "OutlineCorners" => Some(Field::Corners),
                "AccentColor" => Some(Field::Accent),
                "Theme" => Some(Field::Theme),
                "LayoutText" => Some(Field::Edit(Subject::Layout)),
                "LayoutFile" => Some(Field::File(Subject::Layout)),
                "NewLayout" => Some(Field::New(Subject::Layout)),
                "ResetLayout" => Some(Field::Reset(Subject::Layout)),
                "ThemeText" => Some(Field::Edit(Subject::Theme)),
                "ThemeFile" => Some(Field::File(Subject::Theme)),
                "NewTheme" => Some(Field::New(Subject::Theme)),
                "ResetTheme" => Some(Field::Reset(Subject::Theme)),
                "DragModifier" => Some(Field::DragKeys),
                "Preset" => Some(Field::Preset),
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
            // The ways into the settings, under what the page itself shows.
            HOME => [Field::Heading("set it up"), Field::Door(KEYS), Field::Door(GRID), Field::Door(RULES), Field::Door(THEME), Field::Door(WELCOME)].map(|field| self.row(field)).into(),
            // What the step offers, and under it the ways on, back and out.
            WELCOME => {
                let step = VIEW.with_borrow(|view| view.step).min(TOUR.len() - 1);
                let ways = if step == 0 { vec![Field::Step(1), Field::Step(TOUR.len())] } else { vec![Field::Heading("the tour"), Field::Step(step + 1), Field::Step(step - 1)] };
                named(TOUR[step].2).into_iter().chain(ways.into_iter().map(|field| self.row(field))).collect()
            }
            // What the search box found, of every page: the pages by their names, then under the name of
            // each page what matches there in its name, in what it shows or in what the foot says of
            // it. What needs nothing of its page is changed here; the rest are ways there.
            SEARCH => {
                let query = self.text(self.edits[0]).to_lowercase();
                let found = |text: &str| query.split_whitespace().all(|word| text.to_lowercase().contains(word));
                let way = |field: Field, label: String, shown: Option<String>, help: &'static str| Row { field, label, value: Value::Link(shown.unwrap_or("go there".into())), help, nested: false, enabled: true, armed: false };
                let mut rows = Vec::new();
                if query.trim().is_empty() {
                    return rows;
                }
                let pages: Vec<usize> = (0..PAGES.len()).chain([ABOUT, WELCOME]).collect();
                let doors: Vec<Row> = pages.iter().filter(|&&page| found(page_name(page))).map(|&page| way(Field::Door(page), page_name(page).into(), None, PAGE_HELP)).collect();
                rows.extend((!doors.is_empty()).then(|| self.row(Field::Heading("pages"))).into_iter().chain(doors));
                for &page in pages.iter().filter(|&&page| page != WELCOME) {
                    let mut under = Vec::new();
                    for row in self.rows(page).into_iter().filter(|row| !matches!(row.field, Field::Heading(_))) {
                        let shown = match &row.value {
                            Value::Link(text) | Value::Keys { text, .. } | Value::Rule { does: text, .. } => Some(text.clone()),
                            _ => None,
                        };
                        // (Every keybinding says the same at the foot.)
                        let help = if matches!(row.field, Field::Binding(_)) { "" } else { row.help };
                        if found(&format!("{} {} {help}", row.label, shown.as_deref().unwrap_or_default())) {
                            under.push(if portable(row.field) { Row { nested: false, ..row } } else { way(row.field, row.label, shown, row.help) });
                        }
                    }
                    rows.extend((!under.is_empty()).then(|| self.row(Field::Heading(page_name(page)))).into_iter().chain(under));
                }
                rows
            }
            ABOUT => {
                let (mut rows, mut section) = (Vec::new(), "");
                for (at, (heading, label, value, _, help)) in facts().into_iter().enumerate() {
                    if heading != section {
                        section = heading;
                        rows.push(self.row(Field::Heading(heading)));
                    }
                    rows.push(Row { field: Field::About(at), label: label.into(), value: Value::Link(value), help, nested: false, enabled: true, armed: false });
                }
                rows
            }
            0 => named(GENERAL),
            LAYOUTS_PAGE => named(LAYOUT),
            THEME => named(APPEARANCE),
            EXPERIMENTS => named(EXPERIMENTAL),
            // In the order things are decided: which display, which grid, then its cells, and of the chosen
            // one the sizes that can change. With one display, tiling every display is the last row.
            GRID => {
                let (many, every) = (self.displays.len() > 1, named(GRID_SETTINGS));
                let (above, below) = if many { (every, Vec::new()) } else { (Vec::new(), every) };
                let fields = [Field::Grid, Field::Cell].into_iter().chain(self.sizes()).map(|field| self.row(field));
                many.then(|| self.row(Field::Display)).into_iter().chain(above).chain(fields).chain(below).collect()
            }
            SHARING => {
                let fields = [Field::Heading("export"), Field::Export, Field::Heading("import"), Field::Clipboard].into_iter().chain((0..PAGES.len()).map(Field::Import));
                fields.map(|field| self.row(field)).collect()
            }
            // The rule that is open, and what of the window it was made for it matches; or the list (see `FIRST_RULE`).
            RULES if VIEW.with_borrow(|view| view.rule).is_some() => {
                let fields = self.picked.as_ref().map(|_| Field::Match).into_iter().chain([Field::Pattern(0), Field::Pattern(1), Field::Does, Field::RuleOn, Field::Place, Field::RemoveRule]);
                fields.map(|field| self.row(field)).collect()
            }
            RULES => {
                let fields = [Field::Heading("new rule"), Field::PickWindow, Field::AddRule, Field::Heading("rules, the first that matches decides")];
                fields.into_iter().chain((0..self.draft.window_rules.len()).map(Field::Rule)).map(|field| self.row(field)).collect()
            }
            KEYS => {
                let mut rows = named(ACTIVATION);
                for (index, title) in keys::SECTIONS.into_iter().enumerate() {
                    rows.push(self.row(Field::Heading(title)));
                    let bindings = Action::all().iter().enumerate().filter(|(_, info)| info.action.section() == index);
                    rows.extend(bindings.map(|(i, _)| self.row(Field::Binding(i))));
                }
                rows
            }
            _ => Vec::new(),
        }
    }

    /// Dresses the window in the theme of the draft, which it previews: its palette, which the title
    /// bar and the edit controls take too (light or dark), and its font.
    fn dress(&self) {
        let draft = self.theme();
        let family = draft.text_font.clone().unwrap_or_else(|| window::font_family(draft.mono).to_string());
        theme::ink::set(&draft.palette);
        let (scale, dressed) = VIEW.with_borrow(|view| (view.scale, view.palette == draft.palette && view.family == family));
        if dressed {
            return;
        }
        // Greyscale smoothing (4), as the text painted around them has.
        let font = unsafe { CreateFontW(-((13.0 * scale).round() as i32), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 4, 0, wide(&family).as_ptr()) } as isize;
        VIEW.with_borrow_mut(|view| (view.palette, view.family) = (draft.palette, family));
        let dark = !theme::ink::light(bg());
        unsafe {
            for (attribute, value) in [(DWMWA_USE_IMMERSIVE_DARK_MODE, dark as u32), (DWMWA_CAPTION_COLOR, colorref(bg())), (DWMWA_TEXT_COLOR, colorref(muted())), (DWMWA_BORDER_COLOR, colorref(rule()))] {
                DwmSetWindowAttribute(self.hwnd, attribute as u32, &value as *const u32 as *const _, 4);
            }
            for edit in self.edits {
                SendMessageW(edit, WM_SETFONT, font as WPARAM, 1);
                // Scroll bars to go with it.
                SetWindowTheme(edit, wide(if dark { "DarkMode_Explorer" } else { "Explorer" }).as_ptr(), null());
            }
            DeleteObject(self.font.replace(font) as _);
        }
    }

    /// Brings what is shown up to date with the draft.
    fn refresh(&self) {
        self.dress();
        let (page, editor) = VIEW.with_borrow(|view| (view.page, view.editor()));
        let subject = Self::subject(page);
        // The grid of the chosen display as it is drawn, for that display as it is. One of its cells is
        // the chosen one: the first to take a window, until another is clicked. (Not while the mouse
        // holds something there: what it holds is what is drawn.)
        let area = self.display().work_area;
        let (display, last) = ((area.width().max(1), area.height().max(1)), self.displays.len() - 1);
        let (grid, cells) = if page == GRID { (self.grid(), self.cells()) } else { (None, Vec::new()) };
        VIEW.with_borrow_mut(|view| {
            (view.display, view.sideways, view.screen) = (display, display.0 >= display.1, view.screen.min(last));
            if view.grab.is_none() {
                let there = |at: &(usize, usize)| cells.iter().any(|cell| (cell.column, cell.row) == *at);
                view.selected = view.selected.filter(there).or(cells.first().map(|cell| (cell.column, cell.row)));
                (view.grid, view.cells) = (grid, cells);
            }
        });
        // Every display with the lines of its grid, every grid as it would split the chosen one up, and
        // the tools, with why they cannot be used where they cannot.
        let screens = self.displays.iter().filter(|_| page == GRID).map(|d| {
            let cells = self.draft.grid_for(&d.id).map_or(Vec::new(), |grid| grid.preview(d.work_area).into_iter().map(|cell| cell.rect).collect());
            Screen { bounds: d.bounds, cells, label: d.label.to_lowercase(), tiled: self.tiled(d) }
        });
        let gallery = (0..=self.draft.grids.len()).filter(|_| page == GRID).map(|number| self.thumb(number)).collect();
        let (screens, buttons) = (screens.collect(), if page == GRID { TOOLS.map(|tool| self.button(tool)).into() } else { Vec::new() });
        let in_use = self.draft.grid_number(&self.display().id) as usize;
        VIEW.with_borrow_mut(|view| (view.screens, view.gallery, view.in_use, view.buttons) = (screens, gallery, in_use, buttons));
        // The license, on the about page, is kept in no file of the user's, and is only to be read (0xCF: EM_SETREADONLY).
        let (rows, path) = (self.rows(page), if page == ABOUT { String::new() } else { self.file(subject).display().to_string() });
        unsafe { SendMessageW(self.edits[3], 0xCF, (page == ABOUT) as WPARAM, 0) };
        // A rule that is open is named by its place, and what it matches is told under it.
        let open = self.opened().filter(|_| page == RULES).map(|(at, _)| at);
        let title = if page == ABOUT { "the MIT license".into() } else { open.map_or_else(|| self.editor_title(subject), |at| format!("rule {} of {}", at + 1, self.draft.window_rules.len())) };
        let note = open.map_or(String::new(), |at| rule_note(&self.draft.window_rules, at, &self.open_windows));
        // Home says how a command is given, and what dragging does, as the start-up pop-up does.
        let first_steps = crate::app::startup_rows(&self.draft).split_off(1).into_iter().map(|(keys, does)| (keys.to_lowercase(), does)).collect();
        VIEW.with_borrow_mut(|view| {
            (view.editor_title, view.editor_path, view.reset_armed, view.rule_note, view.first_steps) = (title, path, self.armed == Some(Armed::Everything), note, first_steps);
            let step = TOUR[view.step.min(TOUR.len() - 1)];
            view.tour = [step.0.into(), format!("step {} of {}", view.step, TOUR.len() - 1), step.1.into()];
            view.rows = rows;
            view.cursor = view.cursor.filter(|&c| c < view.rows.len());
            view.scroll = view.scroll.min(view.rows.len().saturating_sub(view.visible()));
            view.clock.tick(); // the page marker or the highlight may have somewhere to go
        });
        self.place_edits();
        for (edit, shown) in self.edits.iter().zip([true, open.is_some(), open.is_some(), editor]) {
            unsafe { ShowWindow(*edit, if shown { SW_SHOW } else { SW_HIDE }) };
        }
        unsafe { InvalidateRect(self.hwnd, null(), 0) };
    }

    fn status(&self, text: &str) {
        VIEW.with_borrow_mut(|view| view.status = text.to_string());
    }

    /// The other commands that have the same keys as this one, direct or not: after the hotkey, those
    /// keys would do both, the first one listed and the direct one.
    fn conflicts(&self, index: usize) -> Vec<usize> {
        let normalized = |b: &Keybinding| b.keys.iter().map(|&k| keys::normalize(k)).collect::<BTreeSet<_>>();
        let Some(mine) = self.draft.keybindings[index].1.as_ref().map(normalized) else { return Vec::new() };
        let others = self.draft.keybindings.iter().enumerate().filter(|(i, (_, b))| *i != index && b.as_ref().map(normalized).as_ref() == Some(&mine));
        others.map(|(i, _)| i).collect()
    }

    /// Makes a keybinding direct, or not; it says why where it cannot be.
    fn make_direct(&mut self, action: usize) -> Option<String> {
        let binding = self.draft.keybindings[action].1.as_mut();
        match binding {
            None => Some(NO_KEYS_YET.into()),
            Some(binding) if !binding.is_direct_mode && !settings::can_be_direct(&binding.keys) => Some(format!("It can't be direct: {}.", direct_needs())),
            Some(binding) => {
                binding.is_direct_mode = !binding.is_direct_mode;
                None
            }
        }
    }

    /// Writes settings.json and the autostart entry. Tests must never touch the user's real ones.
    fn persist(&self) -> std::io::Result<()> {
        if cfg!(test) {
            return Ok(());
        }
        if self.draft != self.saved {
            self.draft.save()?;
        }
        if self.autostart != self.saved_autostart {
            window::set_autostart(self.autostart);
        }
        Ok(())
    }

    /// Saves what changed since the last time; `Some` with the settings to put into effect.
    fn apply(&mut self) -> Option<Settings> {
        if self.draft == self.saved && self.autostart == self.saved_autostart {
            return None;
        }
        if let Err(error) = self.persist() {
            self.status(&format!("Couldn't save settings.json: {error}"));
            return None;
        }
        (self.saved, self.saved_autostart) = (self.draft.clone(), self.autostart);
        self.status("Saved.");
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

    /// The theme of the draft before its style sheet is applied.
    fn base_theme(&self) -> Theme {
        Theme::from_settings(&self.draft, theme::accent_of(&self.draft, window::accent_color()), window::is_dark_mode(), theme::rounded(&self.draft, window::has_rounded_corners()))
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

    /// Every display that is connected; one of the usual size where the system names none.
    fn read_displays(&mut self) {
        self.displays = window::displays();
        if self.displays.is_empty() {
            let area = Rect::new(0, 0, 1920, 1080);
            self.displays.push(Display { name: String::new(), id: String::new(), label: String::new(), bounds: area, work_area: area, scaling: 1.0, refresh_rate: 60, primary: true });
        }
    }

    /// The display whose grid the grid page shows.
    fn display(&self) -> &Display {
        &self.displays[VIEW.with_borrow(|view| view.screen).min(self.displays.len() - 1)]
    }

    /// The display the settings window is on, else the main one.
    fn window_display(&self) -> usize {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe { GetWindowRect(self.hwnd, &mut r) };
        let center = Point::new((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        self.displays.iter().position(|d| d.bounds.contains(center)).or(self.displays.iter().position(|d| d.primary)).unwrap_or(0)
    }

    /// Whether windows are tiled on this display.
    fn tiled(&self, display: &Display) -> bool {
        self.draft.multi_monitor_support || display.primary
    }

    /// What the foot of the window says of the page while there is nothing else to say.
    fn idle(&self) -> &'static str {
        match VIEW.with_borrow(|view| view.page) {
            HOME => HOME_HELP,
            ABOUT => ABOUT_HELP,
            SEARCH => SEARCH_HELP,
            WELCOME => TOUR_HELP,
            RULES => RULES_HELP,
            GRID => GRID_HELP,
            SHARING => SHARING_HELP,
            _ => IDLE,
        }
    }

    /// Whether the chosen display is wider than it is high: its columns are side by side.
    fn sideways(&self) -> bool {
        let area = self.display().work_area;
        area.width() >= area.height()
    }

    /// The grid the chosen display uses, if it uses one.
    fn grid(&self) -> Option<Grid> {
        self.draft.grid_for(&self.display().id)
    }

    /// The cells of the chosen display's grid, in the order windows are put into them.
    fn cells(&self) -> Vec<Cell> {
        let area = self.display().work_area;
        self.grid().map_or(Vec::new(), |grid| grid.preview(Rect::new(0, 0, area.width().max(1), area.height().max(1))))
    }

    /// The chosen display's grid, and the cell of it that is chosen in the picture.
    fn chosen(&self) -> Option<(Grid, usize, usize)> {
        let (grid, (column, row)) = (self.grid()?, VIEW.with_borrow(|view| view.selected)?);
        (row < grid.columns().get(column)?.rows().len()).then_some((grid, column, row))
    }

    /// The rows of the chosen cell's size that can be changed, its width first: on an upright display
    /// that is its share of its column, and its height is its column's share.
    fn sizes(&self) -> Vec<Field> {
        let Some((grid, column, _)) = self.chosen() else { return Vec::new() };
        let (columns, rows) = (grid.columns().len(), grid.columns()[column].rows().len());
        let parts = if self.sideways() { [(0, columns), (1, rows)] } else { [(1, rows), (0, columns)] };
        parts.into_iter().filter(|&(_, count)| count > 1).map(|(part, _)| Field::CellShare(part)).collect()
    }

    /// A grid of the list (0 for none) as the gallery shows it, for the chosen display.
    fn thumb(&self, number: usize) -> Thumb {
        let (display, area) = (self.display(), self.display().work_area);
        let grid = self.draft.grids.get(number.wrapping_sub(1));
        let cells = grid.map_or(Vec::new(), |grid| grid.preview(Rect::new(0, 0, area.width().max(1), area.height().max(1))).into_iter().map(|cell| cell.rect).collect());
        let others = self.displays.iter().enumerate().filter(|(_, d)| d.id != display.id && self.draft.grid_number(&d.id) as usize == number).map(|(at, _)| at + 1).collect();
        let help = match (grid, self.draft.grid_number(&display.id) as usize == number) {
            (None, true) => NO_GRID_HERE.into(),
            (None, false) => NONE_HELP.into(),
            (Some(grid), true) => format!("The grid on this display: {}.", grid.label(!self.sideways())),
            (Some(grid), false) => format!("Puts this grid on this display: {}.", grid.label(!self.sideways())),
        };
        Thumb { cells, others, help }
    }

    /// Changes the chosen display's grid, wherever else it is used.
    fn edit_grid(&mut self, change: impl FnOnce(&mut Grid)) {
        let at = (self.draft.grid_number(&self.display().id) as usize).wrapping_sub(1);
        if let Some(grid) = self.draft.grids.get_mut(at) {
            change(grid);
        }
    }

    /// What a tool of the grid page is called, and what the foot of the window says it does.
    fn tool_text(&self, tool: Tool) -> (&'static str, &'static str) {
        let (sideways, second) = (self.sideways(), matches!(tool, Tool::AddRight | Tool::AddBelow) as usize);
        match tool {
            Tool::AddLeft | Tool::AddRight if sideways => ADD_COLUMN[second],
            Tool::AddLeft | Tool::AddRight => ADD_CELL[2 + second],
            Tool::AddAbove | Tool::AddBelow if sideways => ADD_CELL[second],
            Tool::AddAbove | Tool::AddBelow => ADD_ROW[second],
            Tool::DeleteCell => DELETE_CELL,
            Tool::NewGrid if self.grid().is_none() => FIRST_GRID[!sideways as usize],
            Tool::NewGrid => NEW_GRID,
            Tool::EvenOut => EVEN_OUT,
            Tool::DeleteGrid => DELETE_GRID,
        }
    }

    /// A tool of the grid page as it is shown: what it does, and why it cannot be used now, where it cannot.
    fn button(&self, tool: Tool) -> Button {
        let (label, help) = self.tool_text(tool);
        let tried = self.work(tool, &mut self.draft.clone(), &mut VIEW.with_borrow(|view| view.selected));
        Button { label: label.into(), help: help.into(), why: tried.err().unwrap_or_default().into() }
    }

    /// Does what a tool of the grid page does to `draft`, with `selected` the chosen cell: what there
    /// is to say about it, or why it cannot be done. Whether it can is known by trying it on copies.
    fn work(&self, tool: Tool, draft: &mut Settings, selected: &mut Option<(usize, usize)>) -> Result<Option<&'static str>, &'static str> {
        let display = self.display();
        let at = (draft.grid_number(&display.id) as usize).wrapping_sub(1);
        match tool {
            Tool::NewGrid if draft.grids.len() >= settings::MOST_GRIDS => return Err(ALL_GRIDS),
            Tool::NewGrid => {
                draft.grids.push(draft.grids.get(at).copied().unwrap_or_else(usual_grid));
                self.choose(draft, draft.grids.len() as i32);
                return Ok(Some(NEW_GRID_NOTE));
            }
            Tool::DeleteGrid if at < draft.grids.len() => {
                draft.remove_grid(at);
                return Ok(Some(DELETED_GRID));
            }
            _ => {}
        }
        let grid = draft.grids.get_mut(at).ok_or(NO_GRID)?;
        if tool == Tool::EvenOut {
            grid.even();
            return Ok(None);
        }
        let (column, row) = selected.filter(|&(column, row)| grid.columns().get(column).is_some_and(|c| row < c.rows().len())).ok_or(NO_CELL)?;
        let (sideways, columns, rows) = (self.sideways(), grid.columns().len(), grid.columns()[column].rows().len());
        let most = |of_cells: bool| MOST[of_cells as usize + if sideways { 0 } else { 2 }];
        if tool == Tool::DeleteCell {
            if !grid.remove(column, row) {
                return Err(LAST_CELL);
            }
            // The one that got its room is the chosen one now.
            *selected = Some(if rows == 1 { (column.saturating_sub(1), 0) } else { (column, row.saturating_sub(1)) });
            return Ok(Some(DELETED_CELL));
        }
        // The new cell is the chosen one; across the columns, there is room for so many of them.
        let across = matches!(tool, Tool::AddLeft | Tool::AddRight) == sideways;
        match add_beside(grid, (column, row), tool, sideways) {
            Some(new) => {
                *selected = Some(new);
                Ok(None)
            }
            None if across && columns >= MOST_COLUMNS => Err(most(false)),
            None if !across && rows >= MOST_ROWS => Err(most(true)),
            None => Err(TOO_SMALL),
        }
    }

    /// Uses a tool of the grid page, whichever way in it was asked for: what there is to say about it.
    fn use_tool(&mut self, tool: Tool) -> Option<String> {
        let (mut draft, mut selected) = (self.draft.clone(), VIEW.with_borrow(|view| view.selected));
        match self.work(tool, &mut draft, &mut selected) {
            Ok(note) => {
                self.draft = draft;
                VIEW.with_borrow_mut(|view| view.selected = selected);
                note.map(String::from)
            }
            Err(why) => Some(why.into()),
        }
    }

    /// The menu of the grid page: the chosen cell's tools and the grid's, or the grid's alone, greyed
    /// where they cannot be used now, with the keys that do the same; their ids are one past their
    /// places in `TOOLS`.
    fn menu_items(&self, cell: bool) -> Vec<(usize, String, bool)> {
        let keys = ["\tCtrl+Left", "\tCtrl+Right", "\tCtrl+Up", "\tCtrl+Down", "\tDel", "", "", ""];
        let tools = TOOLS.iter().zip(keys).enumerate().skip(if cell { 0 } else { 5 });
        tools.map(|(at, (&tool, key))| {
            let button = self.button(tool);
            let mut label = button.label;
            label.replace_range(..1, &label[..1].to_uppercase());
            (at + 1, label + key, button.why.is_empty())
        }).collect()
    }

    /// Shows the menu of the grid page, at the mouse or at the chosen cell, and uses what is chosen from it.
    fn menu(&mut self, which: u32) -> Option<String> {
        let cell = which & 1 != 0;
        let items = self.menu_items(cell);
        let mut menu: Vec<MenuItem> = items.iter().map(|(id, label, enabled)| Some((*id, label.as_str(), false, *enabled))).collect();
        if cell {
            menu.insert(5, None);
        }
        let mut at = POINT { x: 0, y: 0 };
        unsafe {
            if which & 2 != 0 {
                // At the chosen cell, or the grid in use.
                let wanted = VIEW.with_borrow(|view| if cell { view.selected.map(|(column, row)| Hit::Cell(column, row)) } else { Some(Hit::Grid(view.in_use)) });
                let place = VIEW.with_borrow(|view| view.hits.iter().find(|hit| Some(hit.1) == wanted).map_or(view.picture, |hit| hit.0));
                at = POINT { x: place.center().x, y: place.center().y };
                ClientToScreen(self.hwnd, &mut at);
            } else {
                GetCursorPos(&mut at);
            }
        }
        TOOLS.get(super::menu(self.hwnd, &menu, at).wrapping_sub(1)).and_then(|&tool| self.use_tool(tool))
    }

    /// Puts the chosen display on a grid. The other displays keep theirs, though they had the main
    /// display's until now: only a display that has not been seen yet starts with that.
    fn choose(&self, draft: &mut Settings, number: i32) {
        for other in self.displays.iter().filter(|other| !other.id.is_empty()) {
            draft.display_grids.entry(other.id.clone()).or_insert(draft.grid);
        }
        let display = self.display();
        draft.choose_grid(&display.id, display.primary, number);
    }

    /// The grids as they are: what Ctrl+Z on the grid page goes back to.
    fn grids(&self) -> Grids {
        (self.draft.grids.clone(), self.draft.grid, self.draft.display_grids.clone())
    }

    /// "Also used on display 1.": the other displays that use the chosen one's grid, if any do.
    fn also_used(&self) -> Option<String> {
        let (id, number) = (&self.display().id, self.draft.grid_number(&self.display().id));
        let others: Vec<String> = self.displays.iter().enumerate().filter(|(_, d)| d.id != *id && number > 0 && self.draft.grid_number(&d.id) == number).map(|(at, _)| (at + 1).to_string()).collect();
        match others.as_slice() {
            [] => None,
            [one] => Some(format!("Also used on display {one}.")),
            [first @ .., last] => Some(format!("Also used on displays {} and {last}.", first.join(", "))),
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
                Subject::Layout => layout::built_in(&self.draft.layout).is_some_and(|built_in| built_in.trim() != self.layout_text.trim()),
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
            Subject::Layout => format!("the {} layout as text", LAYOUTS.iter().find(|l| l.0 == self.draft.layout).map_or(self.draft.layout.as_str(), |l| l.1).to_lowercase()),
            Subject::Theme => format!("the {} theme as text", self.draft.theme.to_lowercase()),
        }
    }

    /// Puts the layout, or the theme, all of it, into the editor as text: as it is stored, whatever was
    /// typed there.
    fn show_source(&self) {
        let text = match VIEW.with_borrow(|view| view.page) {
            LAYOUTS_PAGE => self.layout_text.clone(),
            // Its paragraphs as the box wraps them, not as the file does.
            ABOUT => LICENSE.replace("\r\n", "\n").split("\n\n").map(|paragraph| paragraph.split_whitespace().collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("\n\n"),
            _ => self.theme().to_css(None),
        };
        unsafe { SetWindowTextW(self.edits[3], wide(&text.replace("\r\n", "\n").replace('\n', "\r\n")).as_ptr()) };
    }

    /// Takes what was typed in the editor as the layout or the theme (0xB8: EM_GETMODIFY); true if
    /// there was anything. A layout that cannot be read stays in the editor, and what is wrong with it
    /// is the error. A theme is read onto its base, so that what the text leaves out is as the base has it.
    fn apply_text(&mut self, subject: Subject) -> Result<bool, String> {
        if unsafe { SendMessageW(self.edits[3], 0xB8, 0, 0) } == 0 {
            return Ok(false);
        }
        let text = self.text(self.edits[3]).replace("\r\n", "\n");
        match subject {
            Subject::Layout => {
                layout::Rules::parse(&text, &Self::other_layout)?;
                self.store_layout(text);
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
                self.store_layout(self.layout_text.clone());
            }
            Subject::Theme => {
                // All of it, said outright: the font too.
                let mut theme = self.theme();
                theme.text_font.get_or_insert_with(|| window::font_family(theme.mono).to_string());
                self.draft.theme = name.clone();
                self.store_theme(&theme);
            }
        }
        format!("Copied to \"{name}\", in use now. To rename it, rename its file.")
    }

    /// Undoes what was changed about a layout or a theme that is built in; deletes one of the user's own.
    fn undo(&mut self, subject: Subject) -> String {
        let (own, name) = (self.own(subject), if subject == Subject::Layout { self.draft.layout.clone() } else { self.draft.theme.clone() });
        let _ = Self::keep(self.file(subject), "");
        match subject {
            Subject::Layout => {
                if own {
                    self.draft.layout = LAYOUTS[0].0.to_string();
                }
                self.read_layout();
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
        if own { format!("Deleted \"{name}\".") } else { format!("{name} is as it came.") }
    }

    /// The settings as a code, on the clipboard. What is the user's own goes along: the sheet of
    /// the theme, and a layout that is not as built in.
    fn export(&mut self) -> String {
        self.read_css();
        if !cfg!(test) {
            self.read_layout();
        }
        let sheet = Some(self.css.as_str()).filter(|css| !css.is_empty());
        let layout = self.changed(Subject::Layout).then_some(self.layout_text.as_str());
        let code = self.draft.export(sheet, layout);
        unsafe {
            SetWindowTextW(self.edits[4], wide(&code).as_ptr());
            // Tests leave the clipboard alone. 0xB1: EM_SETSEL, here all of it.
            if !cfg!(test) {
                SendMessageW(self.edits[4], 0xB1, 0, -1);
                SendMessageW(self.edits[4], WM_COPY, 0, 0);
            }
        }
        self.look_at_clipboard();
        format!("Copied a code of {} characters. Paste it to someone, or import it in another tiler.", code.len())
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
        let Some((mut from, sheet, layout)) = self.shared.clone() else { return "There's no tiler code on the clipboard any more.".into() };
        let page = part.wrapping_sub(1);
        if part == 0 {
            self.draft = from.clone();
        } else {
            // What the page lists, and the settings its rows stand in for.
            let names: &[&str] = [GENERAL, LAYOUT, GRID_SETTINGS, APPEARANCE, ACTIVATION, &[], EXPERIMENTAL][page.min(EXPERIMENTS)];
            let listed = |name: &str| names.contains(&name) || page == THEME && BEHIND_THE_THEME.contains(&name);
            FLAGS.iter().filter(|flag| listed(flag.0)).for_each(|flag| *flag.2(&mut self.draft) = *flag.2(&mut from));
            NUMBERS.iter().filter(|number| listed(number.0)).for_each(|number| *number.2(&mut self.draft) = *number.2(&mut from));
            COLORS.iter().filter(|color| listed(color.0)).for_each(|color| *color.2(&mut self.draft) = *color.2(&mut from));
        }
        if part == 0 || page == LAYOUTS_PAGE {
            self.draft.layout = from.layout.clone();
            // A layout that cannot be read is left behind: it is then as it is here.
            match layout.filter(|text| layout::Rules::parse(text, &Self::other_layout).is_ok()) {
                Some(text) => self.store_layout(text),
                None => {
                    if !self.own(Subject::Layout) {
                        let _ = Self::keep(layout::path(&self.draft.layout), "");
                    }
                    self.read_layout();
                }
            }
        }
        if part == 0 || page == THEME {
            (self.draft.theme, self.draft.outline_corners) = (from.theme.clone(), from.outline_corners);
            match sheet {
                Some(sheet) => {
                    let _ = Self::keep(theme::path(&self.draft.theme), &sheet);
                    self.css = sheet;
                }
                None if !self.own_theme() => {
                    let _ = Self::keep(theme::path(&self.draft.theme), "");
                    self.css.clear();
                }
                None => self.read_css(),
            }
        }
        if page == GRID {
            // What the displays here chose was chosen from the list there was.
            (self.draft.grids, self.draft.grid, self.draft.display_grids) = (from.grids.clone(), from.grid, Default::default());
        }
        if part == 0 || page == KEYS {
            (self.draft.activation_hotkey, self.draft.keybindings, self.draft.drag_modifier) = (from.activation_hotkey.clone(), from.keybindings.clone(), from.drag_modifier.clone());
        }
        if part == 0 || page == RULES {
            self.draft.window_rules = from.window_rules.clone();
            self.open_rule(None, None);
        }
        self.theme_changed = true;
        if part == 0 { "Imported everything.".into() } else { format!("Imported the {} settings.", PAGES[page.min(PAGES.len() - 1)]) }
    }

    /// Another layout as text, for one that uses it. Tests never look at the user's.
    fn other_layout(name: &str) -> Option<String> {
        if cfg!(test) { layout::built_in(name).map(String::from) } else { layout::source(name) }
    }

    /// Reads the draft's layout as text. Tests never look at the user's.
    fn read_layout(&mut self) {
        let name = &self.draft.layout;
        self.layout_text = Self::other_layout(name).unwrap_or_default();
    }

    /// Writes a file of the user's (a theme, a layout), or removes it where there is nothing to keep. Not in tests.
    fn keep(path: std::path::PathBuf, text: &str) -> std::io::Result<()> {
        let gone = |e: std::io::Error| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) };
        if cfg!(test) {
            Ok(())
        } else if text.is_empty() {
            std::fs::remove_file(&path).or_else(gone)
        } else {
            std::fs::create_dir_all(path.parent().unwrap_or(&path)).and_then(|_| std::fs::write(&path, text))
        }
    }

    /// Makes `text` (which was read without fault) the draft's layout and stores it: a layout that is
    /// built in has a file only while it is not as built in.
    fn store_layout(&mut self, text: String) {
        let as_built = layout::built_in(&self.draft.layout).is_some_and(|built_in| built_in.trim() == text.trim());
        let stored = Self::keep(layout::path(&self.draft.layout), if as_built { "" } else { &text });
        (self.layout_text, self.theme_changed) = (text, true);
        self.status(&stored.map_or_else(|error| format!("Couldn't save the layout: {error}"), |_| "Saved.".into()));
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
        self.status(&stored.map_or_else(|error| format!("Couldn't save the theme: {error}"), |_| "Saved.".into()));
        self.show_source();
    }

    /// The eyedropper: the next click, wherever it lands, picks that window for a new rule. A window over
    /// every display that is as good as invisible takes the click, so that it does nothing else.
    fn pick(&mut self) {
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
            VIEW.with_borrow_mut(|view| view.picking = true);
            ShowWindow(picker, SW_SHOW);
            SetForegroundWindow(picker);
        }
    }

    /// The eyedropper is back, with a window or without: a new rule for it goes at the top of the list,
    /// open. What there is to say about it.
    pub(super) fn picked(&mut self, hwnd: isize) -> &'static str {
        if hwnd == 0 {
            return CANCELLED;
        }
        let (app, class) = (window::process_name(hwnd), window::class_name(hwnd));
        match picked_rule(window::is_own(hwnd), &app, &class) {
            Ok(rule) => {
                self.draft.window_rules.insert(0, rule);
                // What of the window to match is asked where there is a choice.
                let both = !app.is_empty() && !class.is_empty();
                self.open_rule(Some(0), both.then_some((app, class)));
                PICKED
            }
            Err(why) => why,
        }
    }

    /// Moves a rule up (-1) or down (1) the list; the rule that is open, or the cursor on the list, goes with it.
    fn move_rule(&mut self, at: usize, by: isize) {
        let to = at.saturating_add_signed(by);
        if to == at || to >= self.draft.window_rules.len() {
            return;
        }
        self.draft.window_rules.swap(at, to);
        VIEW.with_borrow_mut(|view| match view.rule {
            Some(_) => view.rule = Some(to),
            None => {
                view.cursor = Some(FIRST_RULE + to);
                view.scroll = view.scroll.clamp((FIRST_RULE + to + 1).saturating_sub(view.visible()), FIRST_RULE + to);
            }
        });
    }

    /// Takes a rule off the list, for Ctrl+Z to bring back; from the rule itself, back to the list.
    fn remove_rule(&mut self, at: usize) -> Option<String> {
        if at >= self.draft.window_rules.len() {
            return None;
        }
        self.removed.push((at, self.draft.window_rules.remove(at)));
        if VIEW.with_borrow(|view| view.rule).is_some() {
            self.open_rule(None, None);
        } else {
            // The cursor stays on its row: the rule after it now, or the last.
            let rows = FIRST_RULE + self.draft.window_rules.len();
            VIEW.with_borrow_mut(|view| view.cursor = view.cursor.map(|row| row.min(rows - 1)).filter(|&row| row >= FIRST_RULE));
        }
        Some(REMOVED.to_string())
    }

    /// What the "match" row offers for the window the open rule was made for: its app, its window class, both.
    fn match_choices(&self) -> Option<[(String, String); 3]> {
        let (app, class) = self.picked.clone()?;
        Some([(app.clone(), String::new()), (String::new(), class.clone()), (app, class)])
    }

    /// Which of those the open rule has, if it has one of them.
    fn matched(&self, choices: &[(String, String)]) -> Option<usize> {
        let (_, rule) = self.opened()?;
        choices.iter().position(|(app, class)| *app == rule.app && *class == rule.class)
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
                self.read_layout();
            }
            Field::Theme => {
                let names = theme::names();
                self.draft.theme = names[turn(names.iter().position(|name| *name == self.draft.theme).unwrap_or(0), names.len())].clone();
                self.read_css();
                self.show_source();
            }
            Field::ThemeColor(i) if step == 0 => {
                let mut theme = self.theme();
                if let Some(color) = self.pick_color(*THEME_COLORS[i].1(&mut theme)) {
                    *THEME_COLORS[i].1(&mut theme) = color;
                    self.store_theme(&theme);
                }
            }
            Field::ThemeLength(i) => {
                let mut theme = self.theme();
                let length = THEME_LENGTHS[i].1(&mut theme);
                *length = (*length + if step < 0 { -1 } else { 1 }).clamp(0, THEME_LENGTHS[i].2);
                self.store_theme(&theme);
            }
            Field::Display => {
                let next = turn(VIEW.with_borrow(|view| view.screen), self.displays.len());
                VIEW.with_borrow_mut(|view| (view.screen, view.selected) = (next, None));
                self.status(self.idle());
            }
            Field::Grid => {
                let (mut draft, number) = (self.draft.clone(), turn(self.draft.grid_number(&self.display().id) as usize, self.draft.grids.len() + 1));
                self.choose(&mut draft, number as i32);
                self.draft = draft;
            }
            Field::Cell => {
                // Through the cells, in the order windows are put into them.
                let cells = self.cells();
                let at = self.chosen().and_then(|(_, column, row)| cells.iter().position(|cell| (cell.column, cell.row) == (column, row)));
                if let Some(next) = cells.get(at.map_or(0, |at| turn(at, cells.len().max(1)))) {
                    VIEW.with_borrow_mut(|view| view.selected = Some((next.column, next.row)));
                }
            }
            Field::CellShare(part) => {
                // A hundredth of the whole at a time.
                if let Some((_, column, row)) = self.chosen() {
                    self.edit_grid(|grid| grid.nudge(column, (part == 1).then_some(row), 10 * step as i64));
                }
            }
            Field::Corners => self.draft.outline_corners = CORNERS[turn(CORNERS.iter().position(|c| c.0 == self.draft.outline_corners).unwrap_or(0), CORNERS.len())].0,
            Field::Accent => {
                let (_, system, custom) = ACCENTS[turn(accent(&self.draft), ACCENTS.len())];
                (self.draft.system_accent_color, self.draft.override_accent_color) = (system, custom);
            }
            Field::Color(color) if step == 0 => {
                let now = *COLORS[color].2(&mut self.draft);
                if let Some(picked) = self.pick_color(now) {
                    *COLORS[color].2(&mut self.draft) = picked;
                }
            }
            // Through the presets; keys that were none of them wait after the last, to come back to.
            Field::Preset => {
                let now = self.preset();
                if now.is_none() {
                    self.own_keys = Some(self.draft.keybindings.clone());
                }
                let next = turn(now.unwrap_or(PRESETS.len()), PRESETS.len() + self.own_keys.is_some() as usize);
                self.draft.keybindings = PRESETS.get(next).map_or_else(|| self.own_keys.clone().unwrap_or_default(), |preset| preset.keybindings());
            }
            Field::Binding(_) | Field::Activation | Field::DragKeys if step == 0 => {
                keys::capture_keys(true);
                VIEW.with_borrow_mut(|view| view.capturing = Some(field));
            }
            // What a rule of the list does, or the rule that is open.
            Field::Rule(_) | Field::Does => {
                let at = if let Field::Rule(at) = field { Some(at) } else { self.opened().map(|(at, _)| at) };
                if let Some(rule) = at.and_then(|at| self.draft.window_rules.get_mut(at)) {
                    rule.does = DOES[turn(rule.does as usize, DOES.len())].0;
                }
            }
            Field::RuleOn => {
                if let Some(rule) = VIEW.with_borrow(|view| view.rule).and_then(|at| self.draft.window_rules.get_mut(at)) {
                    rule.on = !rule.on;
                }
            }
            // Where nothing of the window it was made for is matched yet, the arrows start at either end.
            Field::Match => {
                if let (Some(choices), Some(at)) = (self.match_choices(), VIEW.with_borrow(|view| view.rule)) {
                    let now = self.matched(&choices).unwrap_or(if step < 0 { 0 } else { choices.len() - 1 });
                    let (app, class) = choices[turn(now, choices.len())].clone();
                    (self.draft.window_rules[at].app, self.draft.window_rules[at].class) = (app, class);
                    self.show_rule();
                }
            }
            Field::Place if step != 0 => {
                if let Some((at, _)) = self.opened() {
                    self.move_rule(at, step);
                }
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
        // What is typed in the boxes of a rule is that rule's: what it matches is told as the user types,
        // and saved when they leave the box.
        self.take_typed();
        if (event, argument) == (EV_TYPED, 0) {
            self.refresh();
            return ConfigOutcome::Nothing;
        }
        let (page, editing) = VIEW.with_borrow(|view| (view.page, view.editor()));
        let subject = Self::subject(page);
        // They may have been edited elsewhere. (Tests write no files: what they changed is only here.)
        if !cfg!(test) && !editing {
            match page {
                THEME => self.read_css(),
                LAYOUTS_PAGE => self.read_layout(),
                _ => {}
            }
        }
        // What was clicked once and waits to be clicked again waits no longer, unless this is that click.
        let armed = self.armed.take();
        // Coming back to the window, the displays may be others.
        if event == EV_LOOK && !cfg!(test) {
            self.read_displays();
        }
        let (before, display) = (self.grids(), self.display().id.clone());
        // Something to say about what was done, in place of "saved".
        let mut note: Option<String> = None;
        match (event, field) {
            // What the search found that is changed on its own page: a click on it, or a key for it, goes there.
            (EV_PRIMARY | EV_BACK | EV_ON | EV_CLEAR | EV_DIRECT, Some(field)) if page == SEARCH && !portable(field) => return self.go_to(field),
            // The search box changed, or the keyboard came to it: what it finds is shown while it holds
            // something, and the page that was open comes back once it holds nothing.
            (EV_SEARCH, _) => {
                let typed = !self.text(self.edits[0]).trim().is_empty();
                if typed != (page == SEARCH) {
                    if typed {
                        self.back = page;
                    }
                    return self.on_event(EV_NAV, if typed { SEARCH } else { self.back } as u32);
                }
                // What is found is another list now.
                if page == SEARCH {
                    VIEW.with_borrow_mut(|view| (view.cursor, view.scroll, view.scroll_y) = (None, 0, 0.0));
                }
            }
            // Esc on what was found: the box is emptied, and the page that was open comes back.
            (EV_EDIT, _) if page == SEARCH => {
                unsafe {
                    SetWindowTextW(self.edits[0], wide("").as_ptr());
                    SetFocus(self.hwnd);
                }
                return self.on_event(EV_NAV, self.back as u32);
            }
            // The tour goes to another step, which comes in from the side it is on, as a page does; or
            // it ends, at home.
            (EV_PRIMARY, Some(Field::Step(to))) => {
                if to >= TOUR.len() {
                    return self.on_event(EV_NAV, HOME as u32);
                }
                VIEW.with_borrow_mut(|view| {
                    (view.shift, view.fade, view.apart) = (if to > view.step { PAGE_SLIDE } else { -PAGE_SLIDE }, 0.0, if to == 0 { 100.0 } else { 0.0 });
                    (view.step, view.cursor, view.scroll, view.scroll_y) = (to, None, 0, 0.0);
                });
            }
            // What cannot be undone is done at the second click.
            (EV_PRIMARY, Some(field @ (Field::Reset(_) | Field::Import(_)))) if armed != Some(Armed::Row(field)) => {
                self.armed = Some(Armed::Row(field));
                note = Some(match field {
                    Field::Reset(subject) if self.own(subject) => "Click again to delete it. This can't be undone.".to_string(),
                    Field::Reset(_) => "Click again to undo everything you changed about it.".to_string(),
                    Field::Import(0) => "Click again to replace all your settings with what the code holds.".to_string(),
                    Field::Import(part) => format!("Click again to replace your {} settings with what the code holds.", PAGES[(part - 1).min(PAGES.len() - 1)]),
                    _ => String::new(),
                });
            }
            (EV_PRIMARY, Some(Field::Reset(subject))) => note = Some(self.undo(subject)),
            (EV_PRIMARY, Some(Field::Import(part))) => note = Some(self.import(part)),
            // The rules page: a rule is opened, made, turned on or off, moved, removed and brought back.
            (EV_PRIMARY, Some(Field::Rule(at))) => self.open_rule(Some(at), None),
            (EV_PRIMARY, Some(Field::PickWindow)) => {
                self.pick();
                note = Some(PICKING.into());
            }
            (EV_PRIMARY, Some(Field::AddRule)) => {
                self.draft.window_rules.insert(0, Rule { app: String::new(), class: String::new(), does: Does::NeverTile, on: true });
                self.open_rule(Some(0), None);
                // Shown first, to take the keyboard.
                self.refresh();
                unsafe { SetFocus(self.edits[1]) };
                note = Some(ADDED.into());
            }
            // Into the box, after what it holds (0xB1: EM_SETSEL).
            (EV_PRIMARY, Some(Field::Pattern(part))) => unsafe {
                let edit = self.edits[1 + part.min(1)];
                SetFocus(edit);
                SendMessageW(edit, 0xB1, i32::MAX as WPARAM, i32::MAX as LPARAM);
            },
            (EV_DIRECT, Some(Field::Rule(at))) => self.draft.window_rules[at].on ^= true,
            (EV_PRIMARY, Some(Field::RemoveRule)) | (EV_CLEAR, Some(_)) if page == RULES => {
                let at = if let Some(Field::Rule(at)) = field { Some(at) } else { self.opened().map(|(at, _)| at) };
                note = at.and_then(|at| self.remove_rule(at));
            }
            (EV_ORDER, _) => {
                let at = match VIEW.with_borrow(|view| view.rows.get(argument as usize >> 1).map(|row| row.field)) {
                    Some(Field::Rule(at)) => Some(at),
                    _ => self.opened().map(|(at, _)| at),
                };
                if let Some(at) = at {
                    self.move_rule(at, if argument & 1 == 1 { 1 } else { -1 });
                }
            }
            (EV_UNDO, _) if page == RULES => {
                note = Some(match self.removed.pop() {
                    Some((at, rule)) => {
                        let at = at.min(self.draft.window_rules.len());
                        self.draft.window_rules.insert(at, rule);
                        VIEW.with_borrow_mut(|view| match view.rule {
                            Some(open) => view.rule = Some(open + (open >= at) as usize),
                            None => view.cursor = Some(FIRST_RULE + at),
                        });
                        RESTORED
                    }
                    None => "Nothing to undo.",
                }
                .to_string());
            }
            (EV_EDIT, _) if page == RULES => self.open_rule(None, None),
            (EV_LOOK, _) if page == RULES => self.look_at_windows(),
            // A cell was chosen in the picture, or the grid was given another shape there.
            (EV_GRID, _) => {
                if let Some(edited) = VIEW.with_borrow_mut(|view| view.edited.take()) {
                    self.edit_grid(|grid| *grid = edited);
                }
            }
            (EV_TOOL, _) => note = TOOLS.get(argument as usize).and_then(|&tool| self.use_tool(tool)),
            (EV_CHOOSE, _) if argument as usize <= self.draft.grids.len() => {
                let mut draft = self.draft.clone();
                self.choose(&mut draft, argument as i32);
                self.draft = draft;
            }
            (EV_MENU, _) => note = self.menu(argument),
            (EV_DISPLAY, _) if (argument as usize) < self.displays.len() => {
                VIEW.with_borrow_mut(|view| (view.screen, view.selected) = (argument as usize, None));
                self.status(self.idle());
            }
            (EV_UNDO, _) => {
                let redoing = argument == 1;
                let state = if redoing { self.redo.pop() } else { self.undo.pop() };
                note = Some(match state {
                    Some(state) => {
                        let now = self.grids();
                        (self.draft.grids, self.draft.grid, self.draft.display_grids) = state;
                        if redoing { self.undo.push(now) } else { self.redo.push(now) }
                        if redoing { "Redone. Ctrl+Z undoes it again." } else { "Undone. Ctrl+Y redoes it." }
                    }
                    None if redoing => "Nothing to redo.",
                    None => "Nothing to undo.",
                }
                .to_string());
            }
            (EV_PRIMARY, Some(Field::Export)) => note = Some(self.export()),
            (EV_PRIMARY, Some(Field::Clipboard)) => {
                self.look_at_clipboard();
                note = Some(if self.shared.is_some() { "Found a code. Choose what to take from it." } else { "There's no tiler code on the clipboard. Copy one, then click here again." }.to_string());
            }
            (EV_LOOK, _) if page == SHARING => self.look_at_clipboard(),
            (EV_PRIMARY, Some(Field::New(subject))) => note = Some(self.copy_as_new(subject)).filter(|note| !note.is_empty()),
            (EV_PRIMARY, Some(Field::File(subject))) => super::reveal(&self.file(subject)),
            (EV_FILE, _) => super::reveal(&self.file(subject)),
            (EV_PRIMARY, Some(Field::Edit(_))) => {
                VIEW.with_borrow_mut(|view| view.editing = true);
                self.show_source();
                unsafe { SetFocus(self.edits[3]) };
                note = Some("Change the text, then apply. Back also applies; discard puts back what was there.".to_string());
            }
            (EV_EDIT, _) if editing && argument == 1 => {
                self.show_source();
                note = Some("Put back what was there.".to_string());
            }
            // Apply, and back, which applies as well: what cannot be read keeps the editor open.
            (EV_EDIT, _) if editing => match self.apply_text(subject) {
                Ok(applied) => {
                    if argument == 0 {
                        VIEW.with_borrow_mut(|view| view.editing = false);
                        unsafe { SetFocus(self.hwnd) };
                    }
                    note = applied.then(|| "Applied.".to_string());
                }
                Err(problem) => note = Some(sentence(&problem)),
            },
            (EV_NAV, _) => {
                // Leaving the editor is going back from it: what cannot be read keeps the page.
                let stays = editing.then(|| self.apply_text(subject).err()).flatten();
                note = stays.as_ref().map(|problem| format!("{} Put it right or discard it first.", sentence(problem)));
                let page = if stays.is_some() { page } else { (argument as usize).min(WELCOME) };
                if page == SHARING {
                    self.look_at_clipboard();
                }
                // The grid page opens on the display the window is on.
                let here = self.window_display();
                VIEW.with_borrow_mut(|view| {
                    if page == GRID && view.page != GRID {
                        (view.screen, view.selected) = (here, None);
                    }
                    if page != view.page {
                        // The page comes in from the side of the list it was chosen on; home with its logo put together.
                        (view.shift, view.fade) = (if nav_y(page) > nav_y(view.page) { PAGE_SLIDE } else { -PAGE_SLIDE }, 0.0);
                        view.apart = if page == HOME || page == WELCOME { 100.0 } else { 0.0 };
                        // (Another page starts at its top: nothing scrolls there. The tour starts at its welcome.)
                        (view.cursor, view.scroll, view.scroll_y, view.editing, view.step) = (None, 0, 0.0, false, 0);
                    }
                    view.page = page;
                    // Out of a rule that is open, to the list or another page.
                    if view.rule.take().is_some() {
                        view.cursor = None;
                    }
                });
                self.picked = None;
                self.status(self.idle());
            }
            (EV_PRIMARY, Some(Field::Door(page))) => return self.on_event(EV_NAV, page as u32),
            (EV_PRIMARY, Some(Field::About(at))) => match facts().into_iter().nth(at).map(|fact| fact.3) {
                Some(Opens::License) => {
                    VIEW.with_borrow_mut(|view| view.editing = true);
                    self.show_source();
                    unsafe { SetFocus(self.edits[3]) };
                }
                // A web page opens in the browser, as a file does in its program. Not from a test.
                Some(Opens::Web(url)) if !cfg!(test) => super::open_path(Path::new(&url)),
                Some(Opens::Path(path)) if !cfg!(test) => super::open_path(&path),
                _ => {}
            },
            // The arrows make a keybinding direct, or not, as a click on "direct" does.
            (EV_DIRECT | EV_BACK | EV_ON, Some(Field::Binding(action))) => note = self.make_direct(action),
            (EV_PRIMARY, Some(field)) => self.change(field, 0),
            (EV_BACK, Some(field)) => self.change(field, -1),
            (EV_ON, Some(field)) => self.change(field, 1),
            (EV_CLEAR, Some(Field::Binding(action))) => self.draft.keybindings[action].1 = None,
            (EV_CLEAR, Some(Field::Activation)) => self.draft.activation_hotkey = None,
            (EV_CLEAR, Some(Field::DragKeys)) => self.draft.drag_modifier.clear(),
            (EV_PICKED, _) => {
                let hwnd = VIEW.with_borrow_mut(|view| std::mem::take(&mut view.picked));
                note = Some(self.picked(hwnd).into());
            }
            (EV_RESET, _) if armed != Some(Armed::Everything) => {
                self.armed = Some(Armed::Everything);
                note = Some("Click again to reset every setting and key. Your themes and layouts stay.".to_string());
            }
            (EV_RESET, _) => {
                self.draft = Settings::default();
                self.read_css();
                self.read_layout();
                self.open_rule(None, None);
                note = Some("Every setting and key is as it came.".to_string());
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
            _ => {} // the search box changed, a text box was left, the window came to the front, or the row is gone
        }
        // A change made to the grids on their page can be taken back; one made elsewhere (a reset, an
        // import) starts afresh. The list is shared: a grid that is changed is changed wherever it is used.
        let after = self.grids();
        if after != before && event != EV_UNDO {
            if page == GRID {
                let at = (self.draft.grid_number(&display) as usize).wrapping_sub(1);
                let reshaped = before.0.len() == after.0.len() && before.0.get(at) != after.0.get(at) && self.display().id == display;
                if let Some(also) = self.also_used().filter(|_| reshaped) {
                    note = Some(note.map_or(also.clone(), |note| format!("{note} {also}")));
                }
                self.undo.push(before);
                self.redo.clear();
            } else {
                (self.undo, self.redo) = (Vec::new(), Vec::new());
            }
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

    /// Opens the page a setting is on (a door, the page it opens), with the cursor on the setting and
    /// the setting in view.
    fn go_to(&mut self, field: Field) -> ConfigOutcome {
        let page = match field {
            Field::Door(page) => Some(page),
            _ => (0..PAGES.len()).chain([ABOUT]).find(|&page| self.rows(page).iter().any(|row| row.field == field)),
        };
        let Some(page) = page else { return ConfigOutcome::Nothing };
        let outcome = self.on_event(EV_NAV, page as u32);
        VIEW.with_borrow_mut(|view| {
            view.cursor = view.rows.iter().position(|row| row.field == field);
            let last = view.rows.len().saturating_sub(view.visible());
            view.scroll = view.cursor.map_or(0, |row| row.saturating_sub(view.visible() / 2)).min(last);
            view.clock.tick();
        });
        unsafe { InvalidateRect(self.hwnd, null(), 0) };
        outcome
    }

    /// The key combination asked for with the main action of a keybinding or of the activation hotkey arrived.
    /// Keys that cannot work there, or would do two things at once, are not taken, and the foot says why;
    /// keys another command had are taken from it.
    pub fn on_captured(&mut self, keys: BTreeSet<Key>) -> ConfigOutcome {
        // Either side will do for a modifier.
        let normalized: BTreeSet<Key> = keys.iter().map(|&k| keys::normalize(k)).collect();
        let hotkey = self.draft.activation_hotkey.clone().unwrap_or_default();
        let note = match VIEW.with_borrow_mut(|view| view.capturing.take()) {
            Some(Field::Binding(action)) if action < self.draft.keybindings.len() => {
                let is_direct_mode = self.draft.keybindings[action].1.as_ref().is_some_and(|b| b.is_direct_mode);
                if normalized == hotkey {
                    Some(IS_HOTKEY.to_string())
                } else if is_direct_mode && !settings::can_be_direct(&normalized) {
                    Some(format!("The keys didn't change: {}.", direct_needs()))
                } else {
                    self.draft.keybindings[action].1 = Some(Keybinding { keys, is_direct_mode });
                    let taken = self.conflicts(action);
                    for &other in &taken {
                        self.draft.keybindings[other].1 = None;
                    }
                    let names: Vec<String> = taken.iter().map(|&other| Action::all()[other].label.clone()).collect();
                    (!names.is_empty()).then(|| format!("Saved. {} had these keys, and {} none now.", names.join(" and "), if names.len() > 1 { "have" } else { "has" }))
                }
            }
            Some(Field::Activation) => {
                let bound = self.draft.keybindings.iter().position(|(_, b)| b.as_ref().is_some_and(|b| b.keys.iter().map(|&k| keys::normalize(k)).collect::<BTreeSet<_>>() == normalized));
                if !settings::is_activation(&normalized) {
                    Some(format!("The hotkey didn't change: it needs Ctrl, Alt, Shift or {} together with one other key.", super::SUPER_KEY))
                } else if normalized == self.draft.drag_modifier {
                    Some(HOTKEY_DRAGS.to_string())
                } else if let Some(bound) = bound {
                    Some(format!("The hotkey didn't change: {} has those keys.", Action::all()[bound].label))
                } else {
                    self.draft.activation_hotkey = Some(normalized);
                    None
                }
            }
            Some(Field::DragKeys) => {
                if !normalized.iter().all(|&k| keys::is_modifier(k)) {
                    Some(drag_needs())
                } else if normalized.contains(&keys::LSHIFT) {
                    Some(DRAG_SHIFT.to_string())
                } else if normalized == hotkey {
                    Some(IS_HOTKEY.to_string())
                } else {
                    self.draft.drag_modifier = normalized;
                    None
                }
            }
            _ => return ConfigOutcome::Nothing,
        };
        let outcome = self.apply().map_or(ConfigOutcome::Nothing, |settings| ConfigOutcome::Saved { settings: Box::new(settings), close: false });
        if let Some(note) = note {
            self.status(&note);
            VIEW.with_borrow_mut(|view| view.notice = true);
        }
        self.refresh();
        outcome
    }

    /// The window as it is painted, edit controls and all, though it is not on screen.
    #[cfg(test)]
    pub(super) fn picture(&self) -> Option<Bitmap> {
        let mut client = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe { GetClientRect(self.hwnd, &mut client) };
        let mut canvas = Canvas::new(client.right, client.bottom)?;
        VIEW.with_borrow_mut(|view| paint(view, &mut canvas));
        let canvas = Bitmap::of(&canvas)?;
        for &edit in self.edits.iter().filter(|&&edit| unsafe { GetWindowLongW(edit, GWL_STYLE) } as u32 & WS_VISIBLE != 0) {
            unsafe {
                let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                GetWindowRect(edit, &mut r);
                MapWindowPoints(null_mut(), self.hwnd, &mut r as *mut RECT as *mut POINT, 2);
                SetViewportOrgEx(canvas.dc, r.left, r.top, null_mut());
                SendMessageW(edit, WM_PRINT, canvas.dc as WPARAM, (PRF_CLIENT | PRF_NONCLIENT | PRF_ERASEBKGND) as LPARAM);
                SetViewportOrgEx(canvas.dc, 0, 0, null_mut());
            }
        }
        Some(canvas)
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

    /// Where in the window a cell of the picture of the grid is (or, with no row, the line
    /// after a column), as a mouse message says it.
    #[cfg(test)]
    pub(super) fn spot(&self, column: usize, row: Option<usize>) -> LPARAM {
        self.spot_of(row.map_or(Hit::Line(column, None), |row| Hit::Cell(column, row)))
    }

    /// Where in the window something that can be clicked is, as a mouse message says it: its middle.
    #[cfg(test)]
    pub(super) fn spot_of(&self, wanted: Hit) -> LPARAM {
        let r = self.place_of(wanted);
        ((((r.top + r.bottom) / 2) << 16) | ((r.left + r.right) / 2)) as LPARAM
    }

    /// Where in the window something that can be clicked was painted.
    #[cfg(test)]
    pub(super) fn place_of(&self, wanted: Hit) -> Rect {
        VIEW.with_borrow(|view| view.hits.iter().find(|hit| hit.1 == wanted).map(|hit| hit.0)).expect("it is in the window")
    }

    /// The id of the display the grid page shows.
    #[cfg(test)]
    pub(super) fn shown(&self) -> String {
        self.display().id.clone()
    }

    /// Puts these displays in place of those that are connected.
    #[cfg(test)]
    pub(super) fn set_displays(&mut self, displays: Vec<Display>) {
        self.displays = displays;
        self.refresh();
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
    use crate::render::settings::{FOOT, HELP_END};

    /// The accent colour row offers one choice for each way the two settings behind it can be: each pair
    /// of them reads as the choice that gives the same colour, and each choice writes a pair that reads
    /// back as itself.
    #[test]
    fn the_accent_choice_follows_its_settings() {
        let with = |(system, custom)| Settings { system_accent_color: system, override_accent_color: custom, custom_accent_color: 0x654321, ..Settings::default() };
        for flags in [(false, false), (true, false), (false, true), (true, true)] {
            let (_, system, custom) = ACCENTS[accent(&with(flags))];
            assert_eq!(theme::accent_of(&with(flags), Some(0x123456)), theme::accent_of(&with((system, custom)), Some(0x123456)), "{flags:?}");
        }
        for (i, &(_, system, custom)) in ACCENTS.iter().enumerate() {
            assert_eq!(i, accent(&with((system, custom))));
        }
        // The three give three different colours where the theme does not use the system's.
        let colors: std::collections::BTreeSet<u32> = ACCENTS.iter().map(|&(_, system, custom)| theme::accent_of(&with((system, custom)), Some(0x123456))).collect();
        assert_eq!(3, colors.len());
    }

    /// The foot of the window has room for two lines of about fifty characters.
    #[test]
    fn help_fits_its_place() {
        let tools = ADD_COLUMN.into_iter().chain(ADD_ROW).chain(ADD_CELL).chain([DELETE_CELL, NEW_GRID, FIRST_GRID[0], FIRST_GRID[1], EVEN_OUT, DELETE_GRID]).map(|tool| tool.1);
        // The longest name a grid can have, in what the gallery says of it.
        let long = Grid::of(&[(1, vec![1]), (1, vec![1, 1]), (3, vec![1; 4]), (1, vec![1; 4]), (1, vec![1; 4]), (1, vec![1; 4])]).label(false);
        let grids = [format!("Puts this grid on this display: {long}."), format!("The grid on this display: {long}.")];
        let notes = [NO_GRID, NO_CELL, LAST_CELL, TOO_SMALL, ALL_GRIDS, NEW_GRID_NOTE, DELETED_CELL, DELETED_GRID, "Deleted the cell. Ctrl+Z brings it back. Also used on displays 1, 3 and 4.", NO_GRID_HERE, NONE_HELP];
        let rules = [RULES_HELP, PICKING, PICKED, CANCELLED, OWN_WINDOW, NO_NAME, ADDED, REMOVED, RESTORED];
        // What the keys page says of keys it won't take or took from another command, the longest there can be.
        let longest = Action::all().iter().map(|info| info.label.as_str()).max_by_key(|label| label.len()).unwrap_or_default();
        let keys = [format!("The keys didn't change: {}.", direct_needs()), format!("It can't be direct: {}.", direct_needs()), drag_needs(), format!("Saved. {longest} had these keys, and has none now."), format!("The hotkey didn't change: {longest} has those keys.")];
        let about = facts().into_iter().map(|fact| fact.4);
        let home = [HOME_HELP, ABOUT_HELP, SEARCH_HELP, TOUR_HELP, IS_HOTKEY, DRAG_SHIFT, HOTKEY_DRAGS, NO_KEYS_YET, crate::render::settings::CREDIT_HELP].into_iter().chain(PRESETS.iter().map(|preset| preset.help));
        let texts = HELP.iter().map(|help| help.1).chain(POLICY_HELP).chain([KEYS_HELP, OWN_LAYOUT_HELP, IDLE, GRID_HELP, SHARING_HELP]).chain(tools).chain(notes).chain(MOST).chain(rules).chain(home).chain(about).chain(keys.iter().chain(&grids).map(String::as_str));
        assert_eq!(None, texts.clone().filter(|text| text.chars().count() > 96).max_by_key(|text| text.len()));
        // Two lines as they are drawn, in the system's text and monospaced fonts at the usual scales.
        let mut over = Vec::new();
        for (mono, scale) in [false, true].into_iter().flat_map(|mono| [1.0, 1.25, 1.5].map(|scale| (mono, scale))) {
            let font = crate::render::Font { family: window::font_family(mono).into(), size: (13.0f64 * scale).round() as f32, bold: false };
            let at = |x: i32| (x as f64 * scale).round() as i32;
            for text in texts.clone() {
                let (lines, apart) = crate::render::wrapped(&font, text, at(HELP_END) - at(LEFT));
                if lines > 2 || lines as i32 * apart > at(HEIGHT - 6) - at(FOOT + 10) {
                    over.push(format!("{} x{scale}: {text}", font.family));
                }
            }
        }
        assert!(over.is_empty(), "{over:#?}");
        // And every row that is listed has one.
        for name in GENERAL.iter().chain(LAYOUT).chain(GRID_SETTINGS).chain(APPEARANCE).chain(ACTIVATION).chain(EXPERIMENTAL).filter(|name| **name != "Policy" && !name.starts_with('#')) {
            // The colours and lengths of a theme are numbered, and share what is said about them.
            assert!(HELP.iter().any(|help| help.0 == name.trim_end_matches(char::is_numeric)), "{name}");
        }
        // What depends on another setting is listed under one: not first on its page, nor right under a
        // heading. What hangs on one on another page is not indented.
        for (name, _) in DEPENDS.iter().filter(|depends| !ELSEWHERE.contains(&depends.0)) {
            let follows = |page: &&[&str]| page.windows(2).any(|pair| pair[1] == *name && !pair[0].starts_with('#'));
            assert!([GENERAL, LAYOUT, APPEARANCE].iter().any(follows), "{name}");
        }
    }

    /// Displays as a test has them: the first is the main one.
    fn displays(bounds: &[Rect]) -> Vec<Display> {
        let display = |(at, &bounds): (usize, &Rect)| Display { name: format!("\\\\.\\DISPLAY{}", at + 1), id: format!("display {}", at + 1), label: String::new(), bounds, work_area: bounds, scaling: 1.0, refresh_rate: 60, primary: at == 0 };
        bounds.iter().enumerate().map(display).collect()
    }

    /// The settings window (made, never shown) on the grid page, with these displays, the first chosen.
    fn grid_page(settings: &Settings, bounds: &[Rect]) -> ConfigWindow {
        let mut config = ConfigWindow::hidden(settings, 1.0);
        config.set_displays(displays(bounds));
        config.on_event(EV_NAV, GRID as u32);
        config.on_event(EV_DISPLAY, 0);
        config
    }

    /// Whether each tool of the grid page can be used now, in the order of `TOOLS`.
    fn usable() -> Vec<bool> {
        VIEW.with_borrow(|view| view.buttons.iter().map(|button| button.why.is_empty()).collect())
    }

    /// The chosen cell of the grid page.
    fn selected() -> Option<(usize, usize)> {
        VIEW.with_borrow(|view| view.selected)
    }

    /// Ctrl, held down or not, as the window procedure reads it. (A message cannot hold it down.)
    fn ctrl(down: bool) {
        unsafe {
            let mut keyboard = [0u8; 256];
            GetKeyboardState(keyboard.as_mut_ptr());
            keyboard[VK_CONTROL as usize] = if down { 0x80 } else { 0 };
            SetKeyboardState(keyboard.as_ptr());
        }
    }

    /// What the window procedure reports for these mouse messages, done as the application does it.
    fn clicked(config: &mut ConfigWindow, moves: &[(u32, LPARAM)]) {
        moves.iter().for_each(|&(message, at)| _ = unsafe { SendMessageW(config.hwnd, message, 0, at) });
        let events: Vec<UiEvent> = super::super::QUEUE.with_borrow_mut(|queue| queue.drain(..).filter_map(|msg| if let Msg::Ui(event) = msg { Some(event) } else { None }).collect());
        for UiEvent::Config(event, argument) in events {
            config.on_event(event, argument);
        }
        let _ = config.picture();
    }

    const WIDE: Rect = Rect::new(0, 0, 1920, 1080);
    const UPRIGHT: Rect = Rect::new(1920, 0, 3000, 1920);

    /// Each tool of the grid page does what it says, however it is asked for: the menu offers the same,
    /// greyed the same, with the keys that do it too, and a control of a cell is for that cell.
    #[test]
    fn the_grid_tools_do_what_they_say() {
        let settings = Settings { grid: 1, grids: vec![Grid::regular(2, 1, Wide::None, 50)], ..Settings::default() };
        let mut config = grid_page(&settings, &[WIDE, UPRIGHT]);
        let columns = |config: &ConfigWindow, display: &str| config.draft.grid_for(display).map(|grid| grid.columns().iter().map(|column| column.rows().len()).collect::<Vec<_>>());
        let labels = |items: Vec<(usize, String, bool)>| items.into_iter().map(|item| item.1).collect::<Vec<_>>();
        let menu = config.menu_items(true);
        assert_eq!((usable(), (1..=8).collect::<Vec<_>>()), (menu.iter().map(|item| item.2).collect(), menu.iter().map(|item| item.0).collect()));
        assert_eq!(["Add a column to the left\tCtrl+Left", "Add a column to the right\tCtrl+Right", "Add a cell above\tCtrl+Up", "Add a cell below\tCtrl+Down", "Delete cell\tDel"], labels(menu)[..5]);
        assert_eq!(vec!["New grid", "Even out", "Delete grid"], labels(config.menu_items(false)));
        // A column left of the first, a cell below that, one above the new one, and a column right of
        // the first: each new cell is the chosen one.
        VIEW.with_borrow_mut(|view| view.selected = Some((0, 0)));
        let mut done = Vec::new();
        for tool in [Tool::AddLeft, Tool::AddBelow, Tool::AddAbove, Tool::AddRight] {
            config.on_event(EV_TOOL, tool as u32);
            done.push((columns(&config, "display 1").unwrap(), selected().unwrap()));
        }
        assert_eq!(vec![(vec![1, 1, 1], (0, 0)), (vec![2, 1, 1], (0, 1)), (vec![3, 1, 1], (0, 1)), (vec![3, 1, 1, 1], (1, 0))], done);
        // A control of the cell the mouse is over is for that cell.
        let _ = config.picture();
        let fourth = config.spot(3, Some(0));
        clicked(&mut config, &[(WM_MOUSEMOVE, fourth)]);
        let below = config.spot_of(Hit::Tool(Tool::AddBelow, Some((3, 0))));
        clicked(&mut config, &[(WM_MOUSEMOVE, below), (WM_LBUTTONDOWN, below), (WM_LBUTTONUP, below)]);
        assert_eq!((Some(vec![3, 1, 1, 2]), Some((3, 1))), (columns(&config, "display 1"), selected()));
        // Delete, as the key has it: the cell beside takes its room. Display 2 uses this grid too, and the note says so.
        unsafe { SendMessageW(config.hwnd, WM_KEYDOWN, VK_DELETE as WPARAM, 0) };
        clicked(&mut config, &[]);
        assert_eq!((Some(vec![3, 1, 1, 1]), format!("{DELETED_CELL} Also used on display 2.")), (columns(&config, "display 1"), config.said()));
        config.on_event(EV_TOOL, Tool::EvenOut as u32);
        let grid = config.draft.grid_for("display 1").unwrap();
        assert_eq!([25, 25, 25, 25, 33], [grid.share(0, None), grid.share(1, None), grid.share(2, None), grid.share(3, None), grid.share(0, Some(0))]);
        // A grid of its own, on the main display: what a display not yet seen starts with too. Display 2
        // keeps the one it had.
        config.on_event(EV_TOOL, Tool::NewGrid as u32);
        assert_eq!((2, 2, 2, Some(grid)), (config.draft.grids.len(), config.draft.grid_number("display 1"), config.draft.grid, config.draft.grid_for("display 1")));
        assert_eq!((1, 2), (config.draft.grid_number("display 2"), config.draft.grid_number("not seen yet")));
        config.on_event(EV_TOOL, Tool::DeleteGrid as u32);
        assert_eq!((1, 0, 0), (config.draft.grids.len(), config.draft.grid_number("display 1"), config.draft.grid));
        // With no grid, only a new one can be made, and the others say why not.
        assert_eq!(vec![false, false, false, false, false, true, false, false], usable());
        assert_eq!(NO_GRID, VIEW.with_borrow(|view| view.buttons[0].why.clone()));
        // On an upright display left and right are along its columns: a cell beside this one, in its row,
        // as the menu says; above and below, a row.
        config.on_event(EV_DISPLAY, 1);
        VIEW.with_borrow_mut(|view| view.selected = Some((0, 0)));
        assert_eq!(["Add a cell to the left\tCtrl+Left", "Add a cell to the right\tCtrl+Right", "Add a row above\tCtrl+Up", "Add a row below\tCtrl+Down"], labels(config.menu_items(true))[..4]);
        config.on_event(EV_TOOL, Tool::AddRight as u32);
        assert_eq!((Some(vec![4, 1, 1, 1]), Some((0, 1))), (columns(&config, "display 2"), selected()));
        config.on_event(EV_TOOL, Tool::AddLeft as u32);
        assert_eq!((MOST[3].to_string(), Some(vec![4, 1, 1, 1])), (config.said(), columns(&config, "display 2")));
    }

    /// What cannot be done is greyed, says why, and is not done when it is asked for anyway; and the
    /// controls of a cell are only those that can be used.
    #[test]
    fn the_grid_tools_are_greyed_where_they_cannot_be_used() {
        let at = |grid: Grid, selected| {
            let mut settings = Settings { grid: 1, grids: vec![grid], ..Settings::default() };
            if selected == (9, 9) {
                settings.grids = vec![grid; settings::MOST_GRIDS];
            }
            let config = grid_page(&settings, &[WIDE]);
            VIEW.with_borrow_mut(|view| view.selected = Some(selected).filter(|at| *at != (9, 9)));
            config.refresh();
            (config, VIEW.with_borrow(|view| view.buttons.iter().map(|button| (button.why.is_empty(), button.why.clone())).collect::<Vec<_>>()))
        };
        // The last cell stays; Delete says to delete the grid instead.
        let (mut config, last) = at(Grid::regular(1, 1, Wide::None, 50), (0, 0));
        assert_eq!((false, LAST_CELL.to_string()), last[Tool::DeleteCell as usize]);
        config.on_event(EV_TOOL, Tool::DeleteCell as u32);
        assert_eq!((LAST_CELL.to_string(), 1), (config.said(), config.draft.grids[0].columns().len()));
        // Six columns, four cells in a column, twelve grids: no more, on either side.
        let (_, full) = at(Grid::regular(6, 1, Wide::None, 50), (0, 0));
        assert_eq!([(false, MOST[0].to_string()), (false, MOST[0].to_string())], [full[0].clone(), full[1].clone()]);
        assert_eq!((false, MOST[1].to_string()), at(Grid::regular(2, 4, Wide::None, 50), (0, 0)).1[Tool::AddAbove as usize]);
        assert_eq!((false, ALL_GRIDS.to_string()), at(Grid::regular(2, 1, Wide::None, 50), (9, 9)).1[Tool::NewGrid as usize]);
        // Halves of what is already small would be too small; that cell offers no control to the sides.
        let (config, thin) = at(Grid::of(&[(60, vec![1, 1]), (940, vec![1])]), (0, 0));
        assert_eq!((false, TOO_SMALL.to_string()), thin[Tool::AddLeft as usize]);
        let _ = config.picture();
        let offered = VIEW.with_borrow(|view| view.hits.iter().filter_map(|hit| if let Hit::Tool(tool, Some(_)) = hit.1 { Some(tool) } else { None }).collect::<Vec<_>>());
        assert!(!offered.contains(&Tool::AddLeft) && !offered.contains(&Tool::AddRight), "{offered:?}");
    }

    /// Every change made to the grids on their page is taken back by Ctrl+Z, one at a time, a display's
    /// choice too, and done again by Ctrl+Y; a change made after taking some back leaves nothing to do again.
    #[test]
    fn every_change_to_the_grids_can_be_undone() {
        let mut config = grid_page(&Settings::default(), &[WIDE, UPRIGHT]);
        config.on_event(EV_DISPLAY, 1);
        let mut states = vec![config.grids()];
        let mut change = |config: &mut ConfigWindow, event: usize, argument: u32| {
            config.on_event(event, argument);
            assert!(states.last() != Some(&config.grids()), "nothing changed: {event} {argument}");
            states.push(config.grids());
        };
        change(&mut config, EV_CHOOSE, 2);
        let grids = config.row_of("grid");
        change(&mut config, EV_ON, grids);
        VIEW.with_borrow_mut(|view| view.selected = Some((0, 0)));
        change(&mut config, EV_TOOL, Tool::AddLeft as u32);
        change(&mut config, EV_TOOL, Tool::AddBelow as u32);
        let share = VIEW.with_borrow(|view| view.rows.iter().position(|row| matches!(row.field, Field::CellShare(_)))).unwrap() as u32;
        change(&mut config, EV_ON, share);
        VIEW.with_borrow_mut(|view| view.edited = Some(Grid::regular(2, 2, Wide::None, 50)));
        change(&mut config, EV_GRID, 0);
        change(&mut config, EV_TOOL, Tool::DeleteCell as u32);
        change(&mut config, EV_TOOL, Tool::EvenOut as u32);
        change(&mut config, EV_TOOL, Tool::NewGrid as u32);
        change(&mut config, EV_TOOL, Tool::DeleteGrid as u32);
        change(&mut config, EV_CHOOSE, 1);
        change(&mut config, EV_CHOOSE, 0);
        for state in states.iter().rev().skip(1) {
            config.on_event(EV_UNDO, 0);
            assert!(*state == config.grids());
        }
        config.on_event(EV_UNDO, 0);
        assert_eq!("Nothing to undo.", config.said());
        for state in states.iter().skip(1) {
            config.on_event(EV_UNDO, 1);
            assert!(*state == config.grids());
        }
        config.on_event(EV_UNDO, 0);
        config.on_event(EV_TOOL, Tool::NewGrid as u32);
        config.on_event(EV_UNDO, 1);
        assert_eq!("Nothing to redo.", config.said());
    }

    /// A click on a grid of the gallery puts it on the chosen display alone: the others keep theirs, and
    /// a display not seen yet starts with the main display's. Under each grid are the other displays
    /// that use it.
    #[test]
    fn the_gallery_chooses_for_one_display() {
        let mut config = grid_page(&Settings { grid: 1, ..Settings::default() }, &[WIDE, UPRIGHT, Rect::new(0, -1080, 1920, 0)]);
        let numbers = |config: &ConfigWindow| ["display 1", "display 2", "display 3", "not seen yet"].map(|display| config.draft.grid_number(display));
        let gallery = || VIEW.with_borrow(|view| (view.in_use, view.gallery.iter().map(|thumb| thumb.others.clone()).collect::<Vec<_>>()));
        config.on_event(EV_DISPLAY, 1);
        let _ = config.picture();
        let third = config.spot_of(Hit::Grid(3));
        clicked(&mut config, &[(WM_LBUTTONDOWN, third), (WM_LBUTTONUP, third)]);
        assert_eq!(([1, 3, 1, 1], (3, vec![vec![], vec![1, 3], vec![], vec![], vec![]])), (numbers(&config), gallery()));
        // None, on the display above; then the fourth on the main one, which a display not seen yet follows.
        config.on_event(EV_DISPLAY, 2);
        let none = config.spot_of(Hit::Grid(0));
        clicked(&mut config, &[(WM_LBUTTONDOWN, none), (WM_LBUTTONUP, none)]);
        config.on_event(EV_DISPLAY, 0);
        let fourth = config.spot_of(Hit::Grid(4));
        clicked(&mut config, &[(WM_LBUTTONDOWN, fourth), (WM_LBUTTONUP, fourth)]);
        assert_eq!(([4, 3, 0, 4], (4, vec![vec![3], vec![], vec![], vec![2], vec![]])), (numbers(&config), gallery()));
        // As many grids as the list holds, and one more to make: all in their row, apart, on an upright display too.
        config.draft.grids = vec![Grid::regular(6, 4, Wide::None, 50); settings::MOST_GRIDS];
        for display in [0, 1] {
            config.on_event(EV_DISPLAY, display);
            let _ = config.picture();
            let drawn = VIEW.with_borrow(|view| view.hits.iter().filter(|hit| matches!(hit.1, Hit::Grid(_) | Hit::Tool(Tool::NewGrid, None))).map(|hit| hit.0).collect::<Vec<_>>());
            assert_eq!(settings::MOST_GRIDS + 2, drawn.len());
            assert!(drawn.windows(2).all(|pair| pair[0].right < pair[1].left && pair[0].top == pair[1].top) && drawn[0].left >= LEFT && drawn.last().unwrap().right <= RIGHT, "{drawn:?}");
        }
    }

    /// Everything on the grid page can be done with keys alone: the arrows choose a display, a grid and a
    /// cell and change its size, Ctrl and an arrow add a cell on that side, Del deletes it, Enter opens
    /// the menu of the cell or the grid, Ctrl+Z and Ctrl+Y take back and do again, and Esc calls a drag off.
    #[test]
    fn the_grid_page_works_with_keys() {
        let mut config = grid_page(&Settings { grid: 1, ..Settings::default() }, &[WIDE, UPRIGHT]);
        let press = |config: &mut ConfigWindow, key: u16| {
            unsafe { SendMessageW(config.hwnd, WM_KEYDOWN, key as WPARAM, 0) };
            clicked(config, &[]);
        };
        let labels = || VIEW.with_borrow(|view| view.rows.iter().map(|row| row.label.clone()).collect::<Vec<_>>());
        let columns = |config: &ConfigWindow| config.draft.grid_for("display 1").map(|grid| grid.columns().iter().map(|column| column.rows().len()).collect::<Vec<_>>());
        assert_eq!(vec!["display", "tile on every display", "grid", "cell", "width of cell 1"], labels());
        // The displays: the second, and back.
        press(&mut config, VK_DOWN);
        press(&mut config, VK_RIGHT);
        assert_eq!("display 2", config.shown());
        press(&mut config, VK_LEFT);
        // The grids: the next on the list.
        press(&mut config, VK_DOWN);
        press(&mut config, VK_DOWN);
        press(&mut config, VK_RIGHT);
        assert_eq!(2, config.draft.grid_number("display 1"));
        // The cells, in the order windows fill them: the second.
        press(&mut config, VK_DOWN);
        press(&mut config, VK_RIGHT);
        let second = VIEW.with_borrow(|view| (view.cells[1].column, view.cells[1].row));
        assert_eq!(Some(second), selected());
        assert!(matches!(keyed(&config, VK_RETURN)[..], [UiEvent::Config(EV_MENU, 3)]));
        // A cell below it, and deleted again; its width a hundredth wider.
        ctrl(true);
        press(&mut config, VK_DOWN);
        ctrl(false);
        let mut two = vec![1, 1, 1];
        two[second.0] = 2;
        assert_eq!((Some(two), Some((second.0, 1))), (columns(&config), selected()));
        press(&mut config, VK_DELETE);
        assert_eq!(Some(vec![1, 1, 1]), columns(&config));
        let width = |config: &ConfigWindow| config.draft.grid_for("display 1").unwrap().share(second.0, None);
        let before = width(&config);
        press(&mut config, VK_DOWN);
        press(&mut config, VK_RIGHT);
        assert_eq!(before + 1, width(&config));
        // Taken back, and done again.
        ctrl(true);
        press(&mut config, 0x5A);
        let undone = width(&config);
        press(&mut config, 0x59);
        ctrl(false);
        assert_eq!((before, before + 1), (undone, width(&config)));
        // On the grids, Enter opens the grid's menu.
        press(&mut config, VK_UP);
        press(&mut config, VK_UP);
        assert!(matches!(keyed(&config, VK_RETURN)[..], [UiEvent::Config(EV_MENU, 2)]));
        // A line taken hold of and dragged is put back by Esc.
        let grid = config.draft.grid_for("display 1");
        let line = config.place_of(Hit::Line(0, None));
        let at = |x: i32| ((line.top + line.height() / 4) << 16 | x) as LPARAM;
        clicked(&mut config, &[(WM_LBUTTONDOWN, at(line.center().x)), (WM_MOUSEMOVE, at(line.center().x + 60))]);
        assert!(VIEW.with_borrow(|view| view.grid) != grid);
        press(&mut config, VK_ESCAPE);
        assert!(VIEW.with_borrow(|view| (view.grab.is_none(), view.grid)) == (true, grid) && config.draft.grid_for("display 1") == grid);
    }

    /// A display that is not tiled is drawn so (the picture says why under it), and the row that tiles
    /// it is right under the displays; its grid can be shaped all the same.
    #[test]
    fn a_display_that_is_not_tiled_says_so() {
        let mut config = grid_page(&Settings { grid: 1, multi_monitor_support: false, ..Settings::default() }, &[WIDE, UPRIGHT]);
        let tiled = || VIEW.with_borrow(|view| view.screens.iter().map(|screen| screen.tiled).collect::<Vec<_>>());
        config.on_event(EV_DISPLAY, 1);
        assert_eq!((vec![true, false], 1), (tiled(), config.row_of("tile on every display")));
        assert!(usable()[0], "the tools work there too");
        let every = config.row_of("tile on every display");
        config.on_event(EV_ON, every);
        assert_eq!((vec![true, true], "Saved."), (tiled(), config.said().as_str()));
    }


    /// A picked window makes a rule that never tiles its app, or its window class where its app cannot be
    /// told; never one for tiler's own windows, nor one for a window there is no telling anything about.
    #[test]
    fn a_picked_window_makes_a_rule() {
        let rule = |app: &str, class: &str| Ok(Rule { app: app.into(), class: class.into(), does: Does::NeverTile, on: true });
        assert_eq!(rule("firefox", ""), picked_rule(false, "firefox", "MozillaWindowClass"));
        assert_eq!(rule("", "SDL_app"), picked_rule(false, "", "SDL_app"));
        assert_eq!((Err(NO_NAME), Err(OWN_WINDOW)), (picked_rule(false, "", ""), picked_rule(true, "tiler", "TilerSettings")));
    }

    /// Under a rule that is open: which of the windows that are open it matches, what rules above it
    /// match first, and a pattern that is matched as a plain name.
    #[test]
    fn an_open_rule_says_what_it_matches() {
        let rule = |app: &str, class: &str| Rule { app: app.into(), class: class.into(), does: Does::NeverTile, on: true };
        let open: Vec<(String, String)> = [("firefox", "MozillaWindowClass"), ("firefox", "MozillaWindowClass"), ("Code", "Chrome_WidgetWin_1"), ("chrome", "Chrome_WidgetWin_1"), ("steam", "SDL_app")].map(|(app, class)| (app.into(), class.into())).into();
        let rules = [rule("code", ""), rule("", "^Chrome_"), rule("fire(", ""), rule("", ""), Rule { on: false, ..rule("steam", "") }];
        assert_eq!("It matches 1 window that is open now: Code.", rule_note(&rules, 0, &open));
        assert_eq!("It matches 2 windows that are open now: Code, chrome.\nRules above this one match 1 of them first, and decide.", rule_note(&rules, 1, &open));
        assert_eq!("\"fire(\" isn't a valid regular expression, so it's matched as a plain name.\nIt matches none of the windows that are open now.", rule_note(&rules, 2, &open));
        assert_eq!("With both boxes empty, this rule matches nothing.", rule_note(&rules, 3, &open));
        assert_eq!("It matches 1 window that is open now: steam.\nIt is off, so it decides nothing.", rule_note(&rules, 4, &open));
        assert_eq!(("firefox", "class SDL_app", "steam, class SDL_app", "nothing yet"), (matches_text("firefox", "").as_str(), matches_text("", "SDL_app").as_str(), matches_text("steam", "SDL_app").as_str(), matches_text("", "").as_str()));
    }

    /// The keys a key event of the settings window turns into, as the window procedure reports them.
    fn keyed(config: &ConfigWindow, key: u16) -> Vec<UiEvent> {
        unsafe { SendMessageW(config.hwnd, WM_KEYDOWN, key as WPARAM, 0) };
        super::super::QUEUE.with_borrow_mut(|queue| queue.drain(..).filter_map(|msg| if let Msg::Ui(event) = msg { Some(event) } else { None }).collect())
    }

    /// Everything the rules page does can be done with keys alone: a rule is added and typed, what it
    /// does and whether it is on changed, it is moved, closed, removed and brought back with Ctrl+Z.
    #[test]
    fn the_rules_page_works_with_keys() {
        let mut config = ConfigWindow::hidden(&Settings::default(), 1.0);
        config.on_event(EV_NAV, RULES as u32);
        let count = |config: &ConfigWindow| config.draft.window_rules.len();
        // What the last of the events says: those before are what was typed, reported.
        let pressed = |config: &mut ConfigWindow, key| keyed(config, key).into_iter().map(|UiEvent::Config(event, argument)| config.on_event(event, argument)).last();
        // Down to "add a rule", past the heading, and Enter: an empty rule at the top, open, its app box in focus.
        pressed(&mut config, VK_DOWN);
        pressed(&mut config, VK_DOWN);
        pressed(&mut config, VK_RETURN);
        assert_eq!((4, Some(0), ADDED), (count(&config), VIEW.with_borrow(|view| view.rule), config.said().as_str()));
        assert_eq!(config.edits[1], unsafe { GetFocus() });
        unsafe { SetWindowTextW(config.edits[1], wide("notepad").as_ptr()) };
        // Down, out of the box: what was typed is the rule's, and what it does changes with the arrows.
        pressed(&mut config, VK_DOWN);
        assert_eq!(("notepad", Some(1)), (config.draft.window_rules[0].app.as_str(), VIEW.with_borrow(|view| view.cursor)));
        pressed(&mut config, VK_DOWN);
        pressed(&mut config, VK_RIGHT);
        assert_eq!(Does::OpenFloating, config.draft.window_rules[0].does);
        pressed(&mut config, VK_DOWN);
        pressed(&mut config, VK_RETURN);
        assert!(!config.draft.window_rules[0].on);
        // Its place: down the list, one step.
        pressed(&mut config, VK_DOWN);
        pressed(&mut config, VK_RIGHT);
        assert_eq!((Some(1), "notepad"), (VIEW.with_borrow(|view| view.rule), config.draft.window_rules[1].app.as_str()));
        // Back on the list, the rule is under the cursor: on again, moved up with Ctrl, removed, and back.
        pressed(&mut config, VK_ESCAPE);
        assert_eq!((None, Some(FIRST_RULE + 1)), VIEW.with_borrow(|view| (view.rule, view.cursor)));
        let Some(ConfigOutcome::Saved { settings, .. }) = pressed(&mut config, VK_SPACE) else { panic!("not saved") };
        assert!(settings.window_rules[1].on);
        // (A message cannot hold Ctrl down: what Ctrl+Up makes.)
        config.on_event(EV_ORDER, (FIRST_RULE as u32 + 1) << 1);
        assert_eq!(("notepad", Some(FIRST_RULE)), (config.draft.window_rules[0].app.as_str(), VIEW.with_borrow(|view| view.cursor)));
        pressed(&mut config, VK_DELETE);
        assert_eq!((3, REMOVED), (count(&config), config.said().as_str()));
        config.on_event(EV_UNDO, 0);
        assert_eq!((4, "notepad", RESTORED), (count(&config), config.draft.window_rules[0].app.as_str(), config.said().as_str()));
        config.on_event(EV_UNDO, 0);
        assert_eq!("Nothing to undo.", config.said());
    }

    /// After a pick, the rule asks what of the window to match: its app, its window class, or both,
    /// which fills the boxes and the rule; and what the open windows are that it matches.
    #[test]
    fn a_picked_rule_asks_what_to_match() {
        let mut config = ConfigWindow::hidden(&Settings::default(), 1.0);
        config.on_event(EV_NAV, RULES as u32);
        config.open_windows = vec![("firefox".into(), "MozillaWindowClass".into()), ("firefox".into(), "MozillaDialogClass".into())];
        config.draft.window_rules.insert(0, picked_rule(false, "firefox", "MozillaWindowClass").unwrap());
        config.open_rule(Some(0), Some(("firefox".into(), "MozillaWindowClass".into())));
        config.refresh();
        assert_eq!(("app firefox".to_string(), "rule 1 of 4".to_string()), (config.value_of("match"), VIEW.with_borrow(|view| view.editor_title.clone())));
        assert!(VIEW.with_borrow(|view| view.rule_note.starts_with("It matches 2 windows")));
        let row = config.row_of("match");
        config.on_event(EV_ON, row);
        assert_eq!(("", "MozillaWindowClass", "class MozillaWindowClass"), (config.draft.window_rules[0].app.as_str(), config.text(config.edits[2]).as_str(), config.value_of("match").as_str()));
        assert!(VIEW.with_borrow(|view| view.rule_note.starts_with("It matches 1 window")));
        config.on_event(EV_ON, row);
        assert_eq!("app firefox, class MozillaWindowClass", config.value_of("match"));
        // Typed over, it is neither.
        unsafe { SetWindowTextW(config.edits[1], wide("fire").as_ptr()) };
        config.on_event(EV_TYPED, 0);
        assert_eq!("as typed", config.value_of("match"));
    }

    /// A grid that other displays use too says so when it is changed: the change is theirs as well.
    #[test]
    fn a_shared_grid_says_so() {
        let mut config = grid_page(&Settings { grid: 1, ..Settings::default() }, &[WIDE, UPRIGHT, Rect::new(0, -1080, 1920, 0)]);
        config.on_event(EV_TOOL, Tool::AddBelow as u32);
        assert_eq!("Also used on displays 2 and 3.", config.said());
        config.on_event(EV_TOOL, Tool::NewGrid as u32);
        assert_eq!(NEW_GRID_NOTE, config.said());
        config.on_event(EV_TOOL, Tool::AddBelow as u32);
        assert!(!config.said().contains("Also"), "{}", config.said());
    }

    /// The keys of a row of the keys page, as it shows them.
    fn keys_of(label: &str) -> String {
        VIEW.with_borrow(|view| match view.rows.iter().find(|row| row.label == label).map(|row| &row.value) {
            Some(Value::Keys { text, .. }) => text.clone(),
            _ => panic!("no keys row \"{label}\""),
        })
    }

    /// Keys pressed for the row with this label, as the window asks for them.
    fn press(config: &mut ConfigWindow, label: &str, keys: &[Key]) {
        let row = config.row_of(label);
        config.on_event(EV_PRIMARY, row);
        config.on_captured(keys.iter().copied().collect());
    }

    /// Every command has a row on the keys page, named as the command is, in the order there is.
    #[test]
    fn every_command_has_a_row_on_the_keys_page() {
        let mut config = ConfigWindow::hidden(&Settings::default(), 1.0);
        config.on_event(EV_NAV, KEYS as u32);
        let mut bound: Vec<String> = VIEW.with_borrow(|view| view.rows.iter().filter(|row| matches!(row.field, Field::Binding(_))).map(|row| row.label.clone()).collect());
        let mut commands: Vec<String> = Action::all().iter().map(|info| info.label.to_lowercase()).collect();
        bound.sort();
        commands.sort();
        assert_eq!(commands, bound);
    }

    /// Keys the window would take twice, or that cannot work where they are set, are caught there: the
    /// foot says what was done instead, and why.
    #[test]
    fn keys_are_never_set_twice() {
        const LEFT: Key = 0x25;
        let label = |action: Action| Action::all().iter().find(|info| info.action == action).unwrap().label.clone();
        let mut config = ConfigWindow::hidden(&Settings::default(), 1.0);
        config.on_event(EV_NAV, KEYS as u32);
        // Another command's keys move here, and that one is left with none.
        press(&mut config, "move focus up", &[LEFT]);
        assert_eq!((format!("Saved. {} had these keys, and has none now.", label(Action::MoveFocus(crate::tree::Direction::Left))), "left".to_string(), String::new()), (config.said(), keys_of("move focus up"), keys_of("move focus left")));
        // The hotkey's keys are not a command's, nor a command's the hotkey's.
        press(&mut config, "show desktop", &[keys::RSHIFT, keys::LWIN]);
        assert_eq!((IS_HOTKEY.to_string(), "d".to_string()), (config.said(), keys_of("show desktop")));
        press(&mut config, "activation hotkey", &[keys::LCTRL, LEFT]);
        assert_eq!((format!("The hotkey didn't change: {} has those keys.", label(Action::Move(crate::tree::Direction::Left))), "shift + win".to_string()), (config.said(), keys_of("activation hotkey")));
        // Direct needs a modifier and one other key: F11 alone can't be, and keys without one aren't taken for a direct key.
        let pause = config.row_of("pause or resume tiling");
        config.on_event(EV_ON, pause);
        assert_eq!(format!("It can't be direct: {}.", direct_needs()), config.said());
        press(&mut config, "pause or resume tiling", &[keys::LALT, 0x7A]);
        config.on_event(EV_BACK, pause);
        press(&mut config, "pause or resume tiling", &[0x7A]);
        assert_eq!((format!("The keys didn't change: {}.", direct_needs()), "alt + f11".to_string()), (config.said(), keys_of("pause or resume tiling")));
        config.on_event(EV_CLEAR, pause);
        config.on_event(EV_DIRECT, pause);
        assert_eq!(NO_KEYS_YET, config.said());
        // The drag keys: modifiers but Shift, and not the hotkey's; nor the hotkey theirs. Del turns them off.
        for (keys, said) in [(&[keys::LSHIFT][..], DRAG_SHIFT.to_string()), (&[keys::LALT, 0x41], drag_needs()), (&[keys::LSHIFT, keys::RWIN], DRAG_SHIFT.to_string())] {
            press(&mut config, "drag a window from anywhere", keys);
            assert_eq!((said, String::new()), (config.said(), keys_of("drag a window from anywhere")));
        }
        press(&mut config, "drag a window from anywhere", &[keys::RCTRL, keys::LWIN]);
        assert_eq!("ctrl + win + drag", keys_of("drag a window from anywhere"));
        press(&mut config, "activation hotkey", &[keys::LCTRL, keys::RWIN]);
        assert_eq!(HOTKEY_DRAGS, config.said());
        press(&mut config, "activation hotkey", &[keys::LCTRL, keys::LALT]);
        press(&mut config, "drag a window from anywhere", &[keys::RALT, keys::LCTRL]);
        assert_eq!((IS_HOTKEY, "ctrl + win + drag".to_string()), (config.said().as_str(), keys_of("drag a window from anywhere")));
        let drag = config.row_of("drag a window from anywhere");
        config.on_event(EV_CLEAR, drag);
        assert_eq!((String::new(), BTreeSet::new()), (keys_of("drag a window from anywhere"), config.draft.drag_modifier.clone()));
    }

    /// Every line of the key legend of every page does what it says: the key it names gives the event it
    /// stands for. (The grid page's menu, Shift+F10 or the menu key, its cell row's help tells.)
    #[test]
    fn every_legend_line_does_what_it_says() {
        use crate::render::settings::{legend, REORDER};
        let rules = vec![Rule { app: "a".into(), class: String::new(), does: Does::NeverTile, on: true }, Rule { app: "b".into(), class: String::new(), does: Does::NeverTile, on: true }];
        let mut config = ConfigWindow::hidden(&Settings { window_rules: rules, grid: 1, ..Settings::default() }, 1.0);
        config.set_displays(displays(&[WIDE, UPRIGHT]));
        let named = |events: &[UiEvent]| events.iter().map(|UiEvent::Config(event, _)| *event).collect::<Vec<_>>();
        let states: [(usize, &str); 16] = [(SEARCH, "found"), (WELCOME, ""), (HOME, ""), (0, ""), (LAYOUTS_PAGE, ""), (LAYOUTS_PAGE, "editor"), (GRID, ""), (THEME, ""), (KEYS, ""), (RULES, ""), (RULES, "open"), (EXPERIMENTS, ""), (SHARING, ""), (ABOUT, ""), (ABOUT, "editor"), (THEME, "editor")];
        for (page, state) in states {
            config.on_event(EV_NAV, HOME as u32);
            config.on_event(EV_NAV, page as u32);
            match state {
                "open" => config.on_event(EV_PRIMARY, FIRST_RULE as u32),
                "found" => {
                    unsafe { SetWindowTextW(config.edits[0], wide("gap").as_ptr()) };
                    config.on_event(EV_SEARCH, 0)
                }
                "editor" => {
                    let row = VIEW.with_borrow(|view| view.rows.iter().position(|row| matches!(row.field, Field::Edit(_)) || row.label == "license")).unwrap();
                    config.on_event(EV_PRIMARY, row as u32)
                }
                _ => ConfigOutcome::Nothing,
            };
            // The cursor on the first row a key can change; on the list of rules, on a rule; on the grid page, on the picture.
            let first = VIEW.with_borrow(|view| view.rows.iter().position(|row| row.enabled && !matches!(row.field, Field::Heading(_) | Field::Pattern(_)) && (page != RULES || state == "open" || matches!(row.field, Field::Rule(_))) && (page != GRID || row.field == Field::Cell)));
            VIEW.with_borrow_mut(|view| view.cursor = first.filter(|_| !view.editor()));
            for (key, does) in VIEW.with_borrow(legend) {
                let what = format!("{page} {state}: {key} {does}");
                // What the window said before this key is not the key's.
                keyed(&config, 0);
                let sent: Vec<usize> = match key {
                    "\u{2191}\u{2193}" => {
                        // (Where there is more than one row to go to.)
                        let (before, rows) = VIEW.with_borrow(|view| (view.cursor, view.rows.iter().filter(|row| row.enabled && !matches!(row.field, Field::Heading(_))).count()));
                        keyed(&config, VK_DOWN);
                        assert!(rows < 2 || before != VIEW.with_borrow(|view| view.cursor), "{what}");
                        keyed(&config, VK_UP);
                        continue;
                    }
                    "\u{2190}\u{2192}" => [named(&keyed(&config, VK_LEFT)), named(&keyed(&config, VK_RIGHT))].concat(),
                    "enter" => named(&keyed(&config, VK_RETURN)),
                    "space" => named(&keyed(&config, VK_SPACE)),
                    "tab" => named(&keyed(&config, VK_TAB)),
                    "esc" => named(&keyed(&config, VK_ESCAPE)),
                    "del" => named(&keyed(&config, VK_DELETE)),
                    "1\u{2013}9" => named(&keyed(&config, 0x32)),
                    "ctrl+z" | "ctrl+y" | REORDER => {
                        ctrl(true);
                        let sent = named(&keyed(&config, match key { "ctrl+z" => 0x5A, "ctrl+y" => 0x59, _ => VK_DOWN }));
                        ctrl(false);
                        sent
                    }
                    _ => panic!("{what}: no such key"),
                };
                let wanted = match (key, does) {
                    ("\u{2190}\u{2192}", _) => vec![EV_BACK, EV_ON],
                    ("enter", "menu") => vec![EV_MENU],
                    ("enter", _) => vec![EV_PRIMARY],
                    ("space", _) => vec![EV_DIRECT],
                    ("tab", _) => vec![EV_NAV],
                    ("esc", "back") => vec![EV_EDIT],
                    ("esc", _) => vec![EV_CLOSE],
                    ("del", _) if page == GRID => vec![EV_TOOL],
                    ("del", _) => vec![EV_CLEAR],
                    ("1\u{2013}9", _) => vec![EV_DISPLAY],
                    ("ctrl+z" | "ctrl+y", _) => vec![EV_UNDO],
                    _ => vec![EV_ORDER],
                };
                assert_eq!(wanted, sent, "{what}");
            }
            if VIEW.with_borrow(|view| view.editor()) {
                config.on_event(EV_EDIT, 0);
            }
        }
    }

    /// The search box finds settings on every page: by their names, their sections, their keys and what
    /// the foot says of them, the words in any order. What needs nothing of its page is changed where
    /// it is found; the rest are ways to their pages, as a page found by its name is. The keyboard back
    /// in the box shows what it found again; Esc empties it and goes back to where the search began.
    #[test]
    fn the_search_finds_settings_on_every_page() {
        let mut config = ConfigWindow::hidden(&Settings::default(), 1.0);
        config.set_displays(displays(&[WIDE]));
        config.on_event(EV_NAV, LAYOUTS_PAGE as u32);
        let search = |config: &mut ConfigWindow, text: &str| {
            unsafe { SetWindowTextW(config.edits[0], wide(text).as_ptr()) };
            config.on_event(EV_SEARCH, 0)
        };
        let page = || VIEW.with_borrow(|view| view.page);
        let labels = || VIEW.with_borrow(|view| view.rows.iter().map(|row| row.label.to_lowercase()).collect::<Vec<_>>());
        // The four of them, under the name of their page; a key is cleared where it is found.
        search(&mut config, "swap with");
        assert_eq!((SEARCH, 5, "keys"), (page(), config.row_count(), labels()[0].as_str()));
        let ConfigOutcome::Saved { settings, close: false } = config.on_event(EV_CLEAR, 1) else { panic!("not applied") };
        assert_eq!(1, settings.keybindings.iter().filter(|(_, b)| b.is_none()).count());
        search(&mut config, "Windows  space");
        assert_eq!(vec!["layout", "gap between windows (px)"], labels());
        let ConfigOutcome::Saved { settings, close: false } = config.on_event(EV_ON, 1) else { panic!("not applied") };
        assert_eq!((5, SEARCH), (settings.window_padding, page()));
        search(&mut config, "rules");
        assert_eq!(["pages", "rules"], labels()[..2]);
        search(&mut config, "taskmgr");
        assert_eq!(vec!["rules", "taskmgr"], labels());
        config.on_event(EV_PRIMARY, 1);
        assert!(page() == RULES && VIEW.with_borrow(cursor_field) == Some(Field::Rule(0)));
        config.on_event(EV_SEARCH, 0);
        assert_eq!(SEARCH, page());
        keyed(&config, 0);
        let [UiEvent::Config(EV_EDIT, 0)] = keyed(&config, VK_ESCAPE)[..] else { panic!("esc goes back") };
        config.on_event(EV_EDIT, 0);
        assert_eq!((RULES, String::new()), (page(), config.text(config.edits[0])));
        // What is found nowhere says so, on no rows; an empty box is no search.
        search(&mut config, "zzzz");
        assert_eq!((SEARCH, 0), (page(), config.row_count()));
        search(&mut config, " ");
        assert_eq!(RULES, page());
        // A setting far down its page is in view where the search goes to it.
        search(&mut config, "version");
        let about = VIEW.with_borrow(|view| view.rows.iter().position(|row| matches!(row.field, Field::About(_)))).unwrap();
        config.on_event(EV_PRIMARY, about as u32);
        assert!(page() == ABOUT && VIEW.with_borrow(|view| view.cursor.is_some_and(|cursor| (view.scroll..view.scroll + view.visible()).contains(&cursor))));
    }

    /// The preset row goes through the presets, each setting every key at once, and says whose keys
    /// they are; keys that were none of them come round again after the last.
    #[test]
    fn a_preset_sets_every_key() {
        let mut own = Settings::default();
        own.keybindings[0].1 = None;
        let mut config = ConfigWindow::hidden(&own, 1.0);
        config.on_event(EV_NAV, KEYS as u32);
        let row = config.row_of("keys as in");
        let mut seen = vec![config.value_of("keys as in")];
        for _ in 0..=PRESETS.len() {
            config.on_event(EV_ON, row);
            seen.push(config.value_of("keys as in"));
        }
        assert_eq!(vec!["your own", "tiler", "i3", "komorebi", "glazewm", "your own"], seen);
        assert_eq!(own.keybindings, config.draft.keybindings);
        config.on_event(EV_BACK, row);
        assert_eq!(("glazewm".to_string(), "alt + h".to_string(), PRESETS[3].help), (config.value_of("keys as in"), keys_of("move focus left"), VIEW.with_borrow(|view| view.rows[row as usize].help)));
        config.on_event(EV_PRIMARY, row);
        assert_eq!("your own", config.value_of("keys as in"));
    }

    /// The tour goes from its welcome through every step to home, and a step back; skipped, it ends at
    /// home at once. A step's settings are changed in it, its rows fit under what it says, and what it
    /// says fits its place in the system's fonts at the usual scales. The window opens again on home.
    #[test]
    fn the_tour_goes_step_by_step() {
        let mut config = ConfigWindow::hidden(&Settings::default(), 1.0);
        let state = || VIEW.with_borrow(|view| (view.page, view.step));
        let step_to = |to: usize| VIEW.with_borrow(|view| view.rows.iter().position(|row| row.field == Field::Step(to))).expect("a way there") as u32;
        config.on_event(EV_NAV, WELCOME as u32);
        config.on_event(EV_PRIMARY, step_to(TOUR.len()));
        assert_eq!(HOME, state().0);
        let door = config.row_of("take the tour");
        config.on_event(EV_PRIMARY, door);
        for (step, (_, said, _)) in TOUR.iter().enumerate() {
            assert_eq!((WELCOME, step), state());
            assert!(VIEW.with_borrow(|view| view.rows.len() <= view.visible()), "step {step}");
            for (mono, scale) in [false, true].into_iter().flat_map(|mono| [1.0, 1.25, 1.5].map(|scale| (mono, scale))) {
                let font = crate::render::Font { family: window::font_family(mono).into(), size: (13.0f64 * scale).round() as f32, bold: false };
                let (at, (top, bottom)) = (|x: i32| (x as f64 * scale).round() as i32, VIEW.with_borrow(|view| view.tour_text()));
                let (lines, apart) = crate::render::wrapped(&font, said, at(RIGHT) - at(LEFT));
                assert!(lines as i32 * apart <= at(bottom) - at(top), "step {step} in {} x{scale}: {lines} lines", font.family);
            }
            config.on_event(EV_PRIMARY, step_to(step + 1));
        }
        assert_eq!(HOME, state().0);
        config.on_event(EV_PRIMARY, door);
        config.on_event(EV_PRIMARY, step_to(1));
        let preset = config.row_of("keys as in");
        let ConfigOutcome::Saved { settings, close: false } = config.on_event(EV_ON, preset) else { panic!("not applied") };
        assert_eq!((PRESETS[1].keybindings(), (WELCOME, 1)), (settings.keybindings, state()));
        config.on_event(EV_PRIMARY, step_to(2));
        config.on_event(EV_PRIMARY, step_to(1));
        assert_eq!((WELCOME, 1), state());
        let _ = config.picture();
        drop(config);
        let _config = ConfigWindow::hidden(&Settings::default(), 1.0);
        assert_eq!(HOME, state().0);
    }

    /// The README says the keys as they come.
    #[test]
    fn the_readme_says_the_keys_as_they_come() {
        use crate::tree::Direction::Left;
        let readme = include_str!("../../../README.md");
        let keys = |action: Action| keys::keys_label(&Action::all().iter().find(|info| info.action == action).unwrap().default_keys.iter().copied().collect());
        let hotkey = keys::keys_label(Settings::default().activation_hotkey.as_ref().unwrap());
        let said = [
            format!("Press the hotkey, **{hotkey}**"),
            format!("**{}** floats it", keys(Action::ToggleFloating)),
            format!("**{}** or **{}** says the next window", keys(Action::OpenNextBeside), keys(Action::OpenNextBelow)),
            format!("**{}** calls it off", keys(Action::Cancel)),
            format!("then **{}**, switches the current desktop to the next grid", keys(Action::NextGrid)),
            format!("then **{}**, puts every window back", keys(Action::RetileDesktop)),
            format!("**{} + arrows**\nmove the window", keys(Action::Move(Left)).trim_end_matches(" + Left")),
            format!("**{} + arrows** swap it", keys(Action::Swap(Left)).trim_end_matches(" + Left")),
        ];
        let readme = readme.replace("\r\n", "\n");
        for said in said {
            assert!(readme.contains(&said), "{said}");
        }
        assert_eq!(("Left", "F"), (keys(Action::MoveFocus(Left)).as_str(), keys(Action::ToggleFloating).as_str()));
    }

    /// The about page names every library tiler is built with, as Cargo.toml has them, and no other.
    #[test]
    fn about_names_every_library_tiler_is_built_with() {
        let manifest = include_str!("../../../Cargo.toml");
        let mut listed = Vec::new();
        let mut in_dependencies = false;
        for line in manifest.lines().map(str::trim) {
            if line.starts_with('[') {
                in_dependencies = line.ends_with("dependencies]") && !line.contains("dev-") && !line.contains("build-");
            } else if let Some((name, _)) = line.split_once('=').filter(|_| in_dependencies && !line.starts_with('#')) {
                listed.push(name.trim().to_string());
            }
        }
        listed.sort();
        assert_eq!(listed, BUILT_WITH.map(|(name, _)| name.to_string()));
    }

    /// Home and about: home is first in the list, the credit opens about; Tab goes from home through the pages to
    /// about and round again; a way into the settings opens its page; the license is read, not changed;
    /// and the window opens again on the page it was closed on.
    #[test]
    fn home_and_about_are_found_both_ways() {
        let mut config = ConfigWindow::hidden(&Settings::default(), 1.0);
        let page = || VIEW.with_borrow(|view| view.page);
        assert_eq!(HOME, page());
        let mut seen = vec![page()];
        for _ in 0..PAGES.len() + 2 {
            let [UiEvent::Config(EV_NAV, next)] = keyed(&config, VK_TAB)[..] else { panic!() };
            config.on_event(EV_NAV, next);
            seen.push(page());
        }
        assert_eq!([vec![HOME], (0..PAGES.len()).collect(), vec![ABOUT, HOME]].concat(), seen);
        config.animate(false);
        let _ = config.picture();
        assert!(VIEW.with_borrow(|view| view.hits.iter().any(|hit| hit.1 == Hit::Nav(ABOUT) && hit.0.top > 400)), "the credit");
        let door = config.row_of("shape a grid");
        config.on_event(EV_PRIMARY, door);
        assert_eq!(GRID, page());
        config.on_event(EV_NAV, ABOUT as u32);
        let license = config.row_of("license");
        config.on_event(EV_PRIMARY, license);
        assert!(VIEW.with_borrow(|view| view.editor()) && config.source().starts_with("MIT License"));
        assert_ne!(0, unsafe { GetWindowLongW(config.edits[3], GWL_STYLE) } as u32 & ES_READONLY as u32);
        assert!(matches!(config.on_event(EV_EDIT, 0), ConfigOutcome::Nothing));
        drop(config);
        let config = ConfigWindow::hidden(&Settings::default(), 1.0);
        assert_eq!((ABOUT, ABOUT_HELP.to_string()), (page(), config.said()));
    }
}
