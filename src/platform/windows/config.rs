//! The settings window: compact and drawn by hand in the palette and font of the theme, in the manner
//! of a terminal UI (the terminal look borrows from OpenCode: near-black, monospace, lower case, one
//! warm accent). Rows are painted by `render::settings`; only text entry uses real (edit) controls.
//! Changes are written to settings.json as they are made.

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
use crate::render::settings::{paint, Button, Field, Grab, Hit, Row, Screen, Subject, Value, View, EDITOR_BOTTOM, EDITOR_TOP, EDIT_TOPS, EXCLUSIONS, EXPERIMENTS, GRID, HEIGHT, KEYS, LAYOUTS_PAGE, LEFT, NAV_TOP, PAGES, RIGHT, SHARING, THEME, WIDTH};
use crate::render::Canvas;
use crate::settings::{self, Keybinding, Settings, COLORS, FLAGS, NUMBERS};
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
/// The picture of the grid was used: a cell was chosen in it, or the grid was given another shape there.
pub(super) const EV_GRID: usize = 16;
/// A button of the grid page (see `TOOLS`), or the same from its menu or with a key.
pub(super) const EV_TOOL: usize = 17;
/// A display was clicked on the grid page: which, counted from 0.
pub(super) const EV_DISPLAY: usize = 18;
/// The menu of the grid page was asked for: the grid's, and the chosen cell's too (1); at the mouse, or (2) where the keyboard is.
pub(super) const EV_MENU: usize = 19;
/// Ctrl+Z (0) and Ctrl+Y (1) on the grid page.
pub(super) const EV_UNDO: usize = 20;

const ID_SEARCH: usize = 1;
const ID_PROCESSES: usize = 2;
const ID_CLASSES: usize = 3;
const ID_SOURCE: usize = 4;
/// Never shown: text goes to the clipboard and comes from it by way of this one.
const ID_CODE: usize = 5;

pub(super) const CLASS_NAME: &str = "TilerSettings";
/// What is on each page: headings ("# ...") and under them the settings, by JSON name where there is one.
const GENERAL: &[&str] = &["# startup", "Autostart", "ShowStartupWindow", "NotifyVirtualDesktopServiceIncompatibility", "# commands", "ShowCommandPrompt", "ShowContextHints", "SoundOnFailure", "# mouse", "ModifierMoveWindow", "ModifierMoveWindowAutoFocus"];
/// The grid page starts with these; the rows of the chosen display's grid follow.
const GRID_SETTINGS: &[&str] = &["MultiMonitorSupport"];
const LAYOUT: &[&str] = &["# new windows", "Policy", "Rules", "LayoutFile", "NewLayout", "ResetLayout", "AutoSplitCount", "AutoFloatNewWindows", "FloatGames", "GroupSimilarWindows", "# tiles", "WindowPadding", "# dragging", "DelayReposition", "ShowAffectedWindows", "ShowTiles"];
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

/// What the buttons of the grid page do, in the order they are shown (the chosen cell's three, then
/// the grid's), and what its menu offers: each done one way, whichever way in it is asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Tool {
    /// The cell split side by side, or one above the other: as it is seen, whichever way the display stands.
    SplitAcross,
    SplitDown,
    DeleteCell,
    NewGrid,
    EvenOut,
    DeleteGrid,
}
const TOOLS: [Tool; 6] = [Tool::SplitAcross, Tool::SplitDown, Tool::DeleteCell, Tool::NewGrid, Tool::EvenOut, Tool::DeleteGrid];

/// What the buttons say, and what the foot of the window says of them. Where its column has other cells,
/// a cell is split only along it: the other way, a column is added instead.
const SPLIT_ACROSS: (&str, &str) = ("split left / right", "Splits this cell in two, side by side. The new cell goes on the right.");
const SPLIT_DOWN: (&str, &str) = ("split top / bottom", "Splits this cell in two, one above the other. The new cell goes below.");
const ADD_COLUMN: (&str, &str) = ("add a column", "Its column has other cells, so this adds a new column to the right of this one.");
const ADD_ROW: (&str, &str) = ("add a row", "Its row has other cells, so this adds a new row below this one.");
const DELETE_CELL: (&str, &str) = ("delete cell", "Deletes this cell. The one next to it takes its room.");
const NEW_GRID: (&str, &str) = ("new grid", "Copies this grid to a new one that only this display uses.");
const FIRST_GRID: [(&str, &str); 2] = [("new grid", "Adds a grid of three columns that only this display uses."), ("new grid", "Adds a grid of three rows that only this display uses.")];
const EVEN_OUT: (&str, &str) = ("even out", "Makes the cells the same size, as far as the way they're split up allows.");
const DELETE_GRID: (&str, &str) = ("delete grid", "Takes this grid off the list. Displays that used it have no grid then.");
/// Why a button cannot be used, said in place of what it does; and what was done.
const NO_GRID: &str = "There's no grid on this display. Choose one below, or click new grid.";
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
const ACTIVATION: &[&str] = &["# activation", "Activation", "ActivateOnCapsLock"];
/// What is still being tried out, and may change or go, by the system it belongs to. (Headings are
/// lower case, where "windows" alone would read as the windows tiler tiles.)
const EXPERIMENTAL: &[&str] = &["# microsoft windows", "NativeSnap"];

