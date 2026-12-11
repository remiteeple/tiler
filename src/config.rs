//! Portable settings window controller: pages, search, first-run tour, grid designer,
//! window rules editor, theme/layout source editors, keybinding capture and settings sharing.
//!
//! All state, validation and layout live here, parameterized over `platform::ConfigHost` so
//! Windows, macOS and Linux backends only need a thin native window + text-entry host.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::geom::Rect;
use crate::grid::{Cell, Grid, Wide, MOST_COLUMNS, MOST_ROWS};
use crate::keys::{self, Action, Key};
use crate::layout::{self, LAYOUTS};
use crate::platform::{self, window, ConfigHost, Display, FieldLayout, NativeConfigHost, TextField};
use crate::render::settings::{
    add_beside, nav_y, page_name, Button, Field, Hit, Row, Screen, Subject, Thumb, Tool, Value, View,
    ABOUT, BOX_LEFT, BOX_RIGHT, EDITOR_BOTTOM, EDITOR_TOP, EDIT_TOPS, EXPERIMENTS, GRID, HOME,
    KEYS, LAYOUTS_PAGE, LEFT, NO_GRID_HERE, PAGES, RIGHT, ROW, RULES, SEARCH, SEARCH_BOX, SHARING,
    THEME, TOOLS, WELCOME,
};
use crate::settings::{self, Does, Keybinding, Matcher, Matchers, Rule, Settings, COLORS, DOES, FLAGS, NUMBERS, PRESETS};
use crate::theme::{self, Theme, CORNERS, LOOKS};
use crate::tree::WindowId;
use crate::ui::{ConfigEvent, ConfigOutcome, MenuItem};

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
pub(crate) const NEW_GRID_NOTE: &str = "Added a grid that only this display uses. Shape it in the picture.";
pub(crate) const DELETED_CELL: &str = "Deleted the cell. Ctrl+Z brings it back.";
const DELETED_GRID: &str = "Deleted the grid. Displays that used it have none now. Ctrl+Z brings it back.";

/// The grids, the one a display uses by default and those the displays chose: what undo on the grid page takes back.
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

/// What is still being tried out, and may change or go, by the system it belongs to.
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
    format!("a direct key needs Ctrl, Alt, Shift or {} and one other key", platform::SUPER_KEY)
}
fn drag_needs() -> String {
    format!("The keys didn't change: only Ctrl, Alt and {} can be held to drag a window.", platform::SUPER_KEY)
}

/// The license tiler is under, and where the project is.
const LICENSE: &str = include_str!("../LICENSE");
const PROJECT: &str = "https://github.com/remiteeple/tiler";
/// Portable libraries tiler is built with; OS-specific dependencies come from `platform::built_with_platform()`.
const BUILT_WITH_COMMON: [(&str, &str); 4] = [
    ("cosmic-text", "MIT or Apache-2.0"),
    ("regex-lite", "MIT or Apache-2.0"),
    ("serde_json", "MIT or Apache-2.0"),
    ("tiny-skia", "BSD-3-Clause"),
];

fn built_with() -> Vec<(&'static str, &'static str)> {
    let mut libs: Vec<(&'static str, &'static str)> = BUILT_WITH_COMMON.iter().chain(platform::built_with_platform()).copied().collect();
    libs.sort_by_key(|(name, _)| *name);
    libs
}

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
    let os = platform::os_info();
    let copyright = LICENSE.lines().find_map(|line| line.strip_prefix("Copyright ")).unwrap_or_default();
    let (folder, file) = (settings::path().parent().map(Path::to_path_buf).unwrap_or_default(), settings::path());
    let log = file.with_file_name("tiler.log");
    let mut facts = vec![
        ("tiler", "version", env!("CARGO_PKG_VERSION").to_string(), Opens::Nothing, "The version of tiler that is running. Releases, below, has the newest."),
        ("tiler", "built for", std::env::consts::ARCH.to_string(), Opens::Nothing, "The kind of processor this copy of tiler runs on."),
        ("tiler", "running on", os.name, Opens::Nothing, "The system tiler is running on, as it names itself."),
    ];
    if let Some(elevated) = os.elevated {
        facts.push(("tiler", "runs as administrator", (if elevated { "yes" } else { "no" }).into(), Opens::Nothing, "As administrator, tiler can tile the windows of programs that run that way too."));
    }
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
    facts.extend(built_with().into_iter().map(|(name, license)| ("built with", name, license.to_string(), crate_page(name), "A library tiler is built with, and its license. Click to see it in your browser.")));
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
pub(crate) const ADDED: &str = "Added an empty rule at the top. Type the app or window class it matches.";
pub(crate) const REMOVED: &str = "Removed the rule. Ctrl+Z brings it back.";
pub(crate) const RESTORED: &str = "The rule is back where it was.";
/// The row of the rules page the rules start at, under the buttons that make a new one and their headings.
pub(crate) const FIRST_RULE: usize = 4;
/// How far the rows of a page travel when it is opened.
const PAGE_SLIDE: f64 = 14.0;