type Allowed = fn(&Settings) -> bool;

/// Settings that only matter while another allows it. They are listed under that one, indented, and
/// greyed out while it rules them out; the gap between windows is greyed out by one on another page.
const DEPENDS: &[(&str, Allowed)] = &[
    ("WindowPadding", |s| !s.native_snap),
    ("ModifierMoveWindowAutoFocus", |s| s.modifier_move_window),
    ("AutoSplitCount", |s| s.layout == "Classic" || layout::built_in(&s.layout).is_none()),
    ("CustomAccentColor", |s| s.override_accent_color),
];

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
    ("ActivateOnCapsLock", "Tapping Caps Lock also starts a command."),
    ("Autostart", "Start tiler automatically when you sign in."),
    ("MultiMonitorSupport", "Turn this off to tile only your main display."),
    ("ModifierMoveWindow", "Hold Alt and drag anywhere in a window to move it."),
    ("ModifierMoveWindowAutoFocus", "Also focus the window when you move it this way."),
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
    ("Rules", "Opens the rules this layout places new windows by, as text you can change."),
    ("LayoutFile", "Where this layout is kept. Click to show it in the file browser."),
    ("NewLayout", "Copies this layout to a new one of your own, and uses the copy."),
    ("ResetLayout", "Puts a built-in layout back as it came, or deletes one of yours. It asks first."),
    ("Grid", "The grid windows fill first on this display. An empty cell takes no room."),
    ("Cell", "Click a cell to choose it, or go through them here. Right-click it for more."),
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
];

/// What each layout that is built in does, in the order of `LAYOUTS`.
const POLICY_HELP: [&str; 5] = [
    "Picks for you: columns on wide or large displays, else a main window and a column.",
    "New windows open beside the focused one. Full rows and columns split.",
    "Fills the width with columns first, then adds rows inside them.",
    "Each new window takes half of the focused tile.",
    "One big main window, with the others in a column next to it.",
];
const OWN_LAYOUT_HELP: &str = "A layout of your own. Its rules are one row down.";
const KEYS_HELP: &str = "Keys marked direct work without pressing the hotkey first.";
const IDLE: &str = "Changes save automatically.";
/// What the pages without rows of their own say at the foot.
const EXCLUSIONS_HELP: &str = "Never tiled. Regular expressions work. Pick a window adds the window you click next.";
const GRID_HELP: &str = "Windows go in by number. Click a cell to choose it, or right-click it for more.";
const NOT_TILED: &str = "Only the main display is tiled. Turn on tile on every display to tile this one too.";
const SHARING_HELP: &str = "A code holds your settings, your theme and your layout. Only what you changed is in it.";
/// How far the rows of a page travel when it is opened.
const PAGE_SLIDE: f64 = 14.0;

thread_local! {
    static VIEW: RefCell<View> = RefCell::new(View::default());
}