thread_local! {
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

#[derive(Clone, Copy, PartialEq)]
enum Armed {
    Row(Field),
    /// "Reset to defaults".
    Everything,
}

/// Snapshot computed once per `rows()` / `refresh()` so building rows avoids repeating CSS parsing,
/// registry reads, grid preview math and key-preset comparisons for every row.
struct RowContext {
    theme: Theme,
    preset: Option<usize>,
    cells: Vec<Cell>,
}

/// The native settings window used by the application.
pub type ConfigWindow = ConfigController<NativeConfigHost>;

pub struct ConfigController<H: ConfigHost> {
    host: H,
    view: Rc<RefCell<View>>,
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
    pub(crate) draft: Settings,
    saved: Settings,
    autostart: bool,
    saved_autostart: bool,
    /// Every display that is connected, as the commands number them.
    displays: Vec<Display>,
    /// What the grids were before each change made on the grid page, and after each that was taken back.
    undo: Vec<Grids>,
    redo: Vec<Grids>,
    /// The rules removed on the rules page, and where they were: undo puts the last one back.
    removed: Vec<(usize, Rule)>,
    /// The app and window class of the window the rule that is open was made for, while it is open.
    picked: Option<(String, String)>,
    /// The apps and window classes of the windows that were open when the rule was opened.
    pub(crate) open_windows: Vec<(String, String)>,
    /// The page the search was started from, to go back to.
    back: usize,
    /// The keys that were no preset's when a preset took their place: one more to choose, while the window is open.
    own_keys: Option<Vec<(Action, Option<Keybinding>)>>,
    /// Remembers the last DPI scale dressed at so DPI changes always rebuild the native edit font.
    dressed_scale: std::cell::Cell<f64>,
}

impl<H: ConfigHost> Drop for ConfigController<H> {
    fn drop(&mut self) {
        keys::capture_keys(false);
        // (What was searched for and the tour are not pages to come back to.)
        let page = self.view.borrow().page;
        LAST_PAGE.set(Some(page).filter(|&page| page <= ABOUT).unwrap_or(HOME));
    }
}

impl ConfigWindow {
    /// Opens and focuses the native settings window at `scale` DPI.
    pub fn open(settings: &Settings, scale: f64) -> ConfigWindow {
        let window = Self::hidden(settings, scale);
        window.focus();
        window
    }

    /// Creates the native settings window without showing it yet.
    pub(crate) fn hidden(settings: &Settings, scale: f64) -> ConfigWindow {
        Self::with_host(settings, scale, |view, scale| NativeConfigHost::open(view, scale))
    }
}

impl<H: ConfigHost> ConfigController<H> {
    pub fn with_host(settings: &Settings, scale: f64, make_host: impl FnOnce(Rc<RefCell<View>>, f64) -> H) -> Self {
        let page = LAST_PAGE.get();
        let view = Rc::new(RefCell::new(View {
            scale,
            page,
            status: IDLE.into(),
            mouse: (-1, -1),
            marker_y: nav_y(page) as f64,
            apart: if page == HOME { 100.0 } else { 0.0 },
            fade: 255.0,
            ..View::default()
        }));
        let host = make_host(Rc::clone(&view), scale);
        let autostart = window::is_autostart_enabled();
        let mut controller = ConfigController {
            host,
            view,
            css: String::new(),
            layout_text: String::new(),
            theme_changed: false,
            armed: None,
            code: String::new(),
            shared: None,
            draft: Settings::default(),
            saved: Settings::default(),
            autostart,
            saved_autostart: autostart,
            displays: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            removed: Vec::new(),
            picked: None,
            open_windows: Vec::new(),
            back: HOME,
            own_keys: None,
            dressed_scale: std::cell::Cell::new(0.0),
        };
        controller.read_displays();
        controller.reload(settings);
        controller.status(controller.idle());
        controller
    }

    /// Opens the about page, as the tray menu asks.
    pub fn show_about(&mut self) {
        self.focus();
        self.on_event(ConfigEvent::Nav(ABOUT));
    }

    /// Opens the tour, as the first start does.
    pub fn show_tour(&mut self) {
        self.focus();
        self.on_event(ConfigEvent::Nav(WELCOME));
    }

    /// Brings the window to the front.
    pub fn focus(&self) {
        self.host.focus();
    }

    /// System colours, dark/light mode, or displays changed while the settings window was open.
    pub fn system_changed(&mut self) {
        if !cfg!(test) {
            self.read_displays();
        }
        // Force a re-dress in case the System theme's light/dark mode or accent changed.
        self.dressed_scale.set(0.0);
        self.refresh();
    }

    /// Moves the page marker, a page on its way in and the row highlight a frame further; `enabled`
    /// false takes them all the way.
    pub fn animate(&mut self, enabled: bool) {
        let repaint = {
            let mut view = self.view.borrow_mut();
            if !view.clock.is_running() {
                false
            } else {
                let seconds = if enabled { view.clock.tick() } else { f64::INFINITY };
                if view.step(seconds) {
                    view.clock.stop();
                }
                true
            }
        };
        if repaint {
            self.place_edits();
            self.host.invalidate();
        }
    }

    pub fn is_animating(&self) -> bool {
        self.view.borrow().clock.is_running()
    }

    /// Cancels any active keybinding capture so global typing is never stranded.
    fn cancel_capture(&self) {
        if self.view.borrow_mut().capturing.take().is_some() {
            keys::capture_keys(false);
        }
    }

    fn place_edits(&self) {
        let layout = {
            let view = self.view.borrow();
            let open = view.page == RULES && view.rule.is_some();
            let editor = view.editor();
            let top = |part| view.rows.iter().position(|row| row.field == Field::Pattern(part)).map_or(0.0, |at| (view.rows_top() + ROW * at as i32 + 5) as f64 - view.scroll_y);
            let shift = view.shift;
            FieldLayout {
                search: (SEARCH_BOX.0 as f64, EDIT_TOPS[0] as f64, SEARCH_BOX.1 as f64, 18.0, true),
                rule_app: (BOX_LEFT as f64, top(0) + shift, (BOX_RIGHT - BOX_LEFT) as f64, 18.0, open),
                rule_class: (BOX_LEFT as f64, top(1) + shift, (BOX_RIGHT - BOX_LEFT) as f64, 18.0, open),
                source: (LEFT as f64, EDIT_TOPS[1] as f64 + shift, (RIGHT - LEFT + 8) as f64, (EDITOR_BOTTOM - EDITOR_TOP - 16) as f64, editor, view.page == ABOUT),
            }
        };
        self.host.place_fields(&layout, self.host.scale());
    }

    /// The settings changed behind the window's back (the file was edited).
    pub fn reload(&mut self, settings: &Settings) {
        (self.draft, self.saved) = (settings.clone(), settings.clone());
        // What was done to the grids and the rules before is not what is there now.
        (self.undo, self.redo, self.removed) = (Vec::new(), Vec::new(), Vec::new());
        self.read_css();
        self.read_layout();
        if self.view.borrow().rule.is_some_and(|at| at >= self.draft.window_rules.len()) {
            self.open_rule(None, None);
        }
        self.show_rule();
        // What is being typed in the editor is not taken away.
        if !self.host.field_modified(TextField::Source) {
            self.show_source();
        }
        self.refresh();
    }

    /// Puts the app and window class of the rule that is open into the text boxes.
    fn show_rule(&self) {
        let open = self.opened().map(|(_, rule)| [rule.app.as_str(), rule.class.as_str()]).unwrap_or_default();
        // Only where it differs: each change is reported as typed.
        for (field, pattern) in [TextField::RuleApp, TextField::RuleClass].into_iter().zip(open) {
            if self.host.field_text(field) != pattern {
                self.host.set_field_text(field, pattern);
            }
        }
    }

    /// Takes what is typed in the text boxes as the app and window class of the rule that is open.
    fn take_typed(&mut self) {
        let typed = [TextField::RuleApp, TextField::RuleClass].map(|field| self.host.field_text(field).trim().to_string());
        if let Some(rule) = self.view.borrow().rule.and_then(|at| self.draft.window_rules.get_mut(at)) {
            [rule.app, rule.class] = typed;
        }
    }

    /// The rule that is open, and where it is on the list.
    fn opened(&self) -> Option<(usize, &Rule)> {
        let at = self.view.borrow().rule?;
        Some((at, self.draft.window_rules.get(at)?))
    }

    /// Opens a rule in place of the list, or with none, goes back to the list, to the rule that was open;
    /// `picked` is the window it was made for. What it matches is told among the windows that are open now.
    fn open_rule(&mut self, at: Option<usize>, picked: Option<(String, String)>) {
        let last = self.draft.window_rules.len().saturating_sub(1);
        {
            let mut view = self.view.borrow_mut();
            let cursor = match at {
                Some(_) => Some(0),
                None => view.rule.map(|was| FIRST_RULE + was.min(last)),
            };
            view.rule = at;
            // Back on the list, the rule that was open is in view.
            let scroll = cursor.filter(|_| at.is_none()).map_or(0, |row| (row + 1).saturating_sub(view.visible()));
            (view.cursor, view.scroll, view.scroll_y) = (cursor, scroll, scroll as f64 * ROW as f64);
        }
        self.picked = picked;
        if at.is_some() {
            self.look_at_windows();
        }
        self.show_rule();
    }

    /// Notes the apps and window classes of the windows that are open, as tiler sees them: all but its own. Tests never look at the user's.
    fn look_at_windows(&mut self) {
        if !cfg!(test) {
            let desktops = platform::Desktops::new();
            let open = window::top_level_windows().into_iter().filter(|&hwnd| window::is_top_level_visible(hwnd, &desktops) && !window::is_own(hwnd));
            self.open_windows = open.map(|hwnd| (window::process_name(hwnd), window::class_name(hwnd))).collect();
        }
    }

    fn row_context(&self, need_cells: bool) -> RowContext {
        RowContext {
            theme: self.theme(),
            preset: self.preset(),
            cells: if need_cells { self.cells() } else { Vec::new() },
        }
    }

    fn row(&self, field: Field, ctx: &RowContext) -> Row {
        let draft = &self.draft;
        let lower = |text: &str| text.to_lowercase();
        let button = |label: &str| Value::Button(label.to_string());
        // A button that undoes or replaces says so once it has been clicked, and does it when clicked again.
        let armed = self.armed == Some(Armed::Row(field));
        let sure = |label: &str| button(if armed { "click again" } else { label });
        let (name, label, value) = match field {
            Field::Heading(title) => ("", title.to_string(), Value::None),
            Field::Flag(i) => (FLAGS[i].0, lower(FLAGS[i].1), Value::Toggle(FLAGS[i].3(draft))),
            Field::Number(i) => (NUMBERS[i].0, lower(NUMBERS[i].1), Value::Choice(NUMBERS[i].3(draft).to_string())),
            Field::Autostart => ("Autostart", "start tiler when you sign in".into(), Value::Toggle(self.autostart)),
            Field::Activation => {
                let text = draft.activation_hotkey.as_ref().map_or(String::new(), |keys| lower(&keys::keys_label(keys)));
                ("Activation", "activation hotkey".into(), Value::Keys { text, direct: false })
            }
            Field::Policy => ("Policy", "layout for new windows".into(), Value::Choice(lower(LAYOUTS.iter().find(|l| l.0 == draft.layout).map_or(draft.layout.as_str(), |l| l.1)))),
            Field::Theme => ("Theme", "theme".into(), Value::Choice(lower(&draft.theme))),
            Field::ThemeColor(i) => {
                let mut theme = ctx.theme.clone();
                ("ThemeColor", THEME_COLORS[i].0.into(), Value::Color(*THEME_COLORS[i].1(&mut theme)))
            }
            Field::ThemeLength(i) => {
                let mut theme = ctx.theme.clone();
                ("ThemeLength", THEME_LENGTHS[i].0.into(), Value::Choice(THEME_LENGTHS[i].1(&mut theme).to_string()))
            }
            Field::Corners => ("OutlineCorners", "outline corners".into(), Value::Choice(lower(CORNERS.iter().find(|c| c.0 == draft.outline_corners).map_or("", |c| c.2)))),
            Field::Accent => ("AccentColor", "accent color".into(), Value::Choice(ACCENTS[accent(draft)].0.into())),
            Field::Color(i) => (COLORS[i].0, lower(COLORS[i].1), Value::Color(COLORS[i].3(draft))),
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
                let number = self.chosen().and_then(|(_, column, row)| ctx.cells.iter().position(|cell| (cell.column, cell.row) == (column, row))).map_or(0, |at| at + 1);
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
            Field::Preset => ("Preset", "keys as in".into(), Value::Choice(ctx.preset.map_or("your own".into(), |preset| lower(PRESETS[preset].name)))),
            // Where it goes, as seen from the step that is open: on, back, or out of the tour.
            Field::Step(to) => {
                let step = self.view.borrow().step;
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
            Field::Preset => ctx.preset.map_or_else(|| HELP.iter().find(|h| h.0 == name).map_or("", |h| h.1), |p| PRESETS[p].help),
            _ => HELP.iter().find(|h| h.0 == name).map_or("", |h| h.1),
        };
        let depends = DEPENDS.iter().find(|depends| depends.0 == name);
        let mut row = Row {
            field,
            label,
            value,
            help,
            nested: depends.is_some_and(|depends| !ELSEWHERE.contains(&depends.0)),
            enabled: depends.is_none_or(|depends| depends.1(draft)),
            armed,
        };
        // What is about the layout, the theme or the code as a whole stands under the row that names it.
        match field {
            Field::Autostart => row.enabled &= platform::CAPABILITIES.autostart,
            Field::Edit(_) | Field::File(_) | Field::New(_) => row.nested = true,
            // Nothing to undo about what is as it came, and nothing to import where no code is.
            Field::Reset(subject) => (row.nested, row.enabled) = (true, self.changed(subject)),
            Field::Import(_) => (row.nested, row.enabled) = (true, self.shared.is_some()),
            // Waiting for a window to be clicked; one rule has no other place to go.
            Field::PickWindow => {
                row.enabled &= platform::CAPABILITIES.window_picker;
                row.armed = self.view.borrow().picking;
            }
            Field::Place => row.enabled = self.draft.window_rules.len() > 1,
            _ => {}
        }
        row
    }

    /// Which preset the keys of the draft are, if they are one.
    fn preset(&self) -> Option<usize> {
        settings::preset_keybindings().iter().position(|preset| *preset == self.draft.keybindings)
    }

    /// The rows of a page, reusing a precomputed `RowContext`.
    fn rows_with(&self, page: usize, ctx: &RowContext) -> Vec<Row> {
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
            names.iter().filter_map(field).map(|field| self.row(field, ctx)).collect()
        };
        match page {
            // The ways into the settings, under what the page itself shows.
            HOME => [Field::Heading("set it up"), Field::Door(KEYS), Field::Door(GRID), Field::Door(RULES), Field::Door(THEME), Field::Door(WELCOME)].map(|field| self.row(field, ctx)).into(),
            // What the step offers, and under it the ways on, back and out.
            WELCOME => {
                let step = self.view.borrow().step.min(TOUR.len() - 1);
                let ways = if step == 0 { vec![Field::Step(1), Field::Step(TOUR.len())] } else { vec![Field::Heading("the tour"), Field::Step(step + 1), Field::Step(step - 1)] };
                named(TOUR[step].2).into_iter().chain(ways.into_iter().map(|field| self.row(field, ctx))).collect()
            }
            // What the search box found, of every page: the pages by their names, then under the name of
            // each page what matches there in its name, in what it shows or in what the foot says of
            // it. What needs nothing of its page is changed here; the rest are ways there.
            SEARCH => {
                let query = self.host.field_text(TextField::Search).to_lowercase();
                let words: Vec<&str> = query.split_whitespace().collect();
                let mut rows = Vec::new();
                if words.is_empty() {
                    return rows;
                }
                let found = |text: &str| {
                    let lower = text.to_lowercase();
                    words.iter().all(|word| lower.contains(word))
                };
                let way = |field: Field, label: String, shown: Option<String>, help: &'static str| Row { field, label, value: Value::Link(shown.unwrap_or("go there".into())), help, nested: false, enabled: true, armed: false };
                let pages: Vec<usize> = (0..PAGES.len()).chain([ABOUT, WELCOME]).collect();
                let doors: Vec<Row> = pages.iter().filter(|&&page| found(page_name(page))).map(|&page| way(Field::Door(page), page_name(page).into(), None, PAGE_HELP)).collect();
                rows.extend((!doors.is_empty()).then(|| self.row(Field::Heading("pages"), ctx)).into_iter().chain(doors));
                for &page in pages.iter().filter(|&&page| page != WELCOME) {
                    let mut under = Vec::new();
                    for row in self.rows_with(page, ctx).into_iter().filter(|row| !matches!(row.field, Field::Heading(_))) {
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
                    rows.extend((!under.is_empty()).then(|| self.row(Field::Heading(page_name(page)), ctx)).into_iter().chain(under));
                }
                rows
            }
            ABOUT => {
                let (mut rows, mut section) = (Vec::new(), "");
                for (at, (heading, label, value, _, help)) in facts().into_iter().enumerate() {
                    if heading != section {
                        section = heading;
                        rows.push(self.row(Field::Heading(heading), ctx));
                    }
                    rows.push(Row { field: Field::About(at), label: label.into(), value: Value::Link(value), help, nested: false, enabled: true, armed: false });
                }
                rows
            }
            0 => named(GENERAL),
            LAYOUTS_PAGE => named(LAYOUT),
            THEME => named(APPEARANCE),
            EXPERIMENTS => if platform::CAPABILITIES.native_snap { named(EXPERIMENTAL) } else { Vec::new() },
            // In the order things are decided: which display, which grid, then its cells, and of the chosen
            // one the sizes that can change. With one display, tiling every display is the last row.
            GRID => {
                let (many, every) = (self.displays.len() > 1, named(GRID_SETTINGS));
                let (above, below) = if many { (every, Vec::new()) } else { (Vec::new(), every) };
                let fields = [Field::Grid, Field::Cell].into_iter().chain(self.sizes()).map(|field| self.row(field, ctx));
                many.then(|| self.row(Field::Display, ctx)).into_iter().chain(above).chain(fields).chain(below).collect()
            }
            SHARING => {
                let fields = [Field::Heading("export"), Field::Export, Field::Heading("import"), Field::Clipboard].into_iter().chain((0..PAGES.len()).map(Field::Import));
                fields.map(|field| self.row(field, ctx)).collect()
            }
            // The rule that is open, and what of the window it was made for it matches; or the list (see `FIRST_RULE`).
            RULES if self.view.borrow().rule.is_some() => {
                let fields = self.picked.as_ref().map(|_| Field::Match).into_iter().chain([Field::Pattern(0), Field::Pattern(1), Field::Does, Field::RuleOn, Field::Place, Field::RemoveRule]);
                fields.map(|field| self.row(field, ctx)).collect()
            }
            RULES => {
                let fields = [Field::Heading("new rule"), Field::PickWindow, Field::AddRule, Field::Heading("rules, the first that matches decides")];
                fields.into_iter().chain((0..self.draft.window_rules.len()).map(Field::Rule)).map(|field| self.row(field, ctx)).collect()
            }
            KEYS => {
                let mut rows = named(ACTIVATION);
                for (index, title) in keys::SECTIONS.into_iter().enumerate() {
                    rows.push(self.row(Field::Heading(title), ctx));
                    let bindings = Action::all().iter().enumerate().filter(|(_, info)| info.action.section() == index);
                    rows.extend(bindings.map(|(i, _)| self.row(Field::Binding(i), ctx)));
                }
                rows
            }
            _ => Vec::new(),
        }
    }

    /// Dresses the window in the theme of the draft, which it previews: its palette, which the title
    /// bar and the edit controls take too (light or dark), and its font.
    fn dress_with(&self, draft: &Theme) {
        let family = draft.text_font.clone().unwrap_or_else(|| window::font_family(draft.mono).to_string());
        theme::ink::set(&draft.palette);
        let scale = self.host.scale();
        let dressed = {
            let view = self.view.borrow();
            view.palette == draft.palette && view.family == family && self.dressed_scale.get() == scale
        };
        if dressed {
            return;
        }
        {
            let mut view = self.view.borrow_mut();
            view.palette = draft.palette;
            view.family = family.clone();
            view.scale = scale;
        }
        self.dressed_scale.set(scale);
        self.host.dress(draft.palette, &family, scale);
    }

    /// Brings what is shown up to date with the draft.
    pub(crate) fn refresh(&self) {
        let page = self.view.borrow().page;
        let ctx = self.row_context(page == GRID || page == SEARCH);
        self.dress_with(&ctx.theme);
        let subject = Self::subject(page);
        // The grid of the chosen display as it is drawn, for that display as it is. One of its cells is
        // the chosen one: the first to take a window, until another is clicked. (Not while the mouse
        // holds something there: what it holds is what is drawn.)
        let area = self.display().work_area;
        let (display, last) = ((area.width().max(1), area.height().max(1)), self.displays.len() - 1);
        let (grid, cells) = if page == GRID { (self.grid(), ctx.cells.clone()) } else { (None, Vec::new()) };
        {
            let mut view = self.view.borrow_mut();
            (view.display, view.sideways, view.screen) = (display, display.0 >= display.1, view.screen.min(last));
            if view.grab.is_none() {
                let there = |at: &(usize, usize)| cells.iter().any(|cell| (cell.column, cell.row) == *at);
                view.selected = view.selected.filter(there).or(cells.first().map(|cell| (cell.column, cell.row)));
                (view.grid, view.cells) = (grid, cells);
            }
        }
        // Every display with the lines of its grid, every grid as it would split the chosen one up, and
        // the tools, with why they cannot be used where they cannot.
        let screens = self.displays.iter().filter(|_| page == GRID).map(|d| {
            let cells = self.draft.grid_for(&d.id).map_or(Vec::new(), |grid| grid.preview(d.work_area).into_iter().map(|cell| cell.rect).collect());
            Screen { bounds: d.bounds, cells, label: d.label.to_lowercase(), tiled: self.tiled(d) }
        });
        let gallery = (0..=self.draft.grids.len()).filter(|_| page == GRID).map(|number| self.thumb(number)).collect();
        let (screens, buttons) = (screens.collect(), if page == GRID { TOOLS.map(|tool| self.button(tool)).into() } else { Vec::new() });
        let in_use = self.draft.grid_number(&self.display().id) as usize;
        {
            let mut view = self.view.borrow_mut();
            (view.screens, view.gallery, view.in_use, view.buttons) = (screens, gallery, in_use, buttons);
        }
        let (rows, path) = (self.rows_with(page, &ctx), if page == ABOUT { String::new() } else { self.file(subject).display().to_string() });
        // A rule that is open is named by its place, and what it matches is told under it.
        let open = self.opened().filter(|_| page == RULES).map(|(at, _)| at);
        let title = if page == ABOUT { "the MIT license".into() } else { open.map_or_else(|| self.editor_title(subject), |at| format!("rule {} of {}", at + 1, self.draft.window_rules.len())) };
        let note = open.map_or(String::new(), |at| rule_note(&self.draft.window_rules, at, &self.open_windows));
        // Home says how a command is given, and what dragging does, as the start-up pop-up does.
        let first_steps = if page == HOME {
            crate::app::startup_rows(&self.draft).split_off(1).into_iter().map(|(keys, does)| (keys.to_lowercase(), does)).collect()
        } else {
            Vec::new()
        };
        {
            let mut view = self.view.borrow_mut();
            (view.editor_title, view.editor_path, view.reset_armed, view.rule_note) = (title, path, self.armed == Some(Armed::Everything), note);
            if page == HOME {
                view.first_steps = first_steps;
            }
            let step = TOUR[view.step.min(TOUR.len() - 1)];
            view.tour = [step.0.into(), format!("step {} of {}", view.step, TOUR.len() - 1), step.1.into()];
            view.rows = rows;
            view.cursor = view.cursor.filter(|&c| c < view.rows.len());
            view.scroll = view.scroll.min(view.rows.len().saturating_sub(view.visible()));
            view.clock.tick(); // the page marker or the highlight may have somewhere to go
        }
        self.place_edits();
        self.host.invalidate();
    }

    fn status(&self, text: &str) {
        self.view.borrow_mut().status = text.to_string();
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
        let screen = self.view.borrow().screen.min(self.displays.len() - 1);
        &self.displays[screen]
    }

    /// The display the settings window is on, else the main one.
    fn window_display(&self) -> usize {
        self.host
            .window_center()
            .and_then(|center| self.displays.iter().position(|d| d.bounds.contains(center)))
            .or_else(|| self.displays.iter().position(|d| d.primary))
            .unwrap_or(0)
    }

    /// Whether windows are tiled on this display.
    fn tiled(&self, display: &Display) -> bool {
        self.draft.multi_monitor_support || display.primary
    }

    /// What the foot of the window says of the page while there is nothing else to say.
    fn idle(&self) -> &'static str {
        match self.view.borrow().page {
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
        let (grid, (column, row)) = (self.grid()?, self.view.borrow().selected?);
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
        let mut selected = self.view.borrow().selected;
        let tried = self.work(tool, &mut self.draft.clone(), &mut selected);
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
        let (mut draft, mut selected) = (self.draft.clone(), self.view.borrow().selected);
        match self.work(tool, &mut draft, &mut selected) {
            Ok(note) => {
                self.draft = draft;
                self.view.borrow_mut().selected = selected;
                note.map(String::from)
            }
            Err(why) => Some(why.into()),
        }
    }

    /// The menu of the grid page: the chosen cell's tools and the grid's, or the grid's alone, greyed
    /// where they cannot be used now, with the keys that do the same; their ids are one past their
    /// places in `TOOLS`.
    pub(crate) fn menu_items(&self, cell: bool) -> Vec<(usize, String, bool)> {
        let m = platform::PRIMARY_MOD;
        let keys = [format!("\t{m}+Left"), format!("\t{m}+Right"), format!("\t{m}+Up"), format!("\t{m}+Down"), "\tDel".into(), String::new(), String::new(), String::new()];
        let tools = TOOLS.iter().zip(keys).enumerate().skip(if cell { 0 } else { 5 });
        tools
            .map(|(at, (&tool, key))| {
                let button = self.button(tool);
                let mut label = button.label;
                label.replace_range(..1, &label[..1].to_uppercase());
                (at + 1, label + &key, button.why.is_empty())
            })
            .collect()
    }

    /// Shows the menu of the grid page, at the mouse or at the chosen cell, and uses what is chosen from it.
    fn menu(&mut self, which: u8) -> Option<String> {
        let cell = which & 1 != 0;
        let items = self.menu_items(cell);
        let mut menu: Vec<MenuItem> = items.iter().map(|(id, label, enabled)| Some((*id, label.as_str(), false, *enabled))).collect();
        if cell {
            menu.insert(5, None);
        }
        let client_pos = (which & 2 != 0).then(|| {
            let view = self.view.borrow();
            let wanted = if cell { view.selected.map(|(column, row)| Hit::Cell(column, row)) } else { Some(Hit::Grid(view.in_use)) };
            let place = view.hits.iter().find(|hit| Some(hit.1) == wanted).map_or(view.picture, |hit| hit.0);
            place.center()
        });
        let picked = self.host.popup_menu(&menu, client_pos);
        TOOLS.get(picked.wrapping_sub(1)).and_then(|&tool| self.use_tool(tool))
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

    /// The grids as they are: what undo on the grid page goes back to.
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
    fn file(&self, subject: Subject) -> PathBuf {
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
        let text = match self.view.borrow().page {
            LAYOUTS_PAGE => self.layout_text.clone(),
            // Its paragraphs as the box wraps them, not as the file does.
            ABOUT => LICENSE.replace("\r\n", "\n").split("\n\n").map(|paragraph| paragraph.split_whitespace().collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("\n\n"),
            _ => self.theme().to_css(None),
        };
        self.host.set_field_text(TextField::Source, &text);
    }

    /// Takes what was typed in the editor as the layout or the theme; true if there was anything.
    /// A layout that cannot be read stays in the editor, and what is wrong with it is the error.
    /// A theme is read onto its base, so that what the text leaves out is as the base has it.
    fn apply_text(&mut self, subject: Subject) -> Result<bool, String> {
        if !self.host.field_modified(TextField::Source) {
            return Ok(false);
        }
        let text = self.host.field_text(TextField::Source);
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
        self.host.clipboard_set(&code);
        self.look_at_clipboard();
        format!("Copied a code of {} characters. Paste it to someone, or import it in another tiler.", code.len())
    }

    /// Reads the clipboard and parses what it holds if it is a tiler code.
    fn look_at_clipboard(&mut self) {
        self.code = self.host.clipboard_get().trim().to_string();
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
    fn keep(path: PathBuf, text: &str) -> std::io::Result<()> {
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
    fn store_theme(&mut self, theme: &Theme) {
        let base = self.base_theme();
        self.css = theme.to_css(if self.own_theme() { None } else { Some(&base) });
        self.theme_changed = true;
        let stored = Self::keep(theme::path(&self.draft.theme), &self.css);
        self.status(&stored.map_or_else(|error| format!("Couldn't save the theme: {error}"), |_| "Saved.".into()));
        self.show_source();
    }

    /// The eyedropper is back, with a window or without: a new rule for it goes at the top of the list,
    /// open. What there is to say about it.
    pub(crate) fn picked(&mut self, hwnd: WindowId) -> &'static str {
        self.view.borrow_mut().picking = false;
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
        let mut view = self.view.borrow_mut();
        match view.rule {
            Some(_) => view.rule = Some(to),
            None => {
                view.cursor = Some(FIRST_RULE + to);
                view.scroll = view.scroll.clamp((FIRST_RULE + to + 1).saturating_sub(view.visible()), FIRST_RULE + to);
            }
        }
    }

    /// Takes a rule off the list, for undo to bring back; from the rule itself, back to the list.
    fn remove_rule(&mut self, at: usize) -> Option<String> {
        if at >= self.draft.window_rules.len() {
            return None;
        }
        self.removed.push((at, self.draft.window_rules.remove(at)));
        if self.view.borrow().rule.is_some() {
            self.open_rule(None, None);
        } else {
            // The cursor stays on its row: the rule after it now, or the last.
            let rows = FIRST_RULE + self.draft.window_rules.len();
            let mut view = self.view.borrow_mut();
            view.cursor = view.cursor.map(|row| row.min(rows - 1)).filter(|&row| row >= FIRST_RULE);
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
                let (_, _, number, _, min, max, by) = NUMBERS[i];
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
                let current = *THEME_COLORS[i].1(&mut theme);
                if let Some(color) = self.host.pick_color(current) {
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
                let next = turn(self.view.borrow().screen, self.displays.len());
                {
                    let mut view = self.view.borrow_mut();
                    (view.screen, view.selected) = (next, None);
                }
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
                    self.view.borrow_mut().selected = Some((next.column, next.row));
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
                let now = COLORS[color].3(&self.draft);
                if let Some(picked) = self.host.pick_color(now) {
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
                self.draft.keybindings = settings::preset_keybindings().get(next).cloned().unwrap_or_else(|| self.own_keys.clone().unwrap_or_default());
            }
            Field::Binding(_) | Field::Activation | Field::DragKeys if step == 0 => {
                keys::capture_keys(true);
                self.view.borrow_mut().capturing = Some(field);
            }
            // What a rule of the list does, or the rule that is open.
            Field::Rule(_) | Field::Does => {
                let at = if let Field::Rule(at) = field { Some(at) } else { self.opened().map(|(at, _)| at) };
                if let Some(rule) = at.and_then(|at| self.draft.window_rules.get_mut(at)) {
                    rule.does = DOES[turn(rule.does as usize, DOES.len())].0;
                }
            }
            Field::RuleOn => {
                if let Some(rule) = self.view.borrow().rule.and_then(|at| self.draft.window_rules.get_mut(at)) {
                    rule.on = !rule.on;
                }
            }
            // Where nothing of the window it was made for is matched yet, the arrows start at either end.
            Field::Match => {
                if let (Some(choices), Some(at)) = (self.match_choices(), self.view.borrow().rule) {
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

    fn row_field(&self, row: usize) -> Option<Field> {
        let view = self.view.borrow();
        view.rows.get(row).filter(|r| r.enabled && !view.editor()).map(|r| r.field)
    }

    /// Handles a `ConfigEvent` from the native host.
    pub fn on_event(&mut self, event: ConfigEvent) -> ConfigOutcome {
        // Focus loss cancels any active key capture immediately so global typing is never hijacked.
        if event == ConfigEvent::Deactivated {
            if self.view.borrow().capturing.is_some() {
                self.cancel_capture();
                self.refresh();
            }
            return ConfigOutcome::Nothing;
        }
        if let ConfigEvent::DpiChanged(milli_scale) = event {
            let scale = (milli_scale as f64 / 1000.0).clamp(0.5, 4.0);
            self.host.set_scale(scale);
            self.view.borrow_mut().scale = scale;
            self.dressed_scale.set(0.0);
            self.refresh();
            return ConfigOutcome::Nothing;
        }
        self.view.borrow_mut().notice = false;
        let field = match event {
            ConfigEvent::Primary(row) | ConfigEvent::Back(row) | ConfigEvent::Forward(row) | ConfigEvent::Clear(row) | ConfigEvent::Direct(row) => self.row_field(row),
            _ => None,
        };
        // Clicking away, navigating, searching, or re-clicking a capturing row ends key capture cleanly.
        let was_capturing = self.view.borrow().capturing;
        if was_capturing.is_some() && !matches!(event, ConfigEvent::Activated | ConfigEvent::RuleTyped { .. }) {
            self.cancel_capture();
            if matches!(event, ConfigEvent::Primary(_)) && field == was_capturing {
                self.refresh();
                return ConfigOutcome::Nothing;
            }
        }
        // What is typed in the boxes of a rule is that rule's: what it matches is told as the user types,
        // and saved when they leave the box.
        self.take_typed();
        if event == (ConfigEvent::RuleTyped { commit: false }) {
            self.refresh();
            return ConfigOutcome::Nothing;
        }
        let (page, editing) = {
            let view = self.view.borrow();
            (view.page, view.editor())
        };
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
        if event == ConfigEvent::Activated && !cfg!(test) {
            self.read_displays();
        }
        let (before, display) = (self.grids(), self.display().id.clone());
        // Something to say about what was done, in place of "saved".
        let mut note: Option<String> = None;
        match (event, field) {
            // What the search found that is changed on its own page: a click on it, or a key for it, goes there.
            (ConfigEvent::Primary(_) | ConfigEvent::Back(_) | ConfigEvent::Forward(_) | ConfigEvent::Clear(_) | ConfigEvent::Direct(_), Some(field)) if page == SEARCH && !portable(field) => return self.go_to(field),
            // The search box changed, or the keyboard came to it: what it finds is shown while it holds
            // something, and the page that was open comes back once it holds nothing.
            (ConfigEvent::Search, _) => {
                let typed = !self.host.field_text(TextField::Search).trim().is_empty();
                if typed != (page == SEARCH) {
                    if typed {
                        self.back = page;
                    }
                    return self.on_event(ConfigEvent::Nav(if typed { SEARCH } else { self.back }));
                }
                // What is found is another list now.
                if page == SEARCH {
                    let mut view = self.view.borrow_mut();
                    (view.cursor, view.scroll, view.scroll_y) = (None, 0, 0.0);
                }
            }
            // Esc on what was found: the box is emptied, and the page that was open comes back.
            (ConfigEvent::Edit(_), _) if page == SEARCH => {
                self.host.set_field_text(TextField::Search, "");
                self.host.focus_field(None, false, false);
                return self.on_event(ConfigEvent::Nav(self.back));
            }
            // The tour goes to another step, which comes in from the side it is on, as a page does; or
            // it ends, at home.
            (ConfigEvent::Primary(_), Some(Field::Step(to))) => {
                if to >= TOUR.len() {
                    return self.on_event(ConfigEvent::Nav(HOME));
                }
                let mut view = self.view.borrow_mut();
                (view.shift, view.fade, view.apart) = (if to > view.step { PAGE_SLIDE } else { -PAGE_SLIDE }, 0.0, if to == 0 { 100.0 } else { 0.0 });
                (view.step, view.cursor, view.scroll, view.scroll_y, view.wheel) = (to, None, 0, 0.0, 0);
            }
            // What cannot be undone is done at the second click.
            (ConfigEvent::Primary(_), Some(field @ (Field::Reset(_) | Field::Import(_)))) if armed != Some(Armed::Row(field)) => {
                self.armed = Some(Armed::Row(field));
                note = Some(match field {
                    Field::Reset(subject) if self.own(subject) => "Click again to delete it. This can't be undone.".to_string(),
                    Field::Reset(_) => "Click again to undo everything you changed about it.".to_string(),
                    Field::Import(0) => "Click again to replace all your settings with what the code holds.".to_string(),
                    Field::Import(part) => format!("Click again to replace your {} settings with what the code holds.", PAGES[(part - 1).min(PAGES.len() - 1)]),
                    _ => String::new(),
                });
            }
            (ConfigEvent::Primary(_), Some(Field::Reset(subject))) => note = Some(self.undo(subject)),
            (ConfigEvent::Primary(_), Some(Field::Import(part))) => note = Some(self.import(part)),
            // The rules page: a rule is opened, made, turned on or off, moved, removed and brought back.
            (ConfigEvent::Primary(_), Some(Field::Rule(at))) => self.open_rule(Some(at), None),
            (ConfigEvent::Primary(_), Some(Field::PickWindow)) => {
                self.view.borrow_mut().picking = true;
                self.host.start_window_picker();
                note = Some(PICKING.into());
            }
            (ConfigEvent::Primary(_), Some(Field::AddRule)) => {
                self.draft.window_rules.insert(0, Rule { app: String::new(), class: String::new(), does: Does::NeverTile, on: true });
                self.open_rule(Some(0), None);
                // Shown first, to take the keyboard.
                self.refresh();
                self.host.focus_field(Some(TextField::RuleApp), false, false);
                note = Some(ADDED.into());
            }
            // Into the box, after what it holds.
            (ConfigEvent::Primary(_), Some(Field::Pattern(part))) => {
                let target = if part == 0 { TextField::RuleApp } else { TextField::RuleClass };
                self.host.focus_field(Some(target), false, true);
            }
            (ConfigEvent::Direct(_), Some(Field::Rule(at))) => self.draft.window_rules[at].on ^= true,
            (ConfigEvent::Primary(_), Some(Field::RemoveRule)) | (ConfigEvent::Clear(_), Some(_)) if page == RULES => {
                let at = if let Some(Field::Rule(at)) = field { Some(at) } else { self.opened().map(|(at, _)| at) };
                note = at.and_then(|at| self.remove_rule(at));
            }
            (ConfigEvent::Order { row, down }, _) => {
                let at = match self.view.borrow().rows.get(row).map(|r| r.field) {
                    Some(Field::Rule(at)) => Some(at),
                    _ => self.opened().map(|(at, _)| at),
                };
                if let Some(at) = at {
                    self.move_rule(at, if down { 1 } else { -1 });
                }
            }
            (ConfigEvent::Undo { .. }, _) if page == RULES => {
                note = Some(
                    match self.removed.pop() {
                        Some((at, rule)) => {
                            let at = at.min(self.draft.window_rules.len());
                            self.draft.window_rules.insert(at, rule);
                            let mut view = self.view.borrow_mut();
                            match view.rule {
                                Some(open) => view.rule = Some(open + (open >= at) as usize),
                                None => view.cursor = Some(FIRST_RULE + at),
                            }
                            RESTORED
                        }
                        None => "Nothing to undo.",
                    }
                    .to_string(),
                );
            }
            (ConfigEvent::Edit(_), _) if page == RULES => self.open_rule(None, None),
            (ConfigEvent::Activated, _) if page == RULES => self.look_at_windows(),
            // A cell was chosen in the picture, or the grid was given another shape there.
            (ConfigEvent::GridChanged, _) => {
                let edited = self.view.borrow_mut().edited.take();
                if let Some(edited) = edited {
                    self.edit_grid(|grid| *grid = edited);
                }
            }
            (ConfigEvent::Tool(tool), _) => note = TOOLS.get(tool).and_then(|&tool| self.use_tool(tool)),
            (ConfigEvent::ChooseGrid(number), _) if number <= self.draft.grids.len() => {
                let mut draft = self.draft.clone();
                self.choose(&mut draft, number as i32);
                self.draft = draft;
            }
            (ConfigEvent::Menu(which), _) => note = self.menu(which),
            (ConfigEvent::Display(display), _) if display < self.displays.len() => {
                {
                    let mut view = self.view.borrow_mut();
                    (view.screen, view.selected) = (display, None);
                }
                self.status(self.idle());
            }
            (ConfigEvent::Undo { redo }, _) => {
                let state = if redo { self.redo.pop() } else { self.undo.pop() };
                note = Some(
                    match state {
                        Some(state) => {
                            let now = self.grids();
                            (self.draft.grids, self.draft.grid, self.draft.display_grids) = state;
                            if redo { self.undo.push(now) } else { self.redo.push(now) }
                            if redo { "Redone. Ctrl+Z undoes it again." } else { "Undone. Ctrl+Y redoes it." }
                        }
                        None if redo => "Nothing to redo.",
                        None => "Nothing to undo.",
                    }
                    .to_string(),
                );
            }
            (ConfigEvent::Primary(_), Some(Field::Export)) => note = Some(self.export()),
            (ConfigEvent::Primary(_), Some(Field::Clipboard)) => {
                self.look_at_clipboard();
                note = Some(if self.shared.is_some() { "Found a code. Choose what to take from it." } else { "There's no tiler code on the clipboard. Copy one, then click here again." }.to_string());
            }
            (ConfigEvent::Activated, _) if page == SHARING => self.look_at_clipboard(),
            (ConfigEvent::Primary(_), Some(Field::New(subject))) => note = Some(self.copy_as_new(subject)).filter(|note| !note.is_empty()),
            (ConfigEvent::Primary(_), Some(Field::File(subject))) => platform::reveal(&self.file(subject)),
            (ConfigEvent::RevealFile, _) => platform::reveal(&self.file(subject)),
            (ConfigEvent::Primary(_), Some(Field::Edit(_))) => {
                self.view.borrow_mut().editing = true;
                self.show_source();
                self.place_edits();
                self.host.focus_field(Some(TextField::Source), false, false);
                note = Some("Change the text, then apply. Back also applies; discard puts back what was there.".to_string());
            }
            (ConfigEvent::Edit(1), _) if editing => {
                self.show_source();
                note = Some("Put back what was there.".to_string());
            }
            // Apply, and back, which applies as well: what cannot be read keeps the editor open.
            (ConfigEvent::Edit(which), _) if editing => match self.apply_text(subject) {
                Ok(applied) => {
                    if which == 0 {
                        self.view.borrow_mut().editing = false;
                        self.host.focus_field(None, false, false);
                    }
                    note = applied.then(|| "Applied.".to_string());
                }
                Err(problem) => note = Some(sentence(&problem)),
            },
            (ConfigEvent::Nav(target), _) => {
                // Leaving the editor is going back from it: what cannot be read keeps the page.
                let stays = editing.then(|| self.apply_text(subject).err()).flatten();
                note = stays.as_ref().map(|problem| format!("{} Put it right or discard it first.", sentence(problem)));
                let page = if stays.is_some() { page } else { target.min(WELCOME) };
                if page == SHARING {
                    self.look_at_clipboard();
                }
                // The grid page opens on the display the window is on.
                let here = self.window_display();
                {
                    let mut view = self.view.borrow_mut();
                    if page == GRID && view.page != GRID {
                        (view.screen, view.selected) = (here, None);
                    }
                    if page != view.page {
                        // The page comes in from the side of the list it was chosen on; home with its logo put together.
                        (view.shift, view.fade) = (if nav_y(page) > nav_y(view.page) { PAGE_SLIDE } else { -PAGE_SLIDE }, 0.0);
                        view.apart = if page == HOME || page == WELCOME { 100.0 } else { 0.0 };
                        // (Another page starts at its top: nothing scrolls there. The tour starts at its welcome.)
                        (view.cursor, view.scroll, view.scroll_y, view.wheel, view.editing, view.step) = (None, 0, 0.0, 0, false, 0);
                    }
                    view.page = page;
                    // Out of a rule that is open, to the list or another page.
                    if view.rule.take().is_some() {
                        view.cursor = None;
                    }
                }
                self.picked = None;
                self.status(self.idle());
            }
            (ConfigEvent::Primary(_), Some(Field::Door(page))) => return self.on_event(ConfigEvent::Nav(page)),
            (ConfigEvent::Primary(_), Some(Field::About(at))) => match facts().into_iter().nth(at).map(|fact| fact.3) {
                Some(Opens::License) => {
                    self.view.borrow_mut().editing = true;
                    self.show_source();
                    self.place_edits();
                    self.host.focus_field(Some(TextField::Source), false, false);
                }
                // A web page opens in the browser, as a file does in its program. Not from a test.
                Some(Opens::Web(url)) if !cfg!(test) => platform::open_url(&url),
                Some(Opens::Path(path)) if !cfg!(test) => platform::open_path(&path),
                _ => {}
            },
            // The arrows make a keybinding direct, or not, as a click on "direct" does.
            (ConfigEvent::Direct(_) | ConfigEvent::Back(_) | ConfigEvent::Forward(_), Some(Field::Binding(action))) => note = self.make_direct(action),
            (ConfigEvent::Primary(_), Some(field)) => self.change(field, 0),
            (ConfigEvent::Back(_), Some(field)) => self.change(field, -1),
            (ConfigEvent::Forward(_), Some(field)) => self.change(field, 1),
            (ConfigEvent::Clear(_), Some(Field::Binding(action))) => self.draft.keybindings[action].1 = None,
            (ConfigEvent::Clear(_), Some(Field::Activation)) => self.draft.activation_hotkey = None,
            (ConfigEvent::Clear(_), Some(Field::DragKeys)) => self.draft.drag_modifier.clear(),
            (ConfigEvent::Picked(hwnd), _) => {
                note = Some(self.picked(hwnd).into());
            }
            (ConfigEvent::Reset, _) if armed != Some(Armed::Everything) => {
                self.armed = Some(Armed::Everything);
                note = Some("Click again to reset every setting and key. Your themes and layouts stay.".to_string());
            }
            (ConfigEvent::Reset, _) => {
                self.draft = Settings::default();
                self.read_css();
                self.read_layout();
                self.open_rule(None, None);
                note = Some("Every setting and key is as it came.".to_string());
            }
            (ConfigEvent::Close, _) => {
                // What is in the editor is taken along if it can be read.
                if editing {
                    let _ = self.apply_text(subject);
                }
                return match self.apply() {
                    Some(settings) => ConfigOutcome::Saved { settings: Box::new(settings), close: true },
                    None => ConfigOutcome::Close,
                };
            }
            _ => {}
        }
        // A change made to the grids on their page can be taken back; one made elsewhere (a reset, an
        // import) starts afresh. The list is shared: a grid that is changed is changed wherever it is used.
        let after = self.grids();
        if after != before && !matches!(event, ConfigEvent::Undo { .. }) {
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
            self.view.borrow_mut().notice = true;
        }
        self.refresh();
        settings.map_or(ConfigOutcome::Nothing, |settings| ConfigOutcome::Saved { settings: Box::new(settings), close: false })
    }

    /// Opens the page a setting is on (a door, the page it opens), with the cursor on the setting and
    /// the setting in view.
    fn go_to(&mut self, field: Field) -> ConfigOutcome {
        let ctx = self.row_context(true);
        let page = match field {
            Field::Door(page) => Some(page),
            _ => (0..PAGES.len()).chain([ABOUT]).find(|&page| self.rows_with(page, &ctx).iter().any(|row| row.field == field)),
        };
        let Some(page) = page else { return ConfigOutcome::Nothing };
        let outcome = self.on_event(ConfigEvent::Nav(page));
        {
            let mut view = self.view.borrow_mut();
            view.cursor = view.rows.iter().position(|row| row.field == field);
            let last = view.rows.len().saturating_sub(view.visible());
            view.scroll = view.cursor.map_or(0, |row| row.saturating_sub(view.visible() / 2)).min(last);
            view.clock.tick();
        }
        self.host.invalidate();
        outcome
    }

    /// The key combination asked for with the main action of a keybinding or of the activation hotkey arrived.
    /// Keys that cannot work there, or would do two things at once, are not taken, and the foot says why;
    /// keys another command had are taken from it.
    pub fn on_captured(&mut self, keys: BTreeSet<Key>) -> ConfigOutcome {
        // Either side will do for a modifier.
        let normalized: BTreeSet<Key> = keys.iter().map(|&k| keys::normalize(k)).collect();
        let hotkey = self.draft.activation_hotkey.clone().unwrap_or_default();
        let captured_field = self.view.borrow_mut().capturing.take();
        let note = match captured_field {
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
                    Some(format!("The hotkey didn't change: it needs Ctrl, Alt, Shift or {} together with one other key.", platform::SUPER_KEY))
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
            self.view.borrow_mut().notice = true;
        }
        self.refresh();
        outcome
    }

    #[cfg(test)]
    pub(crate) fn host(&self) -> &H {
        &self.host
    }

    #[cfg(test)]
    pub(crate) fn view(&self) -> &Rc<RefCell<View>> {
        &self.view
    }

    #[cfg(test)]
    pub(crate) fn source(&self) -> String {
        self.host.field_text(TextField::Source)
    }

    #[cfg(test)]
    pub(crate) fn row_of(&self, label: &str) -> usize {
        self.view.borrow().rows.iter().position(|row| row.label == label).unwrap_or_else(|| panic!("no row \"{label}\""))
    }

    #[cfg(test)]
    pub(crate) fn value_of(&self, label: &str) -> String {
        match self.view.borrow().rows.iter().find(|row| row.label == label).map(|row| &row.value) {
            Some(Value::Choice(text) | Value::Button(text) | Value::Link(text)) => text.clone(),
            _ => String::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn shown(&self) -> String {
        self.display().id.clone()
    }

    #[cfg(test)]
    pub(crate) fn set_displays(&mut self, displays: Vec<Display>) {
        self.displays = displays;
        self.refresh();
    }

    #[cfg(test)]
    pub(crate) fn said(&self) -> String {
        self.view.borrow().status.clone()
    }

    #[cfg(test)]
    pub(crate) fn row_count(&self) -> usize {
        self.view.borrow().rows.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Point;
    use crate::render::settings::{FOOT, HEIGHT, HELP_END};
    use crate::theme::Palette;
    use std::cell::{Cell as StdCell, RefCell};
    use std::collections::HashMap;

    /// In-memory `ConfigHost` so every portable settings test runs with zero OS windows on every platform.
    struct MockHost {
        scale: f64,
        fields: RefCell<HashMap<TextField, String>>,
        modified: RefCell<HashMap<TextField, bool>>,
        focused: RefCell<Option<TextField>>,
        clipboard: RefCell<String>,
        dressed_count: StdCell<usize>,
        last_layout: RefCell<FieldLayout>,
    }

    impl MockHost {
        fn new(_view: Rc<RefCell<View>>, scale: f64) -> Self {
            Self {
                scale,
                fields: RefCell::new(HashMap::new()),
                modified: RefCell::new(HashMap::new()),
                focused: RefCell::new(None),
                clipboard: RefCell::new(String::new()),
                dressed_count: StdCell::new(0),
                last_layout: RefCell::new(FieldLayout::default()),
            }
        }

        fn type_in(&self, field: TextField, text: &str) {
            self.fields.borrow_mut().insert(field, text.to_string());
            self.modified.borrow_mut().insert(field, true);
        }
    }

    impl ConfigHost for MockHost {
        fn focus(&self) {}
        fn invalidate(&self) {}
        fn dress(&self, _palette: Palette, _font_family: &str, _scale: f64) {
            self.dressed_count.set(self.dressed_count.get() + 1);
        }
        fn place_fields(&self, layout: &FieldLayout, _scale: f64) {
            *self.last_layout.borrow_mut() = *layout;
        }
        fn field_text(&self, field: TextField) -> String {
            self.fields.borrow().get(&field).cloned().unwrap_or_default()
        }
        fn set_field_text(&self, field: TextField, text: &str) {
            self.fields.borrow_mut().insert(field, text.to_string());
            self.modified.borrow_mut().insert(field, false);
        }
        fn field_modified(&self, field: TextField) -> bool {
            self.modified.borrow().get(&field).copied().unwrap_or(false)
        }
        fn focus_field(&self, field: Option<TextField>, _select_all: bool, _caret_end: bool) {
            *self.focused.borrow_mut() = field;
        }
        fn clipboard_get(&self) -> String {
            self.clipboard.borrow().clone()
        }
        fn clipboard_set(&self, text: &str) {
            *self.clipboard.borrow_mut() = text.to_string();
        }
        fn pick_color(&mut self, _current: u32) -> Option<u32> {
            None
        }
        fn popup_menu(&self, _items: &[MenuItem], _client_pos: Option<Point>) -> usize {
            0
        }
        fn start_window_picker(&self) {}
        fn window_center(&self) -> Option<Point> {
            None
        }
        fn scale(&self) -> f64 {
            self.scale
        }
        fn set_scale(&mut self, scale: f64) {
            self.scale = scale;
        }
    }

    type TestConfig = ConfigController<MockHost>;

    fn test_config(settings: &Settings) -> TestConfig {
        LAST_PAGE.set(HOME);
        ConfigController::with_host(settings, 1.0, MockHost::new)
    }

    fn displays(bounds: &[Rect]) -> Vec<Display> {
        let display = |(at, &bounds): (usize, &Rect)| Display { name: format!("DISPLAY{}", at + 1), id: format!("display {}", at + 1), label: String::new(), bounds, work_area: bounds, scaling: 1.0, refresh_rate: 60, primary: at == 0 };
        bounds.iter().enumerate().map(display).collect()
    }

    fn grid_page(settings: &Settings, bounds: &[Rect]) -> TestConfig {
        let mut config = test_config(settings);
        config.set_displays(displays(bounds));
        config.on_event(ConfigEvent::Nav(GRID));
        config.on_event(ConfigEvent::Display(0));
        config
    }

    const WIDE: Rect = Rect::new(0, 0, 1920, 1080);
    const UPRIGHT: Rect = Rect::new(1920, 0, 3000, 1920);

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
        let colors: BTreeSet<u32> = ACCENTS.iter().map(|&(_, system, custom)| theme::accent_of(&with((system, custom)), Some(0x123456))).collect();
        assert_eq!(3, colors.len());
    }

    #[test]
    fn help_fits_its_place() {
        let tools = ADD_COLUMN.into_iter().chain(ADD_ROW).chain(ADD_CELL).chain([DELETE_CELL, NEW_GRID, FIRST_GRID[0], FIRST_GRID[1], EVEN_OUT, DELETE_GRID]).map(|tool| tool.1);
        let long = Grid::of(&[(1, vec![1]), (1, vec![1, 1]), (3, vec![1; 4]), (1, vec![1; 4]), (1, vec![1; 4]), (1, vec![1; 4])]).label(false);
        let grids = [format!("Puts this grid on this display: {long}."), format!("The grid on this display: {long}.")];
        let notes = [
            NO_GRID,
            NO_CELL,
            LAST_CELL,
            TOO_SMALL,
            ALL_GRIDS,
            NEW_GRID_NOTE,
            DELETED_CELL,
            DELETED_GRID,
            "Deleted the cell. Ctrl+Z brings it back. Also used on displays 1, 3 and 4.",
            NO_GRID_HERE,
            NONE_HELP,
            "Drag to resize. Snaps to halves, thirds, and quarters.",
            "Click to select, drag onto another cell to swap, or right-click for more.",
        ];
        let rules = [RULES_HELP, PICKING, PICKED, CANCELLED, OWN_WINDOW, NO_NAME, ADDED, REMOVED, RESTORED];
        let longest = Action::all().iter().map(|info| info.label.as_str()).max_by_key(|label| label.len()).unwrap_or_default();
        let keys = [format!("The keys didn't change: {}.", direct_needs()), format!("It can't be direct: {}.", direct_needs()), drag_needs(), format!("Saved. {longest} had these keys, and has none now."), format!("The hotkey didn't change: {longest} has those keys.")];
        let about = facts().into_iter().map(|fact| fact.4);
        let home = [HOME_HELP, ABOUT_HELP, SEARCH_HELP, TOUR_HELP, IS_HOTKEY, DRAG_SHIFT, HOTKEY_DRAGS, NO_KEYS_YET, crate::render::settings::CREDIT_HELP].into_iter().chain(PRESETS.iter().map(|preset| preset.help));
        let texts = HELP.iter().map(|help| help.1).chain(POLICY_HELP).chain([KEYS_HELP, OWN_LAYOUT_HELP, IDLE, GRID_HELP, SHARING_HELP]).chain(tools).chain(notes).chain(MOST).chain(rules).chain(home).chain(about).chain(keys.iter().chain(&grids).map(String::as_str));
        assert_eq!(None, texts.clone().filter(|text| text.chars().count() > 96).max_by_key(|text| text.len()));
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
        for name in GENERAL.iter().chain(LAYOUT).chain(GRID_SETTINGS).chain(APPEARANCE).chain(ACTIVATION).chain(EXPERIMENTAL).filter(|name| **name != "Policy" && !name.starts_with('#')) {
            assert!(HELP.iter().any(|help| help.0 == name.trim_end_matches(char::is_numeric)), "{name}");
        }
        for (name, _) in DEPENDS.iter().filter(|depends| !ELSEWHERE.contains(&depends.0)) {
            let follows = |page: &&[&str]| page.windows(2).any(|pair| pair[1] == *name && !pair[0].starts_with('#'));
            assert!([GENERAL, LAYOUT, APPEARANCE].iter().any(follows), "{name}");
        }
    }

    #[test]
    fn the_grid_tools_are_greyed_where_they_cannot_be_used() {
        let at = |grid: Grid, selected| {
            let mut settings = Settings { grid: 1, grids: vec![grid], ..Settings::default() };
            if selected == (9, 9) {
                settings.grids = vec![grid; settings::MOST_GRIDS];
            }
            let config = grid_page(&settings, &[WIDE]);
            config.view.borrow_mut().selected = Some(selected).filter(|at| *at != (9, 9));
            config.refresh();
            let buttons = config.view.borrow().buttons.iter().map(|button| (button.why.is_empty(), button.why.clone())).collect::<Vec<_>>();
            (config, buttons)
        };
        let (mut config, last) = at(Grid::regular(1, 1, Wide::None, 50), (0, 0));
        assert_eq!((false, LAST_CELL.to_string()), last[Tool::DeleteCell as usize]);
        config.on_event(ConfigEvent::Tool(Tool::DeleteCell as usize));
        assert_eq!((LAST_CELL.to_string(), 1), (config.said(), config.draft.grids[0].columns().len()));
        let (_, full) = at(Grid::regular(6, 1, Wide::None, 50), (0, 0));
        assert_eq!([(false, MOST[0].to_string()), (false, MOST[0].to_string())], [full[0].clone(), full[1].clone()]);
        assert_eq!((false, MOST[1].to_string()), at(Grid::regular(2, 4, Wide::None, 50), (0, 0)).1[Tool::AddAbove as usize]);
        assert_eq!((false, ALL_GRIDS.to_string()), at(Grid::regular(2, 1, Wide::None, 50), (9, 9)).1[Tool::NewGrid as usize]);
        let (_, thin) = at(Grid::of(&[(60, vec![1, 1]), (940, vec![1])]), (0, 0));
        assert_eq!((false, TOO_SMALL.to_string()), thin[Tool::AddLeft as usize]);
    }

    #[test]
    fn every_change_to_the_grids_can_be_undone() {
        let mut config = grid_page(&Settings::default(), &[WIDE, UPRIGHT]);
        config.on_event(ConfigEvent::Display(1));
        let mut states = vec![config.grids()];
        let mut change = |config: &mut TestConfig, event: ConfigEvent| {
            config.on_event(event);
            assert!(states.last() != Some(&config.grids()), "nothing changed: {event:?}");
            states.push(config.grids());
        };
        change(&mut config, ConfigEvent::ChooseGrid(2));
        let grids = config.row_of("grid");
        change(&mut config, ConfigEvent::Forward(grids));
        config.view.borrow_mut().selected = Some((0, 0));
        change(&mut config, ConfigEvent::Tool(Tool::AddLeft as usize));
        change(&mut config, ConfigEvent::Tool(Tool::AddBelow as usize));
        let share = config.view.borrow().rows.iter().position(|row| matches!(row.field, Field::CellShare(_))).unwrap();
        change(&mut config, ConfigEvent::Forward(share));
        config.view.borrow_mut().edited = Some(Grid::regular(2, 2, Wide::None, 50));
        change(&mut config, ConfigEvent::GridChanged);
        change(&mut config, ConfigEvent::Tool(Tool::DeleteCell as usize));
        change(&mut config, ConfigEvent::Tool(Tool::EvenOut as usize));
        change(&mut config, ConfigEvent::Tool(Tool::NewGrid as usize));
        change(&mut config, ConfigEvent::Tool(Tool::DeleteGrid as usize));
        change(&mut config, ConfigEvent::ChooseGrid(1));
        change(&mut config, ConfigEvent::ChooseGrid(0));
        for state in states.iter().rev().skip(1) {
            config.on_event(ConfigEvent::Undo { redo: false });
            assert!(*state == config.grids());
        }
        config.on_event(ConfigEvent::Undo { redo: false });
        assert_eq!("Nothing to undo.", config.said());
        for state in states.iter().skip(1) {
            config.on_event(ConfigEvent::Undo { redo: true });
            assert!(*state == config.grids());
        }
        config.on_event(ConfigEvent::Undo { redo: false });
        config.on_event(ConfigEvent::Tool(Tool::NewGrid as usize));
        config.on_event(ConfigEvent::Undo { redo: true });
        assert_eq!("Nothing to redo.", config.said());
    }

    #[test]
    fn a_display_that_is_not_tiled_says_so() {
        let mut config = grid_page(&Settings { grid: 1, multi_monitor_support: false, ..Settings::default() }, &[WIDE, UPRIGHT]);
        let tiled = |config: &TestConfig| config.view.borrow().screens.iter().map(|screen| screen.tiled).collect::<Vec<_>>();
        config.on_event(ConfigEvent::Display(1));
        assert_eq!((vec![true, false], 1), (tiled(&config), config.row_of("tile on every display")));
        assert!(config.view.borrow().buttons[0].why.is_empty(), "the tools work there too");
        let every = config.row_of("tile on every display");
        config.on_event(ConfigEvent::Forward(every));
        assert_eq!((vec![true, true], "Saved."), (tiled(&config), config.said().as_str()));
    }

    #[test]
    fn a_picked_window_makes_a_rule() {
        let rule = |app: &str, class: &str| Ok(Rule { app: app.into(), class: class.into(), does: Does::NeverTile, on: true });
        assert_eq!(rule("firefox", ""), picked_rule(false, "firefox", "MozillaWindowClass"));
        assert_eq!(rule("", "SDL_app"), picked_rule(false, "", "SDL_app"));
        assert_eq!((Err(NO_NAME), Err(OWN_WINDOW)), (picked_rule(false, "", ""), picked_rule(true, "tiler", "TilerSettings")));
    }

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

    #[test]
    fn a_picked_rule_asks_what_to_match() {
        let mut config = test_config(&Settings::default());
        config.on_event(ConfigEvent::Nav(RULES));
        config.open_windows = vec![("firefox".into(), "MozillaWindowClass".into()), ("firefox".into(), "MozillaDialogClass".into())];
        config.draft.window_rules.insert(0, picked_rule(false, "firefox", "MozillaWindowClass").unwrap());
        config.open_rule(Some(0), Some(("firefox".into(), "MozillaWindowClass".into())));
        config.refresh();
        assert_eq!(("app firefox".to_string(), format!("rule 1 of {}", config.draft.window_rules.len())), (config.value_of("match"), config.view.borrow().editor_title.clone()));
        assert!(config.view.borrow().rule_note.starts_with("It matches 2 windows"));
        let row = config.row_of("match");
        config.on_event(ConfigEvent::Forward(row));
        assert_eq!(("", "MozillaWindowClass", "class MozillaWindowClass"), (config.draft.window_rules[0].app.as_str(), config.host.field_text(TextField::RuleClass).as_str(), config.value_of("match").as_str()));
        assert!(config.view.borrow().rule_note.starts_with("It matches 1 window"));
        config.on_event(ConfigEvent::Forward(row));
        assert_eq!("app firefox, class MozillaWindowClass", config.value_of("match"));
        config.host.type_in(TextField::RuleApp, "fire");
        config.on_event(ConfigEvent::RuleTyped { commit: false });
        assert_eq!("as typed", config.value_of("match"));
    }

    #[test]
    fn a_shared_grid_says_so() {
        let mut config = grid_page(&Settings { grid: 1, ..Settings::default() }, &[WIDE, UPRIGHT, Rect::new(0, -1080, 1920, 0)]);
        config.on_event(ConfigEvent::Tool(Tool::AddBelow as usize));
        assert_eq!("Also used on displays 2 and 3.", config.said());
        config.on_event(ConfigEvent::Tool(Tool::NewGrid as usize));
        assert_eq!(NEW_GRID_NOTE, config.said());
        config.on_event(ConfigEvent::Tool(Tool::AddBelow as usize));
        assert!(!config.said().contains("Also"), "{}", config.said());
    }

    fn keys_of(config: &TestConfig, label: &str) -> String {
        match config.view.borrow().rows.iter().find(|row| row.label == label).map(|row| &row.value) {
            Some(Value::Keys { text, .. }) => text.clone(),
            _ => panic!("no keys row \"{label}\""),
        }
    }

    fn press(config: &mut TestConfig, label: &str, keys: &[Key]) {
        let row = config.row_of(label);
        config.on_event(ConfigEvent::Primary(row));
        config.on_captured(keys.iter().copied().collect());
    }

    #[test]
    fn every_command_has_a_row_on_the_keys_page() {
        let mut config = test_config(&Settings::default());
        config.on_event(ConfigEvent::Nav(KEYS));
        let mut bound: Vec<String> = config.view.borrow().rows.iter().filter(|row| matches!(row.field, Field::Binding(_))).map(|row| row.label.clone()).collect();
        let mut commands: Vec<String> = Action::all().iter().map(|info| info.label.to_lowercase()).collect();
        bound.sort();
        commands.sort();
        assert_eq!(commands, bound);
    }

    #[test]
    fn keys_are_never_set_twice() {
        const LEFT: Key = 0x25;
        let label = |action: Action| Action::all().iter().find(|info| info.action == action).unwrap().label.clone();
        let mut config = test_config(&Settings::default());
        config.on_event(ConfigEvent::Nav(KEYS));
        press(&mut config, "move focus up", &[LEFT]);
        assert_eq!((format!("Saved. {} had these keys, and has none now.", label(Action::MoveFocus(crate::tree::Direction::Left))), "left".to_string(), String::new()), (config.said(), keys_of(&config, "move focus up"), keys_of(&config, "move focus left")));
        press(&mut config, "show desktop", &[keys::RSHIFT, keys::LWIN]);
        assert_eq!((IS_HOTKEY.to_string(), "d".to_string()), (config.said(), keys_of(&config, "show desktop")));
        let super_lower = platform::SUPER_KEY.to_lowercase();
        press(&mut config, "activation hotkey", &[keys::LCTRL, LEFT]);
        assert_eq!((format!("The hotkey didn't change: {} has those keys.", label(Action::Move(crate::tree::Direction::Left))), format!("shift + {super_lower}")), (config.said(), keys_of(&config, "activation hotkey")));
        let pause = config.row_of("pause or resume tiling");
        config.on_event(ConfigEvent::Forward(pause));
        assert_eq!(format!("It can't be direct: {}.", direct_needs()), config.said());
        press(&mut config, "pause or resume tiling", &[keys::LALT, 0x7A]);
        config.on_event(ConfigEvent::Back(pause));
        press(&mut config, "pause or resume tiling", &[0x7A]);
        assert_eq!((format!("The keys didn't change: {}.", direct_needs()), format!("{} + f11", platform::ALT_KEY.to_lowercase())), (config.said(), keys_of(&config, "pause or resume tiling")));
        config.on_event(ConfigEvent::Clear(pause));
        config.on_event(ConfigEvent::Direct(pause));
        assert_eq!(NO_KEYS_YET, config.said());
        for (keys, said) in [(&[keys::LSHIFT][..], DRAG_SHIFT.to_string()), (&[keys::LALT, 0x41], drag_needs()), (&[keys::LSHIFT, keys::RWIN], DRAG_SHIFT.to_string())] {
            press(&mut config, "drag a window from anywhere", keys);
            assert_eq!((said, String::new()), (config.said(), keys_of(&config, "drag a window from anywhere")));
        }
        press(&mut config, "drag a window from anywhere", &[keys::RCTRL, keys::LWIN]);
        assert_eq!(format!("{} + {super_lower} + drag", platform::CTRL_KEY.to_lowercase()), keys_of(&config, "drag a window from anywhere"));
        press(&mut config, "activation hotkey", &[keys::LCTRL, keys::RWIN]);
        assert_eq!(HOTKEY_DRAGS, config.said());
        press(&mut config, "activation hotkey", &[keys::LCTRL, keys::LALT]);
        press(&mut config, "drag a window from anywhere", &[keys::RALT, keys::LCTRL]);
        assert_eq!((IS_HOTKEY, format!("{} + {super_lower} + drag", platform::CTRL_KEY.to_lowercase())), (config.said().as_str(), keys_of(&config, "drag a window from anywhere")));
        let drag = config.row_of("drag a window from anywhere");
        config.on_event(ConfigEvent::Clear(drag));
        assert_eq!((String::new(), BTreeSet::new()), (keys_of(&config, "drag a window from anywhere"), config.draft.drag_modifier.clone()));
    }

    /// Key capture must NEVER stay stuck when the user loses focus, navigates away, or re-clicks the row.
    #[test]
    fn key_capture_cancels_on_deactivate_nav_and_reclick() {
        let mut config = test_config(&Settings::default());
        config.on_event(ConfigEvent::Nav(KEYS));
        let row = config.row_of("activation hotkey");
        config.on_event(ConfigEvent::Primary(row));
        assert_eq!(Some(Field::Activation), config.view.borrow().capturing);
        // Window loses focus -> capture is cancelled immediately.
        config.on_event(ConfigEvent::Deactivated);
        assert_eq!(None, config.view.borrow().capturing);
        // Re-clicking the same row while capturing cancels instead of staying stuck.
        config.on_event(ConfigEvent::Primary(row));
        assert_eq!(Some(Field::Activation), config.view.borrow().capturing);
        config.on_event(ConfigEvent::Primary(row));
        assert_eq!(None, config.view.borrow().capturing);
        // Navigating to another page cancels capture.
        config.on_event(ConfigEvent::Primary(row));
        assert_eq!(Some(Field::Activation), config.view.borrow().capturing);
        config.on_event(ConfigEvent::Nav(HOME));
        assert_eq!(None, config.view.borrow().capturing);
    }

    #[test]
    fn dpi_change_updates_scale_and_redresses() {
        let mut config = test_config(&Settings::default());
        let before = config.host.dressed_count.get();
        config.on_event(ConfigEvent::DpiChanged(1500));
        assert_eq!(1.5, config.host.scale());
        assert_eq!(1.5, config.view.borrow().scale);
        assert!(config.host.dressed_count.get() > before);
    }

    #[test]
    fn the_search_finds_settings_on_every_page() {
        let mut config = test_config(&Settings::default());
        config.set_displays(displays(&[WIDE]));
        config.on_event(ConfigEvent::Nav(LAYOUTS_PAGE));
        let search = |config: &mut TestConfig, text: &str| {
            config.host.set_field_text(TextField::Search, text);
            config.on_event(ConfigEvent::Search)
        };
        let page = |config: &TestConfig| config.view.borrow().page;
        let labels = |config: &TestConfig| config.view.borrow().rows.iter().map(|row| row.label.to_lowercase()).collect::<Vec<_>>();
        search(&mut config, "swap with");
        assert_eq!((SEARCH, 5, "keys"), (page(&config), config.row_count(), labels(&config)[0].as_str()));
        let ConfigOutcome::Saved { settings, close: false } = config.on_event(ConfigEvent::Clear(1)) else { panic!("not applied") };
        assert_eq!(1, settings.keybindings.iter().filter(|(_, b)| b.is_none()).count());
        search(&mut config, "Windows  space");
        assert_eq!(vec!["layout", "gap between windows (px)"], labels(&config));
        let ConfigOutcome::Saved { settings, close: false } = config.on_event(ConfigEvent::Forward(1)) else { panic!("not applied") };
        assert_eq!((5, SEARCH), (settings.window_padding, page(&config)));
        search(&mut config, "rules");
        assert_eq!(["pages", "rules"], labels(&config)[..2]);
        if !config.draft.window_rules.is_empty() {
            let first_app = config.draft.window_rules[0].app.to_lowercase();
            search(&mut config, &first_app);
            assert_eq!(vec!["rules", first_app.as_str()], labels(&config));
            config.on_event(ConfigEvent::Primary(1));
            assert!(page(&config) == RULES && config.view.borrow().cursor.and_then(|c| config.view.borrow().rows.get(c).map(|r| r.field)) == Some(Field::Rule(0)));
            config.on_event(ConfigEvent::Search);
            assert_eq!(SEARCH, page(&config));
            config.on_event(ConfigEvent::Edit(0));
            assert_eq!((RULES, String::new()), (page(&config), config.host.field_text(TextField::Search)));
        }
        search(&mut config, "zzzz");
        assert_eq!((SEARCH, 0), (page(&config), config.row_count()));
        search(&mut config, " ");
        assert_ne!(SEARCH, page(&config));
        search(&mut config, "version");
        let about = config.view.borrow().rows.iter().position(|row| matches!(row.field, Field::About(_))).unwrap();
        config.on_event(ConfigEvent::Primary(about));
        assert!(page(&config) == ABOUT && config.view.borrow().cursor.is_some_and(|cursor| {
            let v = config.view.borrow();
            (v.scroll..v.scroll + v.visible()).contains(&cursor)
        }));
    }

    #[test]
    fn a_preset_sets_every_key() {
        let mut own = Settings::default();
        own.keybindings[0].1 = None;
        let mut config = test_config(&own);
        config.on_event(ConfigEvent::Nav(KEYS));
        let row = config.row_of("keys as in");
        let mut seen = vec![config.value_of("keys as in")];
        for _ in 0..=PRESETS.len() {
            config.on_event(ConfigEvent::Forward(row));
            seen.push(config.value_of("keys as in"));
        }
        assert_eq!(vec!["your own", "tiler", "i3", "komorebi", "glazewm", "your own"], seen);
        assert_eq!(own.keybindings, config.draft.keybindings);
        config.on_event(ConfigEvent::Back(row));
        assert_eq!((format!("{} + h", platform::ALT_KEY.to_lowercase()), PRESETS[3].help), (keys_of(&config, "move focus left"), config.view.borrow().rows[row].help));
        config.on_event(ConfigEvent::Primary(row));
        assert_eq!("your own", config.value_of("keys as in"));
    }

    #[test]
    fn the_tour_goes_step_by_step() {
        let mut config = test_config(&Settings::default());
        let state = |config: &TestConfig| {
            let v = config.view.borrow();
            (v.page, v.step)
        };
        let step_to = |config: &TestConfig, to: usize| config.view.borrow().rows.iter().position(|row| row.field == Field::Step(to)).expect("a way there");
        config.on_event(ConfigEvent::Nav(WELCOME));
        let skip = step_to(&config, TOUR.len());
        config.on_event(ConfigEvent::Primary(skip));
        assert_eq!(HOME, state(&config).0);
        let door = config.row_of("take the tour");
        config.on_event(ConfigEvent::Primary(door));
        for (step, (_, said, _)) in TOUR.iter().enumerate() {
            assert_eq!((WELCOME, step), state(&config));
            assert!(config.view.borrow().rows.len() <= config.view.borrow().visible(), "step {step}");
            for (mono, scale) in [false, true].into_iter().flat_map(|mono| [1.0, 1.25, 1.5].map(|scale| (mono, scale))) {
                let font = crate::render::Font { family: window::font_family(mono).into(), size: (13.0f64 * scale).round() as f32, bold: false };
                let (at, (top, bottom)) = (|x: i32| (x as f64 * scale).round() as i32, config.view.borrow().tour_text());
                let (lines, apart) = crate::render::wrapped(&font, said, at(RIGHT) - at(LEFT));
                assert!(lines as i32 * apart <= at(bottom) - at(top), "step {step} in {} x{scale}: {lines} lines", font.family);
            }
            let next = step_to(&config, step + 1);
            config.on_event(ConfigEvent::Primary(next));
        }
        assert_eq!(HOME, state(&config).0);
        config.on_event(ConfigEvent::Primary(door));
        let s1 = step_to(&config, 1);
        config.on_event(ConfigEvent::Primary(s1));
        let preset = config.row_of("keys as in");
        let ConfigOutcome::Saved { settings, close: false } = config.on_event(ConfigEvent::Forward(preset)) else { panic!("not applied") };
        assert_eq!((PRESETS[1].keybindings(), (WELCOME, 1)), (settings.keybindings, state(&config)));
        let s2 = step_to(&config, 2);
        config.on_event(ConfigEvent::Primary(s2));
        let s1 = step_to(&config, 1);
        config.on_event(ConfigEvent::Primary(s1));
        assert_eq!((WELCOME, 1), state(&config));
        drop(config);
        let reopened = ConfigController::with_host(&Settings::default(), 1.0, MockHost::new);
        assert_eq!(HOME, state(&reopened).0);
    }

    #[test]
    fn the_readme_says_the_keys_as_they_come() {
        if !cfg!(windows) {
            return;
        }
        use crate::tree::Direction::Left;
        let readme = include_str!("../README.md");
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

    #[test]
    fn about_names_every_library_tiler_is_built_with() {
        let manifest = include_str!("../Cargo.toml");
        let mut listed = Vec::new();
        let mut include = false;
        for line in manifest.lines().map(str::trim) {
            if line.starts_with('[') {
                include = line == "[dependencies]" || (cfg!(windows) && line == "[target.'cfg(windows)'.dependencies]");
            } else if let Some((name, _)) = line.split_once('=').filter(|_| include && !line.starts_with('#')) {
                listed.push(name.trim().to_string());
            }
        }
        listed.sort();
        let actual: Vec<String> = built_with().into_iter().map(|(name, _)| name.to_string()).collect();
        assert_eq!(listed, actual);
    }
}