/// What is wrong with text in the editor, as a sentence at the foot of the window.
fn sentence(problem: &str) -> String {
    let mut letters = problem.chars();
    letters.next().map_or(String::new(), |first| first.to_uppercase().chain(letters).collect::<String>() + ".")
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
                // A button that comes under the mouse says what it does, in place of what was just done.
                view.notice &= before == now || !matches!(now, Some(Hit::Button(_)));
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
            Some(Hit::Display(display)) => event(EV_DISPLAY, display),
            Some(Hit::Button(tool)) => event(EV_TOOL, tool),
            Some(Hit::Cell(..) | Hit::Line(..)) | None => {}
        },
        // The menu of the grid page: a right click on a cell, which is then the chosen one, or on the
        // picture around the cells; or the menu key or Shift+F10 (-1), for the chosen cell.
        WM_CONTEXTMENU => {
            let which = VIEW.with_borrow_mut(|view| {
                let mut at = POINT { x, y };
                ScreenToClient(hwnd, &mut at);
                let picture = view.picture;
                match view.hit(at.x, at.y) {
                    _ if view.page != GRID => None,
                    _ if lparam == -1 => Some(2 | !view.cells.is_empty() as usize),
                    Some(Hit::Cell(column, row)) => {
                        view.selected = Some((column, row));
                        Some(1)
                    }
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
            let (page, cursor) = VIEW.with_borrow(|view| (view.page, view.cursor));
            match (wparam as u16, cursor) {
                // Out of the editor first, then out of the window.
                (VK_ESCAPE, _) if VIEW.with_borrow(|view| view.editor()) => event(EV_EDIT, 0),
                (VK_ESCAPE, _) => event(EV_CLOSE, 0),
                (VK_TAB, _) => event(EV_NAV, (page + if GetKeyState(VK_SHIFT as i32) < 0 { PAGES.len() - 1 } else { 1 }) % PAGES.len()),
                // On the grid page a digit chooses a display, the chosen cell goes, and what was changed
                // there is taken back or done again.
                (key @ 0x31..=0x39, _) if page == GRID => event(EV_DISPLAY, (key - 0x31) as usize),
                (VK_DELETE | VK_BACK, _) if page == GRID => event(EV_TOOL, Tool::DeleteCell as usize),
                (0x5A /* Z */, _) if page == GRID && GetKeyState(VK_CONTROL as i32) < 0 => event(EV_UNDO, (GetKeyState(VK_SHIFT as i32) < 0) as usize),
                (0x59 /* Y */, _) if page == GRID && GetKeyState(VK_CONTROL as i32) < 0 => event(EV_UNDO, 1),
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
    /// The font of the edit controls, which are the system's and take one of its making.
    font: std::cell::Cell<isize>,
    /// Every display that is connected, as the commands number them.
    displays: Vec<Display>,
    /// What the grids were before each change made on the grid page, and after each that was taken back.
    undo: Vec<Grids>,
    redo: Vec<Grids>,
}

impl Drop for ConfigWindow {
    fn drop(&mut self) {
        keys::capture_keys(false);
        VIEW.take();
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
            edit(ES_AUTOHSCROLL as u32, LEFT, EDIT_TOPS[0], 256, 18, ID_SEARCH),
            edit(LINES, LEFT, EDIT_TOPS[1], RIGHT - LEFT + 8, 140, ID_PROCESSES),
            edit(LINES, LEFT, EDIT_TOPS[2], RIGHT - LEFT + 8, 140, ID_CLASSES),
            edit(LINES, LEFT, EDIT_TOPS[3], RIGHT - LEFT + 8, EDITOR_BOTTOM - EDITOR_TOP - 16, ID_SOURCE),
            edit(LINES, 0, 0, 10, 10, ID_CODE),
        ];
        // 0xC5: EM_SETLIMITTEXT. A code with a theme and a layout in it is longer than an edit control takes by default.
        unsafe { SendMessageW(edits[4], 0xC5, 0, 0) };
        unsafe { SendMessageW(edits[0], EM_SETCUEBANNER, 1, wide("search").as_ptr() as LPARAM) };
        VIEW.with_borrow_mut(|view| *view = View { scale, status: IDLE.into(), mouse: (-1, -1), marker_y: NAV_TOP as f64, fade: 255.0, ..View::default() });
        let autostart = window::is_autostart_enabled();
        let mut window = ConfigWindow { hwnd, edits, css: String::new(), rules: String::new(), theme_changed: false, armed: None, code: String::new(), shared: None, draft: Settings::default(), saved: Settings::default(), autostart, saved_autostart: autostart, custom_colors: [0xFFFFFF; 16], font: std::cell::Cell::new(0), displays: Vec::new(), undo: Vec::new(), redo: Vec::new() };
        window.read_displays();
        window.reload(settings);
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
        // What was done to the grids before is not what is there now.
        (self.undo, self.redo) = (Vec::new(), Vec::new());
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
            Field::Edit(Subject::Layout) => ("Rules", "rules".into(), button("edit")),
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
            Field::Grid => {
                // Grids that are alike are told apart by their places on the list.
                let (number, upright) = (self.draft.grid_number(&self.display().id), !self.sideways());
                let label = self.grid().map(|grid| grid.label(upright));
                let alike = self.draft.grids.iter().filter(|grid| Some(grid.label(upright)) == label).count() > 1;
                let shown = label.map_or("none".into(), |label| if alike { format!("grid {number} \u{00B7} {label}") } else { label });
                ("Grid", "grid on this display".into(), Value::Choice(shown))
            }
            Field::Cell => {
                let cells = self.cells();
                let at = self.chosen().and_then(|(_, column, row)| cells.iter().position(|cell| (cell.column, cell.row) == (column, row)));
                ("Cell", "cell".into(), Value::Choice(at.map_or("none".into(), |at| format!("{} of {}", at + 1, cells.len()))))
            }
            Field::CellShare(part) => {
                let share = self.chosen().map_or(0, |(grid, column, row)| grid.share(column, (part == 1).then_some(row)));
                // Named for what is seen: on an upright display the columns are rows.
                let names = if self.sideways() { [("ColumnWidth", "column width"), ("CellHeight", "cell height")] } else { [("RowHeight", "row height"), ("CellWidth", "cell width")] };
                (names[part.min(1)].0, names[part.min(1)].1.into(), Value::Choice(format!("{share}%")))
            }
            Field::Import(0) => ("Import", "everything in it".into(), sure("import")),
            Field::Import(part) => ("Import", format!("only {}", PAGES[(part - 1).min(PAGES.len() - 1)]), sure("import")),
        };
        let help = match field {
            Field::Policy => LAYOUTS.iter().position(|l| l.0 == draft.layout).map_or(OWN_LAYOUT_HELP, |i| POLICY_HELP[i]),
            Field::Binding(_) => KEYS_HELP,
            _ => HELP.iter().find(|h| h.0 == name).map_or("", |h| h.1),
        };
        let depends = DEPENDS.iter().find(|depends| depends.0 == name);
        let mut row = Row { field, label, value, help, nested: depends.is_some_and(|depends| depends.0 != "WindowPadding"), enabled: depends.is_none_or(|depends| depends.1(&draft)), armed };
        // What is about the layout, the theme or the code as a whole stands under the row that names it.
        match field {
            Field::Edit(_) | Field::File(_) | Field::New(_) => row.nested = true,
            // Nothing to undo about what is as it came, and nothing to import where no code is.
            Field::Reset(subject) => (row.nested, row.enabled) = (true, self.changed(subject)),
            Field::Import(_) => (row.nested, row.enabled) = (true, self.shared.is_some()),
            // A cell needs a grid, and a share of it more than one to share it out among.
            Field::Cell => row.enabled = self.grid().is_some(),
            Field::CellShare(part) => {
                let counts = self.chosen().map(|(grid, column, _)| (grid.columns().len(), grid.columns()[column].rows().len()));
                (row.nested, row.enabled) = (true, counts.is_some_and(|(columns, rows)| if part == 0 { columns } else { rows } > 1));
            }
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
                "OutlineCorners" => Some(Field::Corners),
                "AccentColor" => Some(Field::Accent),
                "Theme" => Some(Field::Theme),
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
            EXPERIMENTS => named(EXPERIMENTAL),
            GRID => named(GRID_SETTINGS).into_iter().chain([Field::Grid, Field::Cell, Field::CellShare(0), Field::CellShare(1)].map(|field| self.row(field))).collect(),
            SHARING => {
                let fields = [Field::Heading("export"), Field::Export, Field::Heading("import"), Field::Clipboard].into_iter().chain((0..PAGES.len()).map(Field::Import));
                fields.map(|field| self.row(field)).collect()
            }
            KEYS => {
                let mut rows = named(ACTIVATION);
                for (index, title) in keys::SECTIONS.into_iter().enumerate() {
                    rows.push(self.row(Field::Heading(title)));
                    let bindings = Action::all().iter().enumerate().filter(|(_, info)| info.action.section() == index);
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
        // Every display with the lines of its grid, and the buttons, greyed where they cannot be used.
        let screens = self.displays.iter().filter(|_| page == GRID).map(|d| {
            let cells = self.draft.grid_for(&d.id).map_or(Vec::new(), |grid| grid.preview(d.work_area).into_iter().map(|cell| cell.rect).collect());
            Screen { bounds: d.bounds, cells, label: d.label.to_lowercase(), tiled: self.tiled(d) }
        });
        let (screens, buttons) = (screens.collect(), if page == GRID { TOOLS.map(|tool| self.button(tool)).into() } else { Vec::new() });
        VIEW.with_borrow_mut(|view| (view.screens, view.buttons) = (screens, buttons));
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
        let lines = |text: String| text.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
        self.draft.process_ignore_list = lines(self.text(self.edits[1]));
        self.draft.class_ignore_list = lines(self.text(self.edits[2]));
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
            EXCLUSIONS => EXCLUSIONS_HELP,
            GRID if !self.tiled(self.display()) => NOT_TILED,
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

    /// Changes the chosen display's grid, wherever else it is used.
    fn edit_grid(&mut self, change: impl FnOnce(&mut Grid)) {
        let at = (self.draft.grid_number(&self.display().id) as usize).wrapping_sub(1);
        if let Some(grid) = self.draft.grids.get_mut(at) {
            change(grid);
        }
    }

    /// What a button of the grid page says, and what the foot of the window says of it.
    fn tool_text(&self, tool: Tool) -> (&'static str, &'static str) {
        let sideways = self.sideways();
        let alone = self.chosen().is_none_or(|(grid, column, _)| grid.columns()[column].rows().len() == 1);
        match tool {
            Tool::SplitAcross | Tool::SplitDown if (tool == Tool::SplitAcross) == sideways && !alone => if sideways { ADD_COLUMN } else { ADD_ROW },
            Tool::SplitAcross => SPLIT_ACROSS,
            Tool::SplitDown => SPLIT_DOWN,
            Tool::DeleteCell => DELETE_CELL,
            Tool::NewGrid if self.grid().is_none() => FIRST_GRID[!sideways as usize],
            Tool::NewGrid => NEW_GRID,
            Tool::EvenOut => EVEN_OUT,
            Tool::DeleteGrid => DELETE_GRID,
        }
    }

    /// A button of the grid page as it is shown: greyed, and saying why, where it cannot be used now.
    fn button(&self, tool: Tool) -> Button {
        let (label, help) = self.tool_text(tool);
        let tried = self.work(tool, &mut self.draft.clone(), &mut VIEW.with_borrow(|view| view.selected));
        Button { label: label.into(), help: tried.err().unwrap_or(help).into(), enabled: tried.is_ok() }
    }

    /// Does what a button of the grid page does to `draft`, with `selected` the chosen cell: what there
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
        match tool {
            // Across the columns: a column after this one, which this cell's half is where it stands alone.
            Tool::SplitAcross | Tool::SplitDown if (tool == Tool::SplitAcross) == sideways => {
                if !grid.add_column(column) {
                    return Err(if columns >= MOST_COLUMNS { most(false) } else { TOO_SMALL });
                }
                *selected = Some((column + 1, 0));
                Ok(None)
            }
            Tool::SplitAcross | Tool::SplitDown => {
                if !grid.add_row(column, row) {
                    return Err(if rows >= MOST_ROWS { most(true) } else { TOO_SMALL });
                }
                *selected = Some((column, row + 1));
                Ok(None)
            }
            _ => {
                if !grid.remove(column, row) {
                    return Err(LAST_CELL);
                }
                // The one that got its room is the chosen one now.
                *selected = Some(if rows == 1 { (column.saturating_sub(1), 0) } else { (column, row.saturating_sub(1)) });
                Ok(Some(DELETED_CELL))
            }
        }
    }

    /// Uses a button of the grid page, whichever way in it was asked for: what there is to say about it.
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
    /// as the buttons are; their ids are one past their places in `TOOLS`.
    fn menu_items(&self, cell: bool) -> Vec<(usize, String, bool)> {
        let tools = TOOLS.iter().enumerate().skip(if cell { 0 } else { 3 });
        tools.map(|(at, &tool)| {
            let button = self.button(tool);
            let mut label = button.label;
            label.replace_range(..1, &label[..1].to_uppercase());
            (at + 1, if tool == Tool::DeleteCell { label + "\tDel" } else { label }, button.enabled)
        }).collect()
    }

    /// Shows the menu of the grid page, at the mouse or at the chosen cell, and uses what is chosen from it.
    fn menu(&mut self, which: u32) -> Option<String> {
        let cell = which & 1 != 0;
        let items = self.menu_items(cell);
        let mut menu: Vec<MenuItem> = items.iter().map(|(id, label, enabled)| Some((*id, label.as_str(), false, *enabled))).collect();
        if cell {
            menu.insert(3, None);
        }
        let mut at = POINT { x: 0, y: 0 };
        unsafe {
            if which & 2 != 0 {
                let place = VIEW.with_borrow(|view| view.hits.iter().find(|hit| view.selected.is_some_and(|(column, row)| hit.1 == Hit::Cell(column, row))).map_or(view.picture, |hit| hit.0));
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
        if own { format!("Deleted \"{name}\".") } else { format!("{name} is as it came.") }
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
        let Some((mut from, sheet, rules)) = self.shared.clone() else { return "There's no tiler code on the clipboard any more.".into() };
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
            // Rules that cannot be read are left behind: the layout is then as it is here.
            match rules.filter(|rules| layout::Rules::parse(rules, &Self::other_layout).is_ok()) {
                Some(rules) => self.store_rules(rules),
                None => {
                    if !self.own(Subject::Layout) {
                        let _ = Self::keep(layout::path(&self.draft.layout), "");
                    }
                    self.read_rules();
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
            (self.draft.activation_hotkey, self.draft.keybindings) = (from.activation_hotkey.clone(), from.keybindings.clone());
        }
        if part == 0 || page == EXCLUSIONS {
            (self.draft.process_ignore_list, self.draft.class_ignore_list) = (from.process_ignore_list.clone(), from.class_ignore_list.clone());
            self.show_lists();
        }
        self.theme_changed = true;
        if part == 0 { "Imported everything.".into() } else { format!("Imported the {} settings.", PAGES[page.min(PAGES.len() - 1)]) }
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

    /// Makes `rules` (which were read without fault) the rules of the draft's layout and stores them: a layout
    /// that is built in has a file only while it is not as built in.
    fn store_rules(&mut self, rules: String) {
        let as_built = layout::built_in(&self.draft.layout).is_some_and(|built_in| built_in.trim() == rules.trim());
        let stored = Self::keep(layout::path(&self.draft.layout), if as_built { "" } else { &rules });
        (self.rules, self.theme_changed) = (rules, true);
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
        self.status("Click the window to add. Right-click or press any key to cancel.");
    }

    /// The eyedropper is back, with a window or without: its process or its window class goes onto the list.
    pub(super) fn picked(&mut self, list: usize, hwnd: isize) {
        let name = if list == 0 { window::process_name(hwnd) } else { window::class_name(hwnd) };
        // Nothing where there was no window or no telling whose it is, and never tiler itself.
        let nothing = if hwnd == 0 {
            Some("Cancelled: nothing was added.")
        } else if window::is_own(hwnd) {
            Some("That's tiler's own window, which is never tiled anyway.")
        } else if name.is_empty() {
            Some(if list == 0 { "Couldn't tell which app that window belongs to, so nothing was added." } else { "Couldn't read that window's class name, so nothing was added." })
        } else {
            None
        };
        if let Some(nothing) = nothing {
            return self.status(nothing);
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
        // Coming back to the window, the displays may be others.
        if event == EV_LOOK && !cfg!(test) {
            self.read_displays();
        }
        let (before, display) = (self.grids(), self.display().id.clone());
        // Something to say about what was done, in place of "saved".
        let mut note: Option<String> = None;
        match (event, field) {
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
            // A cell was chosen in the picture, or the grid was given another shape there.
            (EV_GRID, _) => {
                if let Some(edited) = VIEW.with_borrow_mut(|view| view.edited.take()) {
                    self.edit_grid(|grid| *grid = edited);
                }
            }
            (EV_TOOL, _) => note = TOOLS.get(argument as usize).and_then(|&tool| self.use_tool(tool)),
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
                let page = if stays.is_some() { page } else { (argument as usize).min(PAGES.len() - 1) };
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
                        // The page comes in from the side of the list it was chosen on.
                        (view.shift, view.fade) = (if page > view.page { PAGE_SLIDE } else { -PAGE_SLIDE }, 0.0);
                        // (Another page starts at its top: nothing scrolls there.)
                        (view.cursor, view.scroll, view.scroll_y, view.editing) = (None, 0, 0.0, false);
                    }
                    view.page = page;
                });
                self.status(self.idle());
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
                note = Some("Click again to reset every setting and key. Your themes and layouts stay.".to_string());
            }
            (EV_RESET, _) => {
                self.draft = Settings::default();
                self.read_css();
                self.read_rules();
                self.show_lists();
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
            _ => {} // the search box or a list changed, the window came to the front, or the row is gone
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
        // That the display shown is not tiled says more than that a change was saved.
        let note = note.or_else(|| (self.idle() == NOT_TILED).then(|| NOT_TILED.into()));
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
                note = (!conflicts.is_empty()).then(|| format!("Saved. These use the same keys: {}.", conflicts.join(", ")));
            }
            Some(Field::Activation) => {
                // Either side will do for a modifier.
                let keys: BTreeSet<Key> = keys.into_iter().map(keys::normalize).collect();
                if settings::is_activation(&keys) {
                    self.draft.activation_hotkey = Some(keys);
                } else {
                    note = Some(format!("The hotkey didn't change: it needs Ctrl, Alt, Shift or {} together with one other key.", super::SUPER_KEY));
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

    /// Where in the window something that can be clicked is, as a mouse message says it.
    #[cfg(test)]
    pub(super) fn spot_of(&self, wanted: Hit) -> LPARAM {
        let r = VIEW.with_borrow(|view| view.hits.iter().find(|hit| hit.1 == wanted).map(|hit| hit.0)).expect("it is in the window");
        ((((r.top + r.bottom) / 2) << 16) | ((r.left + r.right) / 2)) as LPARAM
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
        let tools = [SPLIT_ACROSS, SPLIT_DOWN, ADD_COLUMN, ADD_ROW, DELETE_CELL, NEW_GRID, FIRST_GRID[0], FIRST_GRID[1], EVEN_OUT, DELETE_GRID].map(|tool| tool.1);
        let notes = [NO_GRID, NO_CELL, LAST_CELL, TOO_SMALL, ALL_GRIDS, NEW_GRID_NOTE, DELETED_CELL, DELETED_GRID, "Deleted the cell. Ctrl+Z brings it back. Also used on displays 1, 3 and 4."];
        let texts = HELP.iter().map(|help| help.1).chain(POLICY_HELP).chain([KEYS_HELP, OWN_LAYOUT_HELP, IDLE, EXCLUSIONS_HELP, GRID_HELP, NOT_TILED, SHARING_HELP]).chain(tools).chain(notes).chain(MOST);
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
        // heading. The gap between windows hangs on one on another page, and is not indented.
        for (name, _) in DEPENDS.iter().filter(|depends| depends.0 != "WindowPadding") {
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

    /// The buttons as they are shown: what they say, and whether they can be used.
    fn buttons() -> Vec<(String, bool)> {
        VIEW.with_borrow(|view| view.buttons.iter().map(|button| (button.label.clone(), button.enabled)).collect())
    }

    const WIDE: Rect = Rect::new(0, 0, 1920, 1080);
    const UPRIGHT: Rect = Rect::new(1920, 0, 3000, 1920);

    /// Each button of the grid page does what it says, and so do its menu item and its key, which come
    /// the same way: the menu offers the same, greyed the same, by their places among the buttons.
    #[test]
    fn the_grid_tools_do_what_they_say() {
        let settings = Settings { grid: 1, grids: vec![Grid::regular(2, 1, Wide::None, 50)], ..Settings::default() };
        let mut config = grid_page(&settings, &[WIDE, UPRIGHT]);
        let columns = |config: &ConfigWindow| config.draft.grid_for("display 1").map(|grid| grid.columns().iter().map(|column| column.rows().len()).collect::<Vec<_>>());
        let menu = config.menu_items(true);
        assert_eq!(buttons().iter().map(|button| button.1).collect::<Vec<_>>(), menu.iter().map(|item| item.2).collect::<Vec<_>>());
        assert_eq!(vec![1, 2, 3, 4, 5, 6], menu.iter().map(|item| item.0).collect::<Vec<_>>());
        assert_eq!(vec!["New grid", "Even out", "Delete grid"], config.menu_items(false).iter().map(|item| item.1.as_str()).collect::<Vec<_>>());
        assert_eq!("Delete cell\tDel", menu[2].1);
        // A cell alone in its column splits left / right into two columns, and top / bottom into two cells.
        VIEW.with_borrow_mut(|view| view.selected = Some((0, 0)));
        config.on_event(EV_TOOL, Tool::SplitAcross as u32);
        assert_eq!((Some(vec![1, 1, 1]), Some((1, 0))), (columns(&config), VIEW.with_borrow(|view| view.selected)));
        config.on_event(EV_TOOL, Tool::SplitDown as u32);
        assert_eq!((Some(vec![1, 2, 1]), Some((1, 1))), (columns(&config), VIEW.with_borrow(|view| view.selected)));
        // One that shares its column cannot be split left / right: a column is added beside its own.
        assert_eq!(("add a column".to_string(), true), buttons()[0]);
        config.on_event(EV_TOOL, Tool::SplitAcross as u32);
        assert_eq!(Some(vec![1, 2, 1, 1]), columns(&config));
        // Delete, as the key has it; the cell beside takes its room.
        unsafe { SendMessageW(config.hwnd, WM_KEYDOWN, VK_DELETE as WPARAM, 0) };
        let events: Vec<UiEvent> = super::super::QUEUE.with_borrow_mut(|queue| queue.drain(..).filter_map(|msg| if let Msg::Ui(event) = msg { Some(event) } else { None }).collect());
        let [UiEvent::Config(EV_TOOL, tool)] = events[..] else { panic!("{events:?}") };
        config.on_event(EV_TOOL, tool);
        // Display 2 uses the main display's grid: it changes there too, and the note says so.
        assert_eq!((Some(vec![1, 2, 1]), format!("{DELETED_CELL} Also used on display 2.")), (columns(&config), config.said()));
        config.on_event(EV_TOOL, Tool::EvenOut as u32);
        let grid = config.draft.grid_for("display 1").unwrap();
        assert_eq!([33, 33, 33, 50], [grid.share(0, None), grid.share(1, None), grid.share(2, None), grid.share(1, Some(0))]);
        // A grid of its own, on the main display: what a display not yet seen starts with too.
        // A display the window has not seen yet starts with it; display 2 keeps the one it had.
        config.on_event(EV_TOOL, Tool::NewGrid as u32);
        assert_eq!((2, 2, 2, Some(grid)), (config.draft.grids.len(), config.draft.grid_number("display 1"), config.draft.grid, config.draft.grid_for("display 1")));
        assert_eq!((1, 2), (config.draft.grid_number("display 2"), config.draft.grid_number("not seen yet")));
        config.on_event(EV_TOOL, Tool::DeleteGrid as u32);
        assert_eq!((1, 0, 0), (config.draft.grids.len(), config.draft.grid_number("display 1"), config.draft.grid));
        // With no grid, only a new one can be made, and the others say why not.
        assert_eq!(vec![false, false, false, true, false, false], buttons().iter().map(|button| button.1).collect::<Vec<_>>());
        assert!(VIEW.with_borrow(|view| view.buttons[0].help == NO_GRID));
        // On an upright display, left / right is across its columns' cells: the cell is split side by side.
        config.on_event(EV_DISPLAY, 1);
        VIEW.with_borrow_mut(|view| view.selected = Some((0, 0)));
        config.on_event(EV_TOOL, Tool::SplitAcross as u32);
        assert_eq!(Some(vec![2, 2, 1]), config.draft.grid_for("display 2").map(|grid| grid.columns().iter().map(|column| column.rows().len()).collect::<Vec<_>>()));
        assert_eq!("add a row", buttons()[1].0);
        // Its grid is named as it is seen there.
        assert_eq!("3 rows, 2 columns, tall bottom", config.value_of("grid on this display"));
    }

    /// What cannot be done is greyed, says why, and is not done when it is asked for anyway.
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
            (config, VIEW.with_borrow(|view| view.buttons.iter().map(|button| (button.enabled, button.help.clone())).collect::<Vec<_>>()))
        };
        // The last cell stays; Delete says to delete the grid instead.
        let (mut config, last) = at(Grid::regular(1, 1, Wide::None, 50), (0, 0));
        assert_eq!((false, LAST_CELL.to_string()), last[2]);
        config.on_event(EV_TOOL, Tool::DeleteCell as u32);
        assert_eq!((LAST_CELL.to_string(), 1), (config.said(), config.draft.grids[0].columns().len()));
        // Six columns, four cells in a column, twelve grids: no more.
        assert_eq!((false, MOST[0].to_string()), at(Grid::regular(6, 1, Wide::None, 50), (0, 0)).1[0]);
        assert_eq!((false, MOST[1].to_string()), at(Grid::regular(2, 4, Wide::None, 50), (0, 0)).1[1]);
        assert_eq!((false, ALL_GRIDS.to_string()), at(Grid::regular(2, 1, Wide::None, 50), (9, 9)).1[3]);
        // Halves of what is already small would be too small.
        let thin = Grid::of(&[(60, vec![1]), (940, vec![1])]);
        assert_eq!((false, TOO_SMALL.to_string()), at(thin, (0, 0)).1[0]);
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
            assert!(states.last() != Some(&config.grids()), "nothing changed");
            states.push(config.grids());
        };
        let choice = config.row_of("grid on this display");
        change(&mut config, EV_ON, choice);
        change(&mut config, EV_TOOL, Tool::SplitAcross as u32);
        change(&mut config, EV_TOOL, Tool::SplitDown as u32);
        let share = config.row_of("row height");
        change(&mut config, EV_ON, share);
        VIEW.with_borrow_mut(|view| view.edited = Some(Grid::regular(2, 2, Wide::None, 50)));
        change(&mut config, EV_GRID, 0);
        change(&mut config, EV_TOOL, Tool::DeleteCell as u32);
        change(&mut config, EV_TOOL, Tool::EvenOut as u32);
        change(&mut config, EV_TOOL, Tool::NewGrid as u32);
        change(&mut config, EV_TOOL, Tool::DeleteGrid as u32);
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

    /// A display that is not tiled says so, and what tiles it; its grid can be shaped all the same.
    #[test]
    fn a_display_that_is_not_tiled_says_so() {
        let mut config = grid_page(&Settings { grid: 1, multi_monitor_support: false, ..Settings::default() }, &[WIDE, UPRIGHT]);
        assert_eq!(GRID_HELP, config.said());
        config.on_event(EV_DISPLAY, 1);
        assert_eq!((NOT_TILED, vec![true, false]), (config.said().as_str(), VIEW.with_borrow(|view| view.screens.iter().map(|screen| screen.tiled).collect::<Vec<_>>())));
        assert!(buttons()[0].1, "the buttons work there too");
        // Turned on, it is tiled; turned off again, the foot says so in place of "Saved.".
        let every = config.row_of("tile on every display");
        config.on_event(EV_ON, every);
        assert_eq!("Saved.", config.said());
        config.on_event(EV_ON, every);
        assert_eq!(NOT_TILED, config.said());
    }

    /// A grid that other displays use too says so when it is changed: the change is theirs as well.
    #[test]
    fn a_shared_grid_says_so() {
        let mut config = grid_page(&Settings { grid: 1, ..Settings::default() }, &[WIDE, UPRIGHT, Rect::new(0, -1080, 1920, 0)]);
        config.on_event(EV_TOOL, Tool::SplitDown as u32);
        assert_eq!("Also used on displays 2 and 3.", config.said());
        config.on_event(EV_TOOL, Tool::NewGrid as u32);
        assert_eq!(NEW_GRID_NOTE, config.said());
        config.on_event(EV_TOOL, Tool::SplitDown as u32);
        assert!(!config.said().contains("Also"), "{}", config.said());
    }
}
