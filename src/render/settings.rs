//! The settings window as it is painted: compact and drawn in the palette and font of the theme, in
//! the manner of a terminal UI. Its pages, their rows and where on them the mouse is; what the rows
//! do is the settings window's own (see `platform::ConfigWindow`).

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::LazyLock;

use super::overlay::logo_tiles;
use super::{measure, Align, Canvas, Fit, Font, OPAQUE};
use crate::geom::Rect;
use crate::grid::{Cell, Grid};
use crate::keys;
use crate::theme::ink::{accent, bg, dim, hover, muted, rule, surface, text};
use crate::theme::{self, Palette};
use crate::ui::{approach, Clock};

pub const PAGES: [&str; 8] = ["general", "layout", "grid", "appearance", "keys", "rules", "experimental", "sharing"];
pub const LAYOUTS_PAGE: usize = 1;
pub const GRID: usize = 2;
/// Appearance, which the theme is part of.
pub const THEME: usize = 3;
pub const KEYS: usize = 4;
pub const RULES: usize = 5;
pub const EXPERIMENTS: usize = 6;
pub const SHARING: usize = 7;
/// Not among them: home, first in the list; about, under the key legend; what the search box finds;
/// and the tour a first start opens.
pub const HOME: usize = PAGES.len();
pub const ABOUT: usize = HOME + 1;
pub const SEARCH: usize = ABOUT + 1;
pub const WELCOME: usize = SEARCH + 1;

/// What a page is called, in the list and where the search names it.
pub fn page_name(page: usize) -> &'static str {
    PAGES.get(page).copied().unwrap_or(match page {
        HOME => "home",
        ABOUT => "about",
        SEARCH => "search",
        _ => "tour",
    })
}

// The layout, in unscaled pixels.
pub const WIDTH: i32 = 780;
pub const HEIGHT: i32 = 576;
const NAV: i32 = 176;
pub const LEFT: i32 = NAV + 28;
pub const RIGHT: i32 = WIDTH - 28;
/// Both columns start on this line: the name on the left, the first row on the right.
const TOP: i32 = 18;
/// The search box is first on the left (where its text is, and how wide: in line with the names under
/// it); under it the pages are listed, home first, and about is at the foot of the list's side.
pub const SEARCH_TOP: i32 = TOP;
pub const SEARCH_BOX: (i32, i32) = (27, NAV - 45);
pub const NAV_TOP: i32 = SEARCH_TOP + ROW + 8;
const ABOUT_TOP: i32 = HEIGHT - ROW - 14;
/// The logo on the home page; how far its tiles come from as that opens (in hundredths of the logo,
/// for each tile), and the doors into the settings under what it says.
const HERO: i32 = 84;
const SCATTER: [(f64, f64); 3] = [(0.0, 0.34), (0.16, -0.12), (-0.16, -0.06)];
const HOME_ROWS: i32 = 286;
/// The tour: where the rows of a step start, under what it is called and what it says.
const TOUR_ROWS: i32 = TOP + ROW + 96;
/// How opaque text is that only explains (0 to 255): seen through, it is not taken for something to click.
const TOLD: u32 = 176;
/// What the search says where it finds nothing.
const NOTHING_FOUND: &str = "Nothing found. Try a word from a setting's name, from what it does, or the name of a key.";
/// The second line of what a first step does, where one line is not enough.
const WRAPPED: i32 = 18;
/// What the home page says tiler does, who made it, and what a click on that opens.
const SENTENCE: &str = "Lays your windows out as tiles, side by side, so you don't have to resize and arrange them by hand.";
const CREDIT: &str = "made by Remi Teeple";
pub const CREDIT_HELP: &str = "Opens about: the version, the license, and where to report a problem.";
/// Values end here; the arrow of the row under the cursor goes into the margin after it.
const VALUE_END: i32 = RIGHT - 16;
/// Where a rule of the list says whether it is on; what it does follows.
const RULE_ON: i32 = VALUE_END - 270;
/// The keys that move a rule up or down the list, and undo.
#[cfg(target_os = "macos")]
pub const REORDER: &str = "cmd+\u{2191}\u{2193}";
#[cfg(not(target_os = "macos"))]
pub const REORDER: &str = "ctrl+\u{2191}\u{2193}";
#[cfg(target_os = "macos")]
pub const UNDO_KEY: &str = "cmd+z";
#[cfg(not(target_os = "macos"))]
pub const UNDO_KEY: &str = "ctrl+z";
/// What the rules page says while it has none.
const NO_RULES: &str = "No rules yet. A rule says what tiler does with the windows of an app: never tile them, open them floating, or always tile them. Click pick a window, then the window.";
pub const ROW: i32 = 28;
pub const FOOT: i32 = HEIGHT - 62;
/// The box of the editor, which takes the place of the rows; below it, a line for the path of the file.
pub const EDITOR_TOP: i32 = TOP + ROW + 8;
pub const EDITOR_BOTTOM: i32 = FOOT - ROW - 2;
/// The grid page is rows of its own heights (see `View::place`), in the order of what is decided: the
/// displays, where there are more than one, and under them "tile on every display"; the grids of the
/// list, each pictured `THUMB` across its shorter side at most; the picture of the chosen display's
/// grid, as large as there is room for, with a line under it; and the chosen cell's size, two rows at most.
const STRIP: i32 = 76;
const THUMB: i32 = 30;
const CAPTION: i32 = 24;
/// The round controls on the edges of a cell, how wide.
const CONTROL: i32 = 18;
/// What the picture says of its numbers, and of a display that is not tiled.
const NUMBERS: &str = "Windows fill the cells in the order of their numbers.";
const NOT_TILED_HERE: &str = "This display isn't tiled: turn on tile on every display.";
/// What the picture says of a display with no grid, and the gallery of none while it is in use.
pub const NO_GRID_HERE: &str = "There's no grid on this display: the layout places its windows.";
/// The foot of the window: what the row under the cursor does, or what was just done, in two lines
/// up to here; after it, the button that resets every setting.
pub const HELP_END: i32 = RIGHT - 182;
/// Where the edit controls sit (search, the editor), from the top; the frames around them are painted
/// to suit. Those of rows (see `Value::Typed`) go from here to here, five pixels down in their row.
pub const EDIT_TOPS: [i32; 2] = [SEARCH_TOP + 5, EDITOR_TOP + 8];
pub const BOX_LEFT: i32 = LEFT + 150;
pub const BOX_RIGHT: i32 = VALUE_END;

/// What the rows about a layout or a theme as a whole are about.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Subject {
    Layout,
    Theme,
}

/// What a row edits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Field {
    /// Nothing: the name of the section that follows.
    Heading(&'static str),
    Flag(usize),
    Number(usize),
    Autostart,
    Activation,
    Policy,
    Corners,
    /// Where the accent colour comes from: the theme, the system or the user (see `ACCENTS` of the window).
    Accent,
    Color(usize),
    Binding(usize),
    /// Which theme is in use, and what the one in use is made of (see `THEME_COLORS`, `THEME_LENGTHS`).
    Theme,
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
    /// The grid page: the displays, to choose one; the grids, to choose the one it uses; the picture of
    /// that grid, to choose a cell; and of the chosen cell, the share its column has (0) and the share
    /// it has of its column (1).
    Display,
    Grid,
    Cell,
    CellShare(usize),
    /// The rules page: a rule of the list (counted from 0), and the buttons that make a new one, for a
    /// window that is picked or typed in. Of the rule that is open: what of the picked window it
    /// matches, its app (0) and window class (1), what it does, whether it is on, its place in the
    /// list, and the button that removes it.
    Rule(usize),
    PickWindow,
    AddRule,
    Match,
    Pattern(usize),
    Does,
    RuleOn,
    Place,
    RemoveRule,
    /// The keys page: the keys that, held down, let a window be dragged from anywhere in it; and every
    /// command's keys at once, as another window manager has them (see `settings::PRESETS`).
    DragKeys,
    Preset,
    /// The tour: on to that step of it (one past the last ends it, at home).
    Step(usize),
    /// The home page: a way into that page of the settings.
    Door(usize),
    /// The about page: one of the things it lists (counted from 0), which a click may open.
    About(usize),
}

pub enum Value {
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
    /// A rule of the list: whether it is on, and what it does.
    Rule { on: bool, does: String },
    /// A text box, which the platform puts over the value: what is typed is the box's own.
    Typed,
}

pub struct Row {
    pub field: Field,
    pub label: String,
    pub value: Value,
    pub help: &'static str,
    /// Listed under the setting it depends on, and greyed out unless that one lets it matter.
    pub nested: bool,
    pub enabled: bool,
    /// Clicked once, and waiting to be clicked again before it does what cannot be undone.
    pub armed: bool,
}

/// Something that can be clicked.
#[derive(Clone, Copy, PartialEq)]
pub enum Hit {
    Nav(usize),
    Row(usize),
    Back(usize),
    On(usize),
    Clear(usize),
    Direct(usize),
    Reset,
    /// A rule of the list moves up, or (true) down.
    Order(usize, bool),
    /// A button of the editor (see `EV_EDIT`), and the path below it.
    Edit(usize),
    File,
    /// In the picture of the grid: a cell (its column and its row), and the line after a
    /// column or after a row of it.
    Cell(usize, usize),
    Line(usize, Option<usize>),
    /// On the grid page: a display (counted from 0), a grid of the gallery (0 for none), and a tool,
    /// with the cell it is for where it is one of a cell's controls.
    Display(usize),
    Grid(usize),
    Tool(Tool, Option<(usize, usize)>),
    /// The scrollbar of a scrollable list: the track (jumps toward the click) and the draggable thumb.
    ScrollTrack,
    ScrollThumb,
}

/// What can be done to the grid on its page, however it is asked for (a control, the menu, a key): a
/// cell added beside the chosen one, on a side as the display is seen; the chosen cell deleted; a new
/// grid like the one in use; the cells evened out; the grid in use deleted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tool {
    AddLeft,
    AddRight,
    AddAbove,
    AddBelow,
    DeleteCell,
    NewGrid,
    EvenOut,
    DeleteGrid,
}
pub const TOOLS: [Tool; 8] = [Tool::AddLeft, Tool::AddRight, Tool::AddAbove, Tool::AddBelow, Tool::DeleteCell, Tool::NewGrid, Tool::EvenOut, Tool::DeleteGrid];

/// Adds a cell on that side of this one, as a display that is `sideways` (its columns side by side) or
/// upright shows it: across the columns that is a column beside this cell's own, along them a cell
/// beside it in its column. Where the new cell is, or none where there is no room for one.
pub fn add_beside(grid: &mut Grid, (column, row): (usize, usize), side: Tool, sideways: bool) -> Option<(usize, usize)> {
    let before = matches!(side, Tool::AddLeft | Tool::AddAbove);
    if matches!(side, Tool::AddLeft | Tool::AddRight) == sideways {
        grid.add_column(column, before).then_some((column + !before as usize, 0))
    } else {
        grid.add_row(column, row, before).then_some((column, row + !before as usize))
    }
}

/// Where a cell of the picture (`tile`, as it is drawn) has its controls, `size` wide: one in the middle
/// of each edge, that adds a cell on that side, and one in the top right corner, that deletes it. None
/// where they would not keep apart from each other, from the number in the middle and from the lines
/// around the cell: they yield to the menu and the keys.
pub fn controls(tile: Rect, size: i32) -> Vec<(Rect, Tool)> {
    let gap = size / 3;
    if tile.width() < 3 * size + 4 * gap || tile.height() < 3 * size + 4 * gap {
        return Vec::new();
    }
    let (middle, near, far) = (tile.center(), gap + size / 2, gap + size - size / 2);
    let at = |x: i32, y: i32| Rect::offset_and_size(x - size / 2, y - size / 2, size, size);
    vec![
        (at(tile.left + near, middle.y), Tool::AddLeft),
        (at(tile.right - far, middle.y), Tool::AddRight),
        (at(middle.x, tile.top + near), Tool::AddAbove),
        (at(middle.x, tile.bottom - far), Tool::AddBelow),
        (at(tile.right - far, tile.top + near), Tool::DeleteCell),
    ]
}

/// A display as the grid page draws it: where it is among the others, the cells of its grid there,
/// the monitor's own name (or nothing), and whether it is tiled at all.
pub struct Screen {
    pub bounds: Rect,
    pub cells: Vec<Rect>,
    pub label: String,
    pub tiled: bool,
}

/// A tool of the grid page: what the menu calls it, what the foot of the window says it does, and why
/// it cannot be used now (nothing where it can).
pub struct Button {
    pub label: String,
    pub help: String,
    pub why: String,
}

/// A grid of the list as the gallery shows it: its cells on the chosen display, the other displays that
/// use it (counted from 1), and what the foot of the window says of it.
pub struct Thumb {
    pub cells: Vec<Rect>,
    pub others: Vec<usize>,
    pub help: String,
}

/// What the mouse holds in the settings window (grid lines/cells or the list scrollbar).
#[derive(Clone, Copy, PartialEq)]
pub enum Grab {
    /// The line after this column, or after this row of it.
    Line(usize, Option<usize>),
    /// A cell: where the mouse took hold of it, and whether it has been carried off yet.
    Cell(usize, usize, (i32, i32), bool),
    /// The scrollbar thumb: vertical offset (in client pixels) from the thumb's top where it was grabbed.
    Scroll(i32),
}
/// What the window procedure paints and interprets input against.
#[derive(Default)]
pub struct View {
    pub scale: f64,
    pub page: usize,
    pub rows: Vec<Row>,
    /// The row under the mouse or chosen with the arrow keys.
    pub cursor: Option<usize>,
    /// The first row shown, where there are more than fit; how far the rows are scrolled as drawn
    /// now (unscaled pixels), which glides there; and what the wheel turned that was not yet a row.
    pub scroll: usize,
    pub scroll_y: f64,
    pub wheel: i32,
    /// The status has something to say about what was just done: it is shown in place of the help
    /// of the row under the cursor, until the cursor moves on or something else is done.
    pub notice: bool,
    /// The row (a keybinding or the activation hotkey) waiting for its new keys.
    pub capturing: Option<Field>,
    pub status: String,
    /// What the window is dressed in: the palette, and the family of its text.
    pub palette: Palette,
    pub family: String,
    /// The marker of the page list and the highlight of the row under the cursor, as drawn now
    /// (unscaled pixels from the top, and 0 to 255 for how visible the highlight is). Both glide.
    pub marker_y: f64,
    pub highlight_y: f64,
    pub highlight_h: f64,
    pub highlight_level: f64,
    /// A page that was just opened arrives: its rows are this far (unscaled pixels) from where they
    /// belong, and this visible (0 to 255). From the page above they come from above.
    pub shift: f64,
    pub fade: f64,
    pub clock: Clock,
    pub mouse: (i32, i32),
    /// The next window clicked makes a new rule.
    pub picking: bool,
    /// The rules page shows this rule, open, in place of the list, and what it matches now under it.
    pub rule: Option<usize>,
    /// The home page: how far the tiles of the logo still have to go to their places (in hundredths of
    /// the way, gliding as windows do when they are tiled), and how a command is given and what dragging
    /// does, as the start-up pop-up says it.
    pub apart: f64,
    pub first_steps: Vec<(String, String)>,
    /// The tour: the step it is at, and what that step is called, how far along it is, and what it says.
    pub step: usize,
    pub tour: [String; 3],
    pub rule_note: String,
    /// The layout page or the appearance page shows its editor in place of its rows: what it is
    /// editing, and the file that is kept in.
    pub editing: bool,
    pub editor_title: String,
    pub editor_path: String,
    /// "Reset to defaults" was clicked once, and waits to be clicked again.
    pub reset_armed: bool,
    /// The grid page draws the display as it is split up, to be clicked and dragged: the
    /// size of the display and whether its columns are side by side; the grid (while
    /// a line is dragged, as that makes it) and its cells in the order windows are put into them;
    /// the cell that is chosen; where the display is drawn; what the mouse holds; and what the
    /// mouse made of the grid, for the application to take.
    pub display: (i32, i32),
    pub sideways: bool,
    pub grid: Option<Grid>,
    pub cells: Vec<Cell>,
    pub selected: Option<(usize, usize)>,
    pub picture: Rect,
    pub grab: Option<Grab>,
    pub edited: Option<Grid>,
    /// Every display that is connected (in the order the commands number them), the one whose grid
    /// is edited; the grids it can use, none first, and the number of the one it uses; and the tools,
    /// in the order of `TOOLS`.
    pub screens: Vec<Screen>,
    pub screen: usize,
    pub gallery: Vec<Thumb>,
    pub in_use: usize,
    pub buttons: Vec<Button>,
    /// Where things were painted last, topmost last.
    pub hits: Vec<(Rect, Hit)>,
}

impl View {
    /// The editor is open in place of the rows (on the about page, to read the license).
    pub fn editor(&self) -> bool {
        self.editing && matches!(self.page, LAYOUTS_PAGE | THEME | ABOUT)
    }

    pub fn rows_top(&self) -> i32 {
        match self.page {
            HOME => HOME_ROWS,
            WELCOME => self.tour_text().1 + 8,
            RULES if self.rule.is_some() => EDITOR_TOP,
            _ => TOP,
        }
    }

    pub fn visible(&self) -> usize {
        match self.page {
            _ if self.editor() => 0,
            GRID => self.rows.len(),
            _ => ((FOOT - 6 - self.rows_top()) / ROW) as usize,
        }
    }

    /// Where a row is, from the top of the rows, and how high. On the grid page the displays, the
    /// grids and the picture are rows of their own heights: the picture has what is left, as though
    /// every row of size a cell of this grid can have were there (so it keeps its size from cell to
    /// cell); and with one display the last row is at the foot.
    pub fn place(&self, index: usize) -> (i32, i32) {
        if self.page != GRID {
            return (ROW * index as i32, ROW);
        }
        let (room, many) = (FOOT - 6 - TOP, self.screens.len() > 1);
        let height = |field: Field| match field {
            Field::Display => STRIP,
            Field::Grid => self.thumb() + if many { 26 } else { 14 },
            Field::Cell => 0,
            _ => ROW,
        };
        let sizes = self.rows.iter().filter(|row| matches!(row.field, Field::CellShare(_))).count() as i32;
        let most = self.grid.map_or(0, |grid| (grid.columns().len() > 1) as i32 + grid.columns().iter().any(|column| column.rows().len() > 1) as i32);
        let picture = room - self.rows.iter().map(|row| height(row.field)).sum::<i32>() - (most - sizes).max(0) * ROW;
        let height = |field: Field| if field == Field::Cell { picture } else { height(field) };
        match self.rows.get(index) {
            Some(row) if index + 1 == self.rows.len() && !many && !matches!(row.field, Field::CellShare(_)) => (room - ROW, ROW),
            Some(row) => (self.rows[..index].iter().map(|row| height(row.field)).sum(), height(row.field)),
            None => (room, 0),
        }
    }

    /// Where a step of the tour says what it is about, from the top and down to where: the first one
    /// under the logo, as home has it, the others under their names.
    pub fn tour_text(&self) -> (i32, i32) {
        if self.step == 0 { (TOP + 128 + ROW, HOME_ROWS - 8) } else { (TOP + ROW + 6, TOUR_ROWS - 8) }
    }

    /// How high the gallery pictures a grid: `THUMB`, or on an upright display as high as makes it `THUMB` wide.
    pub fn thumb(&self) -> i32 {
        (THUMB * self.display.1.max(1) / self.display.0.max(1)).max(THUMB)
    }

    /// Where the highlight belongs: the top of the row under the cursor and how high it is, if that row is in view.
    pub fn highlight_goal(&self) -> Option<(f64, f64)> {
        let cursor = self.cursor.filter(|&cursor| (self.scroll..self.scroll + self.visible()).contains(&cursor))?;
        let ((at, height), (first, _)) = (self.place(cursor), self.place(self.scroll));
        Some(((self.rows_top() + at - first) as f64, height as f64))
    }

    /// Moves marker, page, rows and highlight a step towards where they belong; true once they are there.
    pub fn step(&mut self, seconds: f64) -> bool {
        let (marker, highlight, scroll) = (nav_y(self.page) as f64, self.highlight_goal(), (ROW * self.scroll as i32) as f64);
        self.marker_y = approach(self.marker_y, marker, seconds);
        self.apart = approach(self.apart, 0.0, seconds);
        self.scroll_y = approach(self.scroll_y, scroll, seconds);
        (self.shift, self.fade) = (approach(self.shift, 0.0, seconds), approach(self.fade, 255.0, seconds));
        // Appearing, the highlight starts where it belongs; from row to row it travels, and grows or
        // shrinks to the row's height.
        if let Some((y, height)) = highlight {
            let appearing = self.highlight_level == 0.0;
            self.highlight_y = if appearing { y } else { approach(self.highlight_y, y, seconds) };
            self.highlight_h = if appearing { height } else { approach(self.highlight_h, height, seconds) };
        }
        let level = if highlight.is_some() { 255.0 } else { 0.0 };
        self.highlight_level = approach(self.highlight_level, level, seconds);
        self.marker_y == marker && self.apart == 0.0 && self.scroll_y == scroll && self.shift == 0.0 && self.fade == 255.0 && self.highlight_level == level && highlight.is_none_or(|(y, height)| self.highlight_y == y && self.highlight_h == height)
    }

    pub fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)).map(|h| h.1)
    }

    /// Scrollbar geometry in scaled client pixels: `(track_top, track_height, thumb_top, thumb_height)`.
    /// `None` when the current list fits without scrolling.
    pub fn scrollbar_metrics(&self) -> Option<(i32, i32, i32, i32)> {
        let visible = self.visible();
        if self.rows.len() <= visible || visible == 0 {
            return None;
        }
        let s = |v: i32| (v as f64 * self.scale).round() as i32;
        let top = s(self.rows_top() + self.shift.round() as i32);
        let track = s(ROW * visible as i32).max(1);
        let max_scroll = self.rows.len().saturating_sub(visible) as f64;
        let thumb_h = ((track as f64 * visible as f64 / self.rows.len() as f64).round() as i32).max(s(24)).min(track);
        let fraction = (self.scroll_y / (ROW as f64 * max_scroll).max(1.0)).clamp(0.0, 1.0);
        let thumb_top = top + ((track - thumb_h) as f64 * fraction).round() as i32;
        Some((top, track, thumb_top, thumb_h))
    }

    /// Jumps the scroll position so the scrollbar thumb tracks a drag or track click at `y` (client pixels).
    pub fn scroll_to_thumb_top(&mut self, thumb_top: i32, immediate: bool) {
        let Some((top, track, _, thumb_h)) = self.scrollbar_metrics() else { return };
        let max_scroll = self.rows.len().saturating_sub(self.visible());
        let travel = (track - thumb_h).max(1) as f64;
        let fraction = ((thumb_top - top) as f64 / travel).clamp(0.0, 1.0);
        let target = (fraction * max_scroll as f64).round() as usize;
        self.scroll = target.min(max_scroll);
        if immediate {
            self.scroll_y = (ROW * self.scroll as i32) as f64;
        }
        self.hover();
    }

    /// Starts holding a scrollbar thumb or clicking the track. Returns `true` if handled.
    pub fn grab_scrollbar(&mut self, y: i32, hit: Hit) -> bool {
        let Some((_, _, thumb_top, thumb_h)) = self.scrollbar_metrics() else { return false };
        match hit {
            Hit::ScrollThumb => {
                self.grab = Some(Grab::Scroll(y - thumb_top));
                true
            }
            Hit::ScrollTrack => {
                self.scroll_to_thumb_top(y - thumb_h / 2, false);
                if let Some((_, _, new_top, _)) = self.scrollbar_metrics() {
                    self.grab = Some(Grab::Scroll(y - new_top));
                }
                true
            }
            _ => false,
        }
    }

    /// Whether the point `(x, y)` is over a link-like target that warrants a pointing-hand cursor.
    pub fn is_link_hit(&self, x: i32, y: i32) -> bool {
        match self.hit(x, y) {
            Some(Hit::File) => true,
            Some(Hit::Nav(ABOUT)) if self.page == HOME && y > ((FOOT - 6 - ROW - 4) as f64 * self.scale) as i32 => true,
            Some(Hit::Row(i)) => self.rows.get(i).is_some_and(|row| row.enabled && matches!(row.value, Value::Link(_))),
            _ => false,
        }
    }

    /// The mouse moved while it holds something (a grid line, a grid cell, or the scrollbar thumb).
    /// Returns false when nothing is held.
    pub fn carry(&mut self, x: i32, y: i32) -> bool {
        let Some(grab) = self.grab else { return false };
        self.mouse = (x, y);
        match (grab, self.grid) {
            (Grab::Scroll(offset), _) => {
                self.scroll_to_thumb_top(y - offset, true);
            }
            (Grab::Line(column, row), Some(mut grid)) => {
                // Where on the display the mouse is, along the way this line moves.
                let (size, along_x) = ((self.picture.right - self.picture.left).max(1) as f64 / self.display.0.max(1) as f64, row.is_none() == self.sideways);
                let at = if along_x { (x - self.picture.left) as f64 / size } else { (y - self.picture.top) as f64 / size };
                // The two it runs between, from where the one starts to where the other ends.
                let cell = |column: usize, row: usize| self.cells.iter().find(|cell| (cell.column, cell.row) == (column, row)).map(|cell| cell.rect);
                let pair = match row {
                    None => cell(column, 0).zip(cell(column + 1, 0)),
                    Some(row) => cell(column, row).zip(cell(column, row + 1)),
                };
                if let Some((first, second)) = pair {
                    let (from, to) = if along_x { (first.left, second.right) } else { (first.top, second.bottom) };
                    // Gently, it takes the halves, thirds and quarters of the display, and the lines of
                    // the columns beside it, within a few pixels of the mouse; else a whole hundredth.
                    let extent = if along_x { self.display.0 } else { self.display.1 } as f64;
                    let fractions = [2, 3, 4].into_iter().flat_map(|parts| (1..parts).map(move |part| extent * part as f64 / parts as f64));
                    let beside = self.cells.iter().filter(|cell| row.is_some() && cell.column.abs_diff(column) == 1).map(|cell| if along_x { cell.rect.right } else { cell.rect.bottom } as f64);
                    let near = |line: &f64| (line - at).abs() <= 5.0 * self.scale / size;
                    let whole = (at * 100.0 / extent).round() * extent / 100.0;
                    let at = fractions.chain(beside).filter(near).min_by(|a, b| (a - at).abs().total_cmp(&(b - at).abs())).unwrap_or(whole);
                    grid.divide(column, row, (at - from as f64) / (to - from).max(1) as f64);
                    (self.grid, self.cells) = (Some(grid), grid.preview(crate::geom::Rect::new(0, 0, self.display.0.max(1), self.display.1.max(1))));
                }
            }
            (Grab::Cell(column, row, from, carried), _) => {
                // A few pixels are a click that was not quite still.
                let off = (x - from.0).abs().max((y - from.1).abs()) > 4;
                self.grab = Some(Grab::Cell(column, row, from, carried || off));
            }
            _ => {}
        }
        true
    }

    /// The mouse let go of what it held. Returns `true` if a grid cell or line was released.
    pub fn let_go(&mut self, x: i32, y: i32) -> bool {
        match self.grab.take() {
            Some(Grab::Scroll(_)) => false,
            Some(Grab::Line(..)) => {
                self.edited = self.grid;
                true
            }
            Some(Grab::Cell(column, row, _, false)) => {
                self.selected = Some((column, row));
                true
            }
            Some(Grab::Cell(column, row, ..)) => {
                let under = |r: &Rect| (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y);
                let onto = self.hits.iter().find_map(|(r, hit)| match *hit {
                    Hit::Cell(c, r2) if under(r) && (c, r2) != (column, row) => Some((c, r2)),
                    _ => None,
                });
                if let (Some(onto), Some(mut grid)) = (onto, self.grid) {
                    grid.trade((column, row), onto);
                    // It is still the chosen one, where it is now.
                    (self.edited, self.selected) = (Some(grid), Some(if onto.0 == column { onto } else { (onto.0, row) }));
                }
                true
            }
            None => false,
        }
    }

    /// Puts the cursor on the row under the mouse: the one that is there once the rows have come to
    /// rest, so that the highlight stays with the mouse while they scroll.
    /// (The grid page's displays, grids and picture are not rows the mouse goes over: what is in them is.)
    pub fn hover(&mut self) {
        let (x, y) = ((self.mouse.0 as f64 / self.scale) as i32, (self.mouse.1 as f64 / self.scale) as i32);
        let at = y - self.rows_top() + self.place(self.scroll).0;
        let row = (self.scroll..(self.scroll + self.visible()).min(self.rows.len())).find(|&row| (self.place(row).0..self.place(row).0 + self.place(row).1).contains(&at));
        if let Some(row) = row.filter(|&row| (LEFT - 12..RIGHT + 12).contains(&x) && self.place(row).1 == ROW && !matches!(self.rows[row].field, Field::Heading(_))) {
            self.notice &= self.cursor == Some(row);
            self.cursor = Some(row);
        }
    }

    /// Moves the row cursor (keyboard) and keeps it in view. Headings are passed over.
    pub fn move_cursor(&mut self, by: isize) {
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

    /// Moves the row cursor by a full page (`dir` = -1 for PageUp, +1 for PageDown).
    pub fn page_step(&mut self, dir: isize) {
        let visible = self.visible();
        if visible == 0 || self.rows.is_empty() {
            return;
        }
        let step = visible.saturating_sub(2).max(1) as isize;
        if self.cursor.is_none() {
            self.cursor = Some(self.scroll.min(self.rows.len() - 1));
        }
        self.move_cursor(dir * step);
    }

    /// Moves the row cursor to the first (`end == false`, Home) or last (`end == true`, End) non-heading row.
    pub fn jump_edge(&mut self, end: bool) {
        if self.visible() == 0 || self.rows.is_empty() {
            return;
        }
        let heading = |row: usize| matches!(self.rows.get(row), Some(Row { field: Field::Heading(_), .. }));
        let target = if end {
            (0..self.rows.len()).rev().find(|&i| !heading(i))
        } else {
            (0..self.rows.len()).find(|&i| !heading(i))
        };
        if let Some(target) = target {
            (self.cursor, self.notice) = (Some(target), false);
            let first = if target > 0 && heading(target - 1) { target - 1 } else { target };
            self.scroll = if end { self.rows.len().saturating_sub(self.visible()) } else { first.min(self.rows.len().saturating_sub(self.visible())) };
        }
    }
}
/// Where a page is named on the left: home is first in the list (the tour is part of it), the others
/// follow, about is at the foot, and what the search found is by its box.
pub fn nav_y(page: usize) -> i32 {
    match page {
        HOME | WELCOME => NAV_TOP,
        ABOUT => ABOUT_TOP,
        SEARCH => SEARCH_TOP,
        _ => NAV_TOP + ROW * (page as i32 + 1),
    }
}

/// What the keyboard does on the page as it is now, as the lower left says it, where a terminal program
/// would: a page's own keys first. Enter (or space) does what a click does.
pub fn legend(view: &View) -> Vec<(&'static str, &'static str)> {
    let usual = [("\u{2191}\u{2193}", "move"), ("\u{2190}\u{2192}", "change"), ("enter", "select"), ("tab", "next page"), ("esc", "close")];
    match view.page {
        _ if view.editor() => vec![("esc", "back")],
        HOME | ABOUT => vec![usual[0], ("enter", "open"), usual[3], usual[4]],
        SEARCH => vec![usual[0], usual[1], usual[2], ("esc", "back")],
        WELCOME => vec![usual[0], usual[1], usual[2], usual[4]],
        KEYS => vec![usual[0], ("enter", "set keys"), ("\u{2190}\u{2192}", "direct"), ("del", "clear"), usual[3], usual[4]],
        RULES if view.rule.is_some() => vec![usual[0], usual[1], usual[2], (REORDER, "reorder"), ("del", "remove"), ("esc", "back")],
        RULES => vec![usual[0], usual[1], ("enter", "open"), ("space", "on / off"), (REORDER, "reorder"), ("del", "remove"), (UNDO_KEY, "undo"), usual[3], usual[4]],
        GRID => vec![usual[0], usual[1], ("enter", "menu"), ("del", "delete"), (UNDO_KEY, "undo"), usual[3], usual[4]],
        _ => usual.to_vec(),
    }
}

/// The button at the foot that resets every setting and key, and what it says once clicked, waiting
/// for a second click.
const RESET_LABELS: [&str; 2] = ["reset all settings", "click again to reset"];
/// What a row of keys says while it waits for the new ones.
const PRESS: &str = "press the new keys\u{2026}";

/// Cached set of lower-case key names so painting key caps never allocates or scans 256 keys per frame.
static KEY_LABELS: LazyLock<HashSet<String>> = LazyLock::new(|| (0..=255).map(|key| keys::key_label(key).to_lowercase()).collect());

thread_local! {
    /// Cached rasterized hero logo tiles (`(size, accent, tiles)`) so the home/tour glide animates cheaply.
    static HERO_TILES: RefCell<Option<(i32, u32, Vec<Canvas>)>> = const { RefCell::new(None) };
}

/// Paints the window as `view` has it, and notes where what can be clicked is.
pub fn paint(view: &mut View, canvas: &mut Canvas) {
    let (scale, mouse) = (view.scale, view.mouse);
    let font = |bold| Font { family: view.family.clone(), size: (13.0 * scale).round() as f32, bold };
    let (regular, bold) = (font(false), font(true));
    let s = move |v: i32| (v as f64 * scale).round() as i32;
    let rect = move |left: i32, top: i32, right: i32, bottom: i32| Rect::new(s(left), s(top), s(right), s(bottom));
    let over = move |r: &Rect| (r.left..r.right).contains(&mouse.0) && (r.top..r.bottom).contains(&mouse.1);
    let lit = |r: &Rect, idle: u32, hot: u32| OPAQUE | if over(r) { hot } else { idle };
    // Text is measured as it is drawn: the face may not be monospaced.
    let measure = |label: &str| measure(&regular, label);
    let line = s(1).max(1);
    // The page itself, as opposed to what is around it: on its way in while it has just been opened.
    let (dy, level) = (view.shift.round() as i32, (view.fade as u32).min(255));
    let ink = move |color: u32| level << 24 | color;
    let lit_ink = |r: &Rect, idle: u32, hot: u32| ink(if over(r) { hot } else { idle });
    // What only explains is seen through (see `TOLD`).
    let told = move |color: u32| (level * TOLD / 255) << 24 | color;
    let mut hits = Vec::new();
    // What the button under the mouse would do, for the foot of the window.
    let mut pointed: Option<String> = None;

    canvas.rounded(rect(0, 0, WIDTH, HEIGHT), 0, 0, 0, OPAQUE | bg());
    canvas.rounded(Rect::new(s(NAV), 0, s(NAV) + line, s(HEIGHT)), 0, 0, 0, OPAQUE | rule());
    // The frame of the search box, which is always there: as high as the highlight of a row, its text
    // in line with the names under it. (The logo is the window's own, and home's.)
    canvas.rounded(rect(22, SEARCH_TOP + 1, NAV - 12, SEARCH_TOP + ROW - 1), s(5), line, OPAQUE | rule(), OPAQUE | surface());
    // The one accent mark: it travels to the page that is open.
    let marker = view.marker_y.round() as i32;
    canvas.rounded(rect(14, marker + 6, 17, marker + ROW - 6), line, 0, 0, OPAQUE | accent());
    for i in [HOME].into_iter().chain(0..PAGES.len()).chain([ABOUT]) {
        let (y, name) = (nav_y(i), page_name(i));
        let item = rect(0, y, NAV, y + ROW);
        canvas.text(&regular, name, rect(28, y, NAV, y + ROW), if i == view.page || i == HOME && view.page == WELCOME { OPAQUE | text() } else { lit(&item, muted(), text()) }, Align::Left, Fit::Clip);
        hits.push((item, Hit::Nav(i)));
    }
    // What the keyboard does here, above about.
    let legend = legend(view);
    for (i, (key, does)) in legend.iter().enumerate() {
        let y = ABOUT_TOP - 6 - 22 * (legend.len() - i) as i32;
        canvas.text(&regular, key, rect(28, y, 92, y + 22), TOLD << 24 | muted(), Align::Left, Fit::Clip);
        canvas.text(&regular, does, rect(92, y, NAV, y + 22), TOLD << 24 | muted(), Align::Left, Fit::Clip);
    }

    // The highlight is one thing that moves from row to row, not a state of each row.
    if view.highlight_level > 0.0 {
        let (y, height) = (view.highlight_y.round() as i32 + dy, view.highlight_h.round() as i32);
        canvas.rounded(rect(LEFT - 12, y + 1, RIGHT + 12, y + height - 1), s(5), 0, 0, (view.highlight_level as u32 * level / 255) << 24 | hover());
    }
    // A section: its name, and a rule from there to the end of the row.
    let heading = |canvas: &mut Canvas, title: &str, y: i32| {
        canvas.text(&regular, title, rect(LEFT, y, RIGHT, y + ROW), ink(muted()), Align::Left, Fit::Clip);
        let (start, middle) = (s(LEFT + 10) + measure(title), s(y + ROW / 2));
        canvas.rounded(Rect::new(start, middle, s(RIGHT), middle + line), 0, 0, 0, ink(rule()));
    };
    // Keys as caps, as they are on a keyboard, and what the mouse does as it is said: how wide all of
    // it is, and the same drawn from `x` in the row at `y`.
    let is_key = |part: &str| KEY_LABELS.contains(part);
    let width = |part: &str| measure(part) + if is_key(part) { s(16) } else { 0 };
    let (plus, cap_gap) = (measure("+"), s(6));
    let caps_width = |keys: &str| keys.split(" + ").map(|part| width(part) + plus + 2 * cap_gap).sum::<i32>() - plus - 2 * cap_gap;
    let caps = |canvas: &mut Canvas, keys: &str, mut x: i32, y: i32, fill: u32| {
        for (n, part) in keys.split(" + ").enumerate() {
            if n > 0 {
                canvas.text(&regular, "+", Rect::new(x + cap_gap, s(y), x + cap_gap + plus, s(y + ROW)), ink(muted()), Align::Left, Fit::Clip);
                x += plus + 2 * cap_gap;
            }
            let cap = Rect::new(x, s(y + 4), x + width(part), s(y + ROW - 4));
            if is_key(part) {
                canvas.rounded(cap, s(4), line, ink(rule()), fill);
            }
            canvas.text(&regular, part, cap, ink(text()), Align::Center, Fit::Clip);
            x = cap.right;
        }
    };
    let (top, visible) = (view.rows_top() + dy, view.visible());
    let (bottom, scrolled) = (top + if view.page == GRID { FOOT - 6 - TOP } else { ROW * visible as i32 }, view.scroll_y.round() as i32);
    for (index, row) in view.rows.iter().enumerate() {
        let (at, height) = view.place(index);
        let y = top + at - scrolled;
        if y + height <= top || y >= bottom {
            continue;
        }
        if let Field::Heading(title) = row.field {
            // Nearer the rows it names than the ones before it.
            heading(canvas, title, y + if index > 0 { 4 } else { 0 });
            continue;
        }
        // The grid page's displays, grids and picture are drawn as what they are, below.
        if height != ROW {
            continue;
        }
        // While a line is dragged, the chosen cell's size goes along with it, and its number as the order changes.
        let live = match (row.field, view.grab, view.grid, view.selected) {
            (Field::CellShare(part), Some(Grab::Line(..)), Some(grid), Some((column, at))) => {
                let number = view.cells.iter().position(|cell| (cell.column, cell.row) == (column, at)).map_or(0, |order| order + 1);
                let what = row.label.split(" of cell").next().unwrap_or_default();
                Some(Row { label: format!("{what} of cell {number}"), value: Value::Choice(format!("{}%", grid.share(column, (part == 1).then_some(at)))), ..*row })
            }
            _ => None,
        };
        let row = live.as_ref().unwrap_or(row);
        hits.push((rect(LEFT - 12, y.max(top), RIGHT + 12, (y + ROW).min(bottom)), Hit::Row(index)));
        // What depends on the setting above it stands under it, greyed out while it cannot be changed.
        let (left, current) = (LEFT + if row.nested { 18 } else { 0 }, view.cursor == Some(index) && row.enabled);
        let tone = |color: u32| ink(if row.enabled { color } else { dim() });
        let value = rect(LEFT + 200, y, VALUE_END, y + ROW);
        // The label gets what its value leaves.
        let label_end = match &row.value {
            Value::None | Value::Toggle(_) => VALUE_END - 40,
            Value::Choice(shown) | Value::Button(shown) => VALUE_END - 40 - (measure(shown) as f64 / scale) as i32,
            Value::Link(_) => left + (measure(&row.label) as f64 / scale) as i32 + 4,
            Value::Color(_) => VALUE_END - 100,
            Value::Keys { text: shown, .. } => {
                let wide = if view.capturing == Some(row.field) { measure(PRESS) } else { caps_width(shown) };
                (VALUE_END - 102 - (wide as f64 / scale) as i32).min(LEFT + 300)
            }
            Value::Rule { .. } => RULE_ON - 12,
            Value::Typed => BOX_LEFT - 16,
        };
        // The row under the cursor stands out a little more: white on dark, black on light.
        let strong = if theme::ink::light(bg()) { 0 } else { 0xFFFFFF };
        // A rule that is off reads as off at a glance.
        let off = matches!(row.value, Value::Rule { on: false, .. });
        canvas.text(&regular, &row.label, rect(left, y, label_end, y + ROW), tone(if current { strong } else if off { muted() } else { text() }), Align::Left, Fit::End);
        match &row.value {
            Value::None => {}
            // Off is something to read, as much as on: dim is for what cannot be used.
            Value::Toggle(on) => canvas.text(&regular, if *on { "on" } else { "off" }, value, tone(if *on { accent() } else { muted() }), Align::Right, Fit::Clip),
            Value::Choice(shown) => {
                canvas.text(&regular, shown, value, tone(text()), Align::Right, Fit::Clip);
                if current {
                    // Arrows only where they can be used: around the value of the row under the cursor.
                    let start = value.right - measure(shown);
                    let (back, on) = (Rect { left: start - s(22), right: start - s(2), ..value }, Rect { left: value.right + s(2), right: value.right + s(22), ..value });
                    canvas.text(&regular, "\u{2039}", back, lit_ink(&back, muted(), accent()), Align::Center, Fit::Clip);
                    canvas.text(&regular, "\u{203A}", on, lit_ink(&on, muted(), accent()), Align::Center, Fit::Clip);
                    hits.extend([(back, Hit::Back(index)), (on, Hit::On(index))]);
                }
            }
            Value::Button(label) => {
                let width = (measure(label) as f64 / scale) as i32 + 26;
                let chip = rect(VALUE_END - width, y + 4, VALUE_END, y + ROW - 4);
                canvas.rounded(chip, s(5), line, ink(if row.armed { accent() } else { rule() }), ink(if current { bg() } else { surface() }));
                canvas.text(&regular, label, chip, if row.armed { ink(accent()) } else { tone(text()) }, Align::Center, Fit::Clip);
            }
            Value::Link(shown) => canvas.text(&regular, shown, Rect { left: s(label_end + 16), ..value }, tone(if current { text() } else { muted() }), Align::Right, Fit::Middle),
            Value::Color(color) => {
                canvas.rounded(rect(VALUE_END - 80, y + 8, VALUE_END - 68, y + 20), s(3), line, ink(rule()), tone(*color));
                canvas.text(&regular, &format!("#{color:06x}"), value, tone(text()), Align::Right, Fit::Clip);
            }
            Value::Keys { text: shown, direct } => {
                let (keys, tag, clear) = (rect(label_end + 12, y, VALUE_END - 90, y + ROW), rect(VALUE_END - 78, y, VALUE_END - 22, y + ROW), rect(VALUE_END - 16, y, VALUE_END + 6, y + ROW));
                // Only a keybinding can be direct: the activation hotkey is what the others do without.
                let binding = matches!(row.field, Field::Binding(_));
                if view.capturing == Some(row.field) {
                    canvas.text(&regular, PRESS, keys, ink(accent()), Align::Right, Fit::Clip);
                } else if shown.is_empty() {
                    canvas.text(&regular, "none", keys, ink(muted()), Align::Right, Fit::Clip);
                } else {
                    caps(canvas, shown, keys.right - caps_width(shown), y, ink(if current { bg() } else { surface() }));
                }
                if binding && (*direct || current) {
                    canvas.text(&regular, "direct", tag, if *direct { ink(accent()) } else { lit_ink(&tag, muted(), text()) }, Align::Center, Fit::Clip);
                }
                if current {
                    canvas.text(&regular, "\u{00D7}", clear, lit_ink(&clear, muted(), text()), Align::Center, Fit::Clip);
                    hits.push((clear, Hit::Clear(index)));
                    hits.extend(binding.then_some((tag, Hit::Direct(index))));
                }
            }
            Value::Rule { on, does } => {
                // On or off, and what it does: the arrows change that, and the row under the cursor can be
                // moved up or down the list, or removed.
                let switch = rect(RULE_ON, y, RULE_ON + 40, y + ROW);
                canvas.text(&regular, if *on { "on" } else { "off" }, switch, if *on { lit_ink(&switch, accent(), text()) } else { lit_ink(&switch, muted(), text()) }, Align::Left, Fit::Clip);
                hits.push((switch, Hit::Direct(index)));
                let value = rect(RULE_ON + 50, y, VALUE_END - 86, y + ROW);
                canvas.text(&regular, does, value, ink(if *on { text() } else { muted() }), Align::Right, Fit::Clip);
                if current {
                    let start = value.right - measure(does);
                    let (back, on) = (Rect { left: start - s(22), right: start - s(2), ..value }, Rect { left: value.right + s(2), right: value.right + s(22), ..value });
                    let (up, down, clear) = (rect(VALUE_END - 60, y, VALUE_END - 40, y + ROW), rect(VALUE_END - 38, y, VALUE_END - 18, y + ROW), rect(VALUE_END - 16, y, VALUE_END + 6, y + ROW));
                    for (r, glyph, hit) in [(back, "\u{2039}", Hit::Back(index)), (on, "\u{203A}", Hit::On(index)), (up, "\u{2191}", Hit::Order(index, false)), (down, "\u{2193}", Hit::Order(index, true)), (clear, "\u{00D7}", Hit::Clear(index))] {
                        canvas.text(&regular, glyph, r, lit_ink(&r, muted(), if r == back || r == on { accent() } else { text() }), Align::Center, Fit::Clip);
                        hits.push((r, hit));
                    }
                }
            }
            // The frame of the text box that goes over it.
            Value::Typed => canvas.rounded(rect(BOX_LEFT - 8, y + 2, BOX_RIGHT + 8, y + ROW - 2), s(5), line, ink(rule()), ink(surface())),
        }
    }
    if let Some((track_top, track_h, thumb_top, thumb_h)) = view.scrollbar_metrics() {
        let track_hit = Rect::new(s(RIGHT + 14), track_top, s(RIGHT + 26), track_top + track_h);
        let thumb_hit = Rect::new(s(RIGHT + 14), thumb_top, s(RIGHT + 26), thumb_top + thumb_h);
        let dragging = matches!(view.grab, Some(Grab::Scroll(_)));
        let hot = dragging || over(&thumb_hit);
        let thumb_draw = Rect::new(s(RIGHT + if hot { 17 } else { 18 }), thumb_top, s(RIGHT + if hot { 22 } else { 21 }), thumb_top + thumb_h);
        canvas.rounded(thumb_draw, s(2).max(line), 0, 0, ink(if dragging { accent() } else if hot { muted() } else { dim() }));
        hits.push((track_hit, Hit::ScrollTrack));
        hits.push((thumb_hit, Hit::ScrollThumb));
    }

    // Rows on their way into view or out of it are cut off where the list ends: what is above and
    // below the list is painted after them.
    for (from, to) in [(0, s(top)), (s(bottom), s(HEIGHT))] {
        canvas.rounded(Rect::new(s(NAV) + line, from, s(WIDTH), to), 0, 0, 0, OPAQUE | bg());
    }

    // The frames around the edit controls.
    let frame = |canvas: &mut Canvas, r: Rect| canvas.rounded(r, s(6), line, ink(rule()), ink(surface()));
    // Home, and the tour where it starts: the logo, the name and what tiler does.
    if view.page == HOME || view.page == WELCOME && view.step == 0 {
        // The logo, large, its tiles gliding into place as the page opens, as windows do when they are tiled.
        let (size, apart, color) = (s(HERO), view.apart / 100.0, accent());
        HERO_TILES.with_borrow_mut(|cached| {
            if !matches!(cached, Some((s, c, _)) if *s == size && *c == color) {
                *cached = Some((size, color, logo_tiles(size, color)));
            }
            if let Some((_, _, tiles)) = cached.as_ref() {
                for (tile, (x, y)) in tiles.iter().zip(SCATTER) {
                    let at = |from: i32, by: f64| from + (by * apart * size as f64).round() as i32;
                    canvas.image(tile.pixmap(), at(s(LEFT), x), at(s(TOP + 8 + dy), y), size, level);
                }
            }
        });
        // Beside it, the name and what tiler does.
        let (beside, name) = (LEFT + HERO + 24, Font { size: (40.0 * scale).round() as f32, ..bold.clone() });
        canvas.text(&name, "tiler", rect(beside, TOP + 4 + dy, RIGHT, TOP + 56 + dy), ink(text()), Align::Left, Fit::Clip);
        canvas.text(&regular, SENTENCE, rect(beside, TOP + 58 + dy, RIGHT, TOP + 100 + dy), told(muted()), Align::Left, Fit::Wrap);
    }
    match view.page {
        HOME => {
            // How a command is given and what dragging does, as the start-up pop-up says it: keys as caps,
            // what is done with the mouse as it is said, and what each does in a column after the widest
            // (on two lines where one is not enough).
            let mut y = TOP + 128;
            heading(canvas, "first steps", y + dy);
            let widest = view.first_steps.iter().map(|(keys, _)| caps_width(keys)).max().unwrap_or(0);
            let says = (s(LEFT) + widest + s(24)).max(s(LEFT + 140));
            for (keys, does) in &view.first_steps {
                y += ROW;
                caps(canvas, keys, s(LEFT), y + dy, ink(surface()));
                if measure(does) <= s(RIGHT) - says {
                    canvas.text(&regular, does, Rect::new(says, s(y + dy), s(RIGHT), s(y + ROW + dy)), told(muted()), Align::Left, Fit::Clip);
                } else {
                    canvas.text(&regular, does, Rect::new(says, s(y + 5 + dy), s(RIGHT), s(y + ROW + WRAPPED + dy)), told(muted()), Align::Left, Fit::Wrap);
                    y += WRAPPED;
                }
            }
            // Who made it, and which version this is: a click goes to about, which says more.
            let width = (measure(CREDIT) as f64 / scale) as i32;
            let credit = rect(LEFT - 6, FOOT - 6 - ROW + dy, LEFT + width + 6, FOOT - 6 + dy);
            canvas.text(&regular, CREDIT, rect(LEFT, FOOT - 6 - ROW + dy, LEFT + width + 2, FOOT - 6 + dy), lit_ink(&credit, muted(), text()), Align::Left, Fit::Clip);
            canvas.text(&regular, env!("CARGO_PKG_VERSION"), rect(LEFT + width + 16, FOOT - 6 - ROW + dy, RIGHT, FOOT - 6 + dy), ink(dim()), Align::Left, Fit::Clip);
            hits.push((credit, Hit::Nav(ABOUT)));
            if over(&credit) {
                pointed = Some(CREDIT_HELP.into());
            }
        }
        LAYOUTS_PAGE | THEME | ABOUT if view.editing => {
            // The editor: the buttons that end it, what is being edited, the box, and where the text is kept.
            // The license on the about page is only to be read.
            let mut right = RIGHT + 12;
            let buttons: &[(usize, &str)] = if view.page == ABOUT { &[(0, "back")] } else { &[(2, "apply"), (1, "discard"), (0, "back")] };
            for &(which, label) in buttons {
                let width = (measure(label) as f64 / scale) as i32 + 26;
                let chip = rect(right - width, TOP + 3 + dy, right, TOP + ROW - 3 + dy);
                canvas.rounded(chip, s(5), line, ink(rule()), ink(if over(&chip) { hover() } else { surface() }));
                canvas.text(&regular, label, chip, ink(if which == 2 { accent() } else { text() }), Align::Center, Fit::Clip);
                hits.push((chip, Hit::Edit(which)));
                right -= width + 8;
            }
            canvas.text(&bold, &view.editor_title, rect(LEFT, TOP + dy, right, TOP + ROW + dy), ink(text()), Align::Left, Fit::End);
            frame(canvas, rect(LEFT - 12, EDITOR_TOP + dy, RIGHT + 12, EDITOR_BOTTOM + dy));
            let path = rect(LEFT - 12, EDITOR_BOTTOM + 2 + dy, RIGHT + 12, EDITOR_BOTTOM + ROW - 2 + dy);
            canvas.text(&regular, &view.editor_path, Rect { left: s(LEFT), right: s(RIGHT), ..path }, lit_ink(&path, muted(), text()), Align::Left, Fit::Middle);
            hits.extend((!view.editor_path.is_empty()).then_some((path, Hit::File)));
        }
        GRID => {
            let inset = |r: Rect, by: i32| Rect::new(r.left + by, r.top + by, r.right - by, r.bottom - by);
            // Where each part of the page is, and how high (see `View::place`).
            let place = |field: Field| view.rows.iter().position(|row| row.field == field).map(|at| view.place(at)).map(|(y, height)| (view.rows_top() + y + dy, height));
            let (wide, high) = (view.display.0.max(1) as f64, view.display.1.max(1) as f64);
            // The grid of a display that is not tiled is drawn dim, as in the strip; it can be shaped all the same.
            let tiled = view.screens.get(view.screen).is_none_or(|screen| screen.tiled);
            let tone = |color: u32| ink(if tiled { color } else { dim() });
            // What is chosen is tinted with the accent, to be told at a glance.
            let tint = |tiled: bool| (level * 48 / 255) << 24 | if tiled { accent() } else { dim() };
            // A plus, as two bars that are sharp at any scale.
            let plus = |canvas: &mut Canvas, r: Rect, color: u32| {
                let (middle, arm, bar) = (r.center(), r.width().min(r.height()) * 3 / 10, s(2));
                canvas.rounded(Rect::new(middle.x - arm, middle.y - bar / 2, middle.x + arm, middle.y - bar / 2 + bar), 0, 0, 0, color);
                canvas.rounded(Rect::new(middle.x - bar / 2, middle.y - arm, middle.x - bar / 2 + bar, middle.y + arm), 0, 0, 0, color);
            };
            // Where there are more displays than one, they are drawn as they are arranged, each with the
            // lines of its grid and the number the commands know it by: the one chosen is shaped below.
            if let Some((y, height)) = place(Field::Display) {
                let places = arrange(&view.screens.iter().map(|screen| screen.bounds).collect::<Vec<_>>(), rect(LEFT - 12, y + 2, RIGHT + 12, y + height - 6));
                for (i, (screen, place)) in view.screens.iter().zip(places).enumerate() {
                    // A little apart, where two meet.
                    let (r, chosen) = (inset(place, s(2)), i == view.screen);
                    let tone = |color: u32| ink(if screen.tiled { color } else { dim() });
                    let fill = ink(if chosen { surface() } else if over(&r) { hover() } else { bg() });
                    canvas.rounded(r, s(4), if chosen { 2 * line } else { line }, ink(if chosen { accent() } else { rule() }), fill);
                    let size = r.width() as f64 / screen.bounds.width().max(1) as f64;
                    let at = |along: i32, from: i32| ((along - from) as f64 * size).round() as i32;
                    for cell in &screen.cells {
                        let on = Rect::new(r.left + at(cell.left, screen.bounds.left), r.top + at(cell.top, screen.bounds.top), r.left + at(cell.right, screen.bounds.left), r.top + at(cell.bottom, screen.bounds.top));
                        canvas.rounded(inset(on, s(3)), s(2), line, tone(rule()), 0);
                    }
                    // Under its number, what it is, where there is room: its name, or else its size.
                    let size_text = format!("{} \u{00D7} {}", screen.bounds.width(), screen.bounds.height());
                    let said = if !screen.tiled { "not tiled" } else if !screen.label.is_empty() && measure(&screen.label) + s(10) <= r.width() { &screen.label } else { &size_text };
                    let (number, two) = ((i + 1).to_string(), r.height() >= s(50) && measure(said) + s(10) <= r.width());
                    // Each on a patch of the display's own colour, which the lines of its grid do not cross.
                    let middle = (r.top + r.bottom) / 2;
                    let label = |canvas: &mut Canvas, font: &Font, said: &str, top: i32, color: u32| {
                        let (width, center) = (measure(said).min(r.width() - s(6)) + s(8), (r.left + r.right) / 2);
                        let patch = Rect::new(center - width / 2, top, center - width / 2 + width, top + s(18));
                        canvas.rounded(patch, s(3), 0, 0, fill);
                        canvas.text(font, said, patch, color, Align::Center, Fit::Clip);
                    };
                    label(canvas, &bold, &number, if two { middle - s(19) } else { middle - s(9) }, tone(if chosen { accent() } else { text() }));
                    if two {
                        label(canvas, &regular, said, middle + s(1), tone(muted()));
                    }
                    hits.push((r, Hit::Display(i)));
                    // Which one it is, where the strip has no room to say.
                    if over(&r) {
                        let name = if screen.label.is_empty() { String::new() } else { format!(", {}", screen.label) };
                        pointed = Some(format!("Display {}{name}: {}.", i + 1, size_text));
                    }
                }
            }
            // The grids of the list, each as it would split this display up: none first, and last a new
            // one, like the one in use. The one in use is marked, and deleted at its corner; under each are
            // the other displays that use it.
            if let Some((y, _)) = place(Field::Grid) {
                // As many as there are, in one line in the middle, as the displays and the picture are: none
                // always wide enough to say so.
                let (count, gap, none) = (view.gallery.len() + 1, 10.0 * scale, (measure("none") + s(12)) as f64);
                let room = s(RIGHT - LEFT) as f64 - gap * (count - 1) as f64;
                let width = (view.thumb() as f64 * scale * wide / high).min(room / count as f64).min((room - none) / (count - 1) as f64);
                let height = width * high / wide;
                for at in 0..count {
                    let total = width.max(none) + (count - 1) as f64 * (width + gap);
                    let left = s(LEFT) as f64 + (s(RIGHT - LEFT) as f64 - total) / 2.0 + if at == 0 { 0.0 } else { width.max(none) + gap + (at - 1) as f64 * (width + gap) };
                    let right = left + if at == 0 { width.max(none) } else { width };
                    let r = Rect::new(left.round() as i32, s(y + 6), right.round() as i32, s(y + 6) + height.round() as i32);
                    let hot = over(&r) && view.grab.is_none();
                    let Some(thumb) = view.gallery.get(at) else {
                        let new = &view.buttons[Tool::NewGrid as usize];
                        let can = new.why.is_empty();
                        canvas.rounded(r, s(3), line, ink(if hot && can { text() } else { rule() }), ink(if hot && can { hover() } else { bg() }));
                        plus(canvas, r, ink(if !can { dim() } else if hot { text() } else { muted() }));
                        hits.push((r, Hit::Tool(Tool::NewGrid, None)));
                        if hot {
                            pointed = Some(if can { &new.help } else { &new.why }.clone());
                        }
                        continue;
                    };
                    let in_use = at == view.in_use;
                    canvas.rounded(r, s(3), if in_use { 2 * line } else { line }, ink(if in_use { accent() } else if hot { text() } else { rule() }), if in_use { tint(true) } else { ink(if hot { hover() } else { bg() }) });
                    let (size, color) = (height / high, ink(if in_use { accent() } else { muted() }));
                    let px = |along: i32| (along as f64 * size).round() as i32;
                    for cell in &thumb.cells {
                        canvas.rounded(inset(Rect::new(r.left + px(cell.left), r.top + px(cell.top), r.left + px(cell.right), r.top + px(cell.bottom)), 2 * line), s(1), line, color, 0);
                    }
                    if thumb.cells.is_empty() {
                        canvas.text(&regular, "none", r, color, Align::Center, Fit::Clip);
                    }
                    // Under it, the other displays that use it, each by its number on a little display.
                    let widths: Vec<i32> = thumb.others.iter().map(|number| s(10) + measure(&number.to_string())).collect();
                    let mut x = (r.left + r.right - widths.iter().map(|width| width + s(3)).sum::<i32>() + s(3)) / 2;
                    for (number, width) in thumb.others.iter().zip(widths) {
                        let badge = Rect::offset_and_size(x, r.bottom + s(4), width, s(17));
                        canvas.rounded(badge, s(2), line, ink(rule()), 0);
                        canvas.text(&regular, &number.to_string(), badge, ink(muted()), Align::Center, Fit::Clip);
                        x += width + s(3);
                    }
                    hits.push((r, Hit::Grid(at)));
                    if hot {
                        pointed = Some(thumb.help.clone());
                    }
                    if in_use && at > 0 {
                        let badge = Rect::offset_and_size(r.right - s(8), r.top - s(6), s(14), s(14));
                        let hot = over(&badge);
                        canvas.rounded(badge, badge.width() / 2, line, ink(if hot { accent() } else { rule() }), ink(if hot { hover() } else { surface() }));
                        canvas.text(&regular, "\u{00D7}", badge, ink(if hot { text() } else { muted() }), Align::Center, Fit::Clip);
                        hits.push((badge, Hit::Tool(Tool::DeleteGrid, None)));
                        if hot {
                            pointed = Some(view.buttons[Tool::DeleteGrid as usize].help.clone());
                        }
                    }
                }
            }
            // The chosen display, as large as there is room for (as wide as the rows' highlight), and the
            // cells it is split up into: each with its number, the order windows fill them in, and its size
            // where there is room. A cell is clicked to be chosen and carried onto another to trade places;
            // the lines between are dragged.
            if let Some((y, height)) = place(Field::Cell) {
                let room = s(height - CAPTION - 8);
                let size = (s(RIGHT - LEFT + 24) as f64 / wide).min(room as f64 / high);
                let (width, tall) = ((wide * size) as i32, (high * size) as i32);
                let (left, top) = (s(LEFT - 12) + (s(RIGHT - LEFT + 24) - width) / 2, s(y + 4) + (room - tall) / 2);
                let picture = Rect::offset_and_size(left, top, width, tall);
                let at = |along: i32| (along as f64 * size) as i32;
                let on = |r: &Rect| Rect::new(left + at(r.left), top + at(r.top), left + at(r.right), top + at(r.bottom));
                canvas.rounded(picture, s(6), line, tone(rule()), ink(surface()));
                let carried = match view.grab {
                    Some(Grab::Cell(column, row, from, true)) => Some((column, row, from)),
                    _ => None,
                };
                let under = |cells: &[Cell]| cells.iter().find(|cell| over(&on(&cell.rect))).map(|cell| (cell.column, cell.row));
                // A cell carried over another shows the grid as it will be when it is let go, and where it lands.
                let landing = carried.and_then(|(column, row, _)| under(&view.cells).filter(|&onto| onto != (column, row)).map(|onto| (onto, if onto.0 == column { onto } else { (onto.0, row) })));
                let (grid, cells) = match (view.grid, landing, carried) {
                    (Some(mut grid), Some((onto, _)), Some((column, row, _))) => {
                        grid.trade((column, row), onto);
                        (Some(grid), grid.preview(Rect::new(0, 0, view.display.0.max(1), view.display.1.max(1))))
                    }
                    (grid, ..) => (grid, view.cells.clone()),
                };
                let chosen = landing.map_or(view.selected, |(_, lands)| Some(lands));
                // The cell the mouse is over, or else the chosen one, offers what can be done to it; while nothing is held.
                let hovered = under(&view.cells).filter(|_| view.grab.is_none());
                let offers = hovered.or(view.selected).filter(|_| view.grab.is_none() && view.grid.is_some());
                // While a line is dragged, the cells on either side of it say their sizes louder.
                let beside = |column: usize, row: usize| match view.grab {
                    Some(Grab::Line(at, None)) => column == at || column == at + 1,
                    Some(Grab::Line(at, Some(across))) => column == at && (row == across || row == across + 1),
                    _ => false,
                };
                for (order, cell) in cells.iter().enumerate() {
                    let (here, tile) = ((cell.column, cell.row), inset(on(&cell.rect), s(3)));
                    let moving = landing.is_none() && carried.is_some_and(|(column, row, _)| (column, row) == here);
                    let (is_chosen, lit) = (chosen == Some(here), hovered == Some(here));
                    let fill = if lit { ink(hover()) } else if is_chosen { tint(tiled) } else { ink(bg()) };
                    canvas.rounded(tile, s(4), if is_chosen { 2 * line } else { line }, tone(if is_chosen { accent() } else { rule() }), fill);
                    // Its number, and under it its size as it is seen, where there is room between its controls.
                    let free = match controls(tile, s(CONTROL)) {
                        shown if offers == Some(here) && !shown.is_empty() => Rect::new(shown[0].0.right + s(3), shown[2].0.bottom, shown[1].0.left - s(3), shown[3].0.top),
                        _ => inset(tile, s(3)),
                    };
                    let shares = grid.map_or((0, 0), |grid| (grid.share(cell.column, None), grid.share(cell.column, Some(cell.row))));
                    let (across, down) = if view.sideways { shares } else { (shares.1, shares.0) };
                    // (Closer together where it is narrow, or on two lines.)
                    let ways = [vec![format!("{across}% \u{00D7} {down}%")], vec![format!("{across}%\u{00D7}{down}%")], vec![format!("{across}% \u{00D7}"), format!("{down}%")]];
                    let said = ways.into_iter().find(|lines| lines.iter().all(|line| measure(line) <= free.width()) && free.height() >= s(19) * (lines.len() as i32 + 1)).unwrap_or_default();
                    let (number, top) = ((order + 1).to_string(), (free.top + free.bottom - s(19) * (said.len() as i32 + 1)) / 2);
                    let color = tone(if moving { dim() } else if is_chosen { accent() } else { text() });
                    canvas.text(&bold, &number, Rect { top, bottom: top + s(19), ..free }, color, Align::Center, Fit::Clip);
                    for (at, line) in said.iter().enumerate() {
                        let top = top + s(19) * (at as i32 + 1);
                        canvas.text(&regular, line, Rect { top, bottom: top + s(19), ..free }, tone(if beside(cell.column, cell.row) { text() } else { muted() }), Align::Center, Fit::Clip);
                    }
                }
                for cell in &view.cells {
                    let r = on(&cell.rect);
                    if hovered == Some((cell.column, cell.row)) && pointed.is_none() {
                        pointed = Some("Click to select, drag onto another cell to swap, or right-click for more.".into());
                    }
                    hits.push((r, Hit::Cell(cell.column, cell.row)));
                }
                // The lines between the columns and between the rows of a column, above the cells they run between.
                let cell = |column: usize, row: usize| view.cells.iter().find(|cell| (cell.column, cell.row) == (column, row)).map(|cell| on(&cell.rect));
                let grip = s(4);
                let columns = view.grid.map_or(Vec::new(), |grid| grid.columns().iter().map(|column| column.rows().len()).collect());
                for (column, &rows) in columns.iter().enumerate() {
                    let mut lines: Vec<(Rect, Option<usize>)> = Vec::new();
                    if let Some(r) = cell(column, 0).filter(|_| column + 1 < columns.len()) {
                        lines.push((if view.sideways { Rect::new(r.right - grip, picture.top, r.right + grip, picture.bottom) } else { Rect::new(picture.left, r.bottom - grip, picture.right, r.bottom + grip) }, None));
                    }
                    for row in 0..rows.saturating_sub(1) {
                        if let Some(r) = cell(column, row) {
                            lines.push((if view.sideways { Rect { top: r.bottom - grip, bottom: r.bottom + grip, ..r } } else { Rect { left: r.right - grip, right: r.right + grip, ..r } }, Some(row)));
                        }
                    }
                    for (r, row) in lines {
                        // Shown where the mouse can take it, and while it has.
                        if view.grab == Some(Grab::Line(column, row)) || view.grab.is_none() && over(&r) {
                            let along_x = row.is_none() == view.sideways;
                            canvas.rounded(if along_x { Rect { left: r.left + grip - line, right: r.left + grip + line, ..r } } else { Rect { top: r.top + grip - line, bottom: r.top + grip + line, ..r } }, line, 0, 0, ink(accent()));
                            pointed = Some("Drag to resize. Snaps to halves, thirds, and quarters.".into());
                        }
                        hits.push((r, Hit::Line(column, row)));
                    }
                }
                // The number of a cell that is carried goes with the mouse; the grid shows where it lands.
                if let Some((column, row, _)) = carried {
                    if let Some(number) = view.cells.iter().position(|cell| (cell.column, cell.row) == (column, row)) {
                        let chip = Rect::offset_and_size(mouse.0 + s(10), mouse.1 + s(10), measure(&(number + 1).to_string()) + s(16), s(22));
                        canvas.rounded(chip, s(4), 2 * line, ink(accent()), ink(surface()));
                        canvas.text(&bold, &(number + 1).to_string(), chip, ink(accent()), Align::Center, Fit::Clip);
                    }
                }
                // What can be done to a cell is on its edges: a cell added on that side, and the cell deleted.
                if let (Some(here), Some(grid)) = (offers, view.grid) {
                    let tile = view.cells.iter().find(|cell| (cell.column, cell.row) == here).map(|cell| inset(on(&cell.rect), s(3)));
                    for (r, tool) in tile.map_or(Vec::new(), |tile| controls(tile, s(CONTROL))) {
                        let mut tried = grid;
                        let can = if tool == Tool::DeleteCell { tried.remove(here.0, here.1) } else { add_beside(&mut tried, here, tool, view.sideways).is_some() };
                        if !can {
                            continue;
                        }
                        let hot = over(&r);
                        canvas.rounded(r, r.width() / 2, line, ink(if hot { accent() } else { rule() }), ink(if hot { hover() } else { surface() }));
                        if tool == Tool::DeleteCell {
                            canvas.text(&regular, "\u{00D7}", r, ink(if hot { text() } else { muted() }), Align::Center, Fit::Clip);
                        } else {
                            plus(canvas, r, ink(if hot { text() } else { muted() }));
                        }
                        hits.push((r, Hit::Tool(tool, Some(here))));
                        if hot {
                            pointed = view.buttons.get(tool as usize).map(|button| button.help.clone());
                        }
                    }
                }
                if view.grid.is_none() {
                    // A display with no grid, and the one way to give it one.
                    let (middle, new) = (picture.center(), &view.buttons[Tool::NewGrid as usize]);
                    canvas.text(&regular, NO_GRID_HERE, Rect::new(picture.left + s(8), middle.y - s(30), picture.right - s(8), middle.y - s(6)), told(muted()), Align::Center, Fit::End);
                    let width = measure(&new.label) + s(26);
                    let chip = Rect::new(middle.x - width / 2, middle.y + s(2), middle.x - width / 2 + width, middle.y + s(26));
                    canvas.rounded(chip, s(5), line, ink(rule()), ink(if over(&chip) { hover() } else { bg() }));
                    canvas.text(&regular, &new.label, chip, ink(text()), Align::Center, Fit::Clip);
                    hits.push((chip, Hit::Tool(Tool::NewGrid, None)));
                    if over(&chip) {
                        pointed = Some(new.help.clone());
                    }
                } else {
                    // Under it, what its numbers mean, and the one place on the page that evens the cells out.
                    let (y, even) = (picture.bottom + s(4), &view.buttons[Tool::EvenOut as usize]);
                    let button = Rect::new(s(RIGHT + 12) - measure(&even.label) - s(26), y, s(RIGHT + 12), y + s(20));
                    canvas.text(&regular, if tiled { NUMBERS } else { NOT_TILED_HERE }, Rect::new(s(LEFT), y, button.left - s(8), button.bottom), if tiled { told(muted()) } else { ink(text()) }, Align::Left, Fit::End);
                    canvas.rounded(button, s(5), line, ink(rule()), ink(if over(&button) { hover() } else { surface() }));
                    canvas.text(&regular, &even.label, button, lit_ink(&button, muted(), text()), Align::Center, Fit::Clip);
                    hits.push((button, Hit::Tool(Tool::EvenOut, None)));
                    if over(&button) {
                        pointed = Some(even.help.clone());
                    }
                }
                view.picture = picture;
            }
        }
        WELCOME => {
            // What the step is called (the first under the logo, as a section of home is), how far along
            // the tour is, and what the step says: what it offers are the rows below.
            let [title, progress, said] = &view.tour;
            if view.step == 0 {
                heading(canvas, title, TOP + 128 + dy);
            } else {
                canvas.text(&bold, title, rect(LEFT, TOP + dy, RIGHT - 110, TOP + ROW + dy), ink(text()), Align::Left, Fit::End);
                canvas.text(&regular, progress, rect(RIGHT - 110, TOP + dy, RIGHT, TOP + ROW + dy), told(muted()), Align::Right, Fit::Clip);
            }
            let (top, bottom) = view.tour_text();
            canvas.text(&regular, said, rect(LEFT, top + dy, RIGHT, bottom + dy), told(muted()), Align::Left, Fit::Wrap);
        }
        SEARCH if view.rows.is_empty() => canvas.text(&regular, NOTHING_FOUND, rect(LEFT, TOP + 5 + dy, RIGHT, TOP + 3 * ROW + dy), told(muted()), Align::Left, Fit::Wrap),
        RULES => {
            // Under the rows: what the rule that is open matches now, or what rules are for while there are none.
            let below = view.rows_top() + ROW * view.rows.len() as i32 + 8 + dy;
            if view.rule.is_some() {
                // Which rule it is, and the way back to the list.
                let width = (measure("back") as f64 / scale) as i32 + 26;
                let chip = rect(RIGHT + 12 - width, TOP + 3 + dy, RIGHT + 12, TOP + ROW - 3 + dy);
                canvas.rounded(chip, s(5), line, ink(rule()), ink(if over(&chip) { hover() } else { surface() }));
                canvas.text(&regular, "back", chip, ink(text()), Align::Center, Fit::Clip);
                hits.push((chip, Hit::Edit(0)));
                canvas.text(&bold, &view.editor_title, rect(LEFT, TOP + dy, RIGHT - width, TOP + ROW + dy), ink(text()), Align::Left, Fit::End);
                canvas.text(&regular, &view.rule_note, rect(LEFT, below, RIGHT, FOOT - 6 + dy), told(muted()), Align::Left, Fit::Wrap);
            } else if !view.rows.iter().any(|row| matches!(row.field, Field::Rule(_))) {
                canvas.text(&regular, NO_RULES, rect(LEFT, below, RIGHT, FOOT - 6 + dy), told(muted()), Align::Left, Fit::Wrap);
            }
        }
        _ => {}
    }

    canvas.rounded(Rect::new(s(LEFT - 12), s(FOOT), s(RIGHT + 12), s(FOOT) + line), 0, 0, 0, OPAQUE | rule());
    let help = view.cursor.and_then(|c| view.rows.get(c)).map(|row| row.help).filter(|help| !help.is_empty() && !view.notice && !view.editor());
    let help = pointed.as_deref().filter(|_| !view.notice).or(help);
    canvas.text(&regular, help.unwrap_or(&view.status), rect(LEFT, FOOT + 10, HELP_END, HEIGHT - 6), TOLD << 24 | muted(), Align::Left, Fit::Wrap);
    let label = RESET_LABELS[view.reset_armed as usize];
    let reset = Rect { left: s(RIGHT + 12) - measure(label) - s(26), ..rect(0, FOOT + 8, RIGHT + 12, FOOT + 28) };
    canvas.rounded(reset, s(5), line, OPAQUE | if view.reset_armed { accent() } else { rule() }, OPAQUE | if over(&reset) { hover() } else { surface() });
    canvas.text(&regular, label, reset, if view.reset_armed { OPAQUE | accent() } else { lit(&reset, muted(), text()) }, Align::Center, Fit::Clip);
    hits.push((reset, Hit::Reset));
    view.hits = hits;
}

/// Where each display goes in `area`: as they are arranged, as large as they all fit, in the middle.
pub fn arrange(bounds: &[Rect], area: Rect) -> Vec<Rect> {
    let (left, top) = (bounds.iter().map(|b| b.left).min().unwrap_or(0), bounds.iter().map(|b| b.top).min().unwrap_or(0));
    let (right, bottom) = (bounds.iter().map(|b| b.right).max().unwrap_or(1), bounds.iter().map(|b| b.bottom).max().unwrap_or(1));
    let size = (area.width() as f64 / (right - left).max(1) as f64).min(area.height() as f64 / (bottom - top).max(1) as f64);
    let at = |along: i32, from: i32| ((along - from) as f64 * size).round() as i32;
    let (x, y) = (area.left + (area.width() - at(right, left)) / 2, area.top + (area.height() - at(bottom, top)) / 2);
    bounds.iter().map(|b| Rect::new(x + at(b.left, left), y + at(b.top, top), x + at(b.right, left), y + at(b.bottom, top))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rows glide to where they are scrolled to, and are there when the animation is over.
    #[test]
    fn scrolling_glides() {
        let mut view = View { scroll: 5, fade: 255.0, ..View::default() };
        assert!(!view.step(0.016) && view.scroll_y > 0.0 && view.scroll_y < (5 * ROW) as f64, "{}", view.scroll_y);
        assert!(view.step(f64::INFINITY) && view.scroll_y == (5 * ROW) as f64);
    }

    /// The reset at the foot of the window says what it does in full, waiting for its second click too,
    /// in the system's text and monospaced fonts, at the scales a display is likely to have.
    #[test]
    fn the_reset_fits_its_place() {
        for (mono, scale) in [false, true].into_iter().flat_map(|mono| [1.0, 1.25, 1.5].map(|scale| (mono, scale))) {
            let font = Font { family: crate::platform::window::font_family(mono).into(), size: (13.0f64 * scale).round() as f32, bold: false };
            // (On a button, a little after what the foot says.)
            let room = (((RIGHT + 12 - 26) as f64 * scale).round() - ((HELP_END + 8) as f64 * scale).round()) as i32;
            assert!(RESET_LABELS.iter().all(|label| measure(&font, label) <= room), "{} x{scale}", font.family);
        }
    }

    /// The displays are drawn as they are arranged, those left of and above the main one too, in their
    /// proportions and within the strip.
    #[test]
    fn displays_keep_their_places() {
        let (main, left, above) = (Rect::new(0, 0, 1920, 1080), Rect::new(-1080, -600, 0, 1320), Rect::new(0, -1440, 2560, 0));
        let area = Rect::new(100, 10, 700, 90);
        let [main, left, above] = arrange(&[main, left, above], area)[..] else { panic!() };
        assert!(left.right <= main.left && above.bottom <= main.top && left.top < main.top && left.bottom > main.bottom, "{main:?} {left:?} {above:?}");
        assert!([main, left, above].iter().all(|r| r.left >= area.left && r.right <= area.right && r.top >= area.top && r.bottom <= area.bottom));
        assert!((main.width() * 1080 - main.height() * 1920).abs() < 1920 * 2 && left.height() > left.width(), "{main:?} {left:?}");
    }

    /// A click on a display of the strip is a click on that display; with one display there is no strip.
    #[test]
    fn a_display_is_clicked_where_it_is_drawn() {
        let screen = |bounds| Screen { bounds, cells: vec![bounds], label: String::new(), tiled: true };
        let row = |field| Row { field, label: String::new(), value: Value::None, help: "", nested: false, enabled: true, armed: false };
        let family = crate::platform::window::font_family(true).to_string();
        let rows = vec![row(Field::Display)];
        let mut view = View { scale: 1.0, page: GRID, family, fade: 255.0, display: (1920, 1080), rows, screens: vec![screen(Rect::new(0, 0, 1920, 1080)), screen(Rect::new(1920, 0, 3000, 1920))], ..View::default() };
        let mut canvas = Canvas::new(WIDTH, HEIGHT).unwrap();
        paint(&mut view, &mut canvas);
        let drawn: Vec<Rect> = view.hits.iter().filter(|hit| matches!(hit.1, Hit::Display(_))).map(|hit| hit.0).collect();
        assert_eq!(2, drawn.len());
        assert!(drawn[0].right <= drawn[1].left && drawn[1].height() > drawn[1].width(), "{drawn:?}");
        let center = drawn[1].center();
        assert!(view.hit(center.x, center.y) == Some(Hit::Display(1)));
        view.screens.truncate(1);
        view.rows.remove(0);
        paint(&mut view, &mut canvas);
        assert!(!view.hits.iter().any(|hit| matches!(hit.1, Hit::Display(_))));
    }

    /// The controls on a cell's edges are apart, inside it and off its edges, where the lines between
    /// cells are taken hold of; a cell too small for them has none, and the menu and keys do it instead.
    #[test]
    fn the_controls_of_a_cell_fit_it() {
        let size = 18;
        for tile in [Rect::new(0, 0, 300, 200), Rect::new(10, 20, 88, 98), Rect::new(0, 0, 78, 400)] {
            let shown = controls(tile, size);
            assert_eq!(TOOLS[..5], shown.iter().map(|control| control.1).collect::<Vec<_>>()[..], "{tile:?}");
            for (at, (r, _)) in shown.iter().enumerate() {
                assert!(r.left >= tile.left + 4 && r.right <= tile.right - 4 && r.top >= tile.top + 4 && r.bottom <= tile.bottom - 4, "{tile:?} {r:?}");
                assert!(shown[at + 1..].iter().all(|(other, _)| other.right <= r.left || r.right <= other.left || other.bottom <= r.top || r.bottom <= other.top), "{tile:?}");
            }
        }
        // The smallest cell there is, in the widest picture, and one a pixel short of room.
        let cells = Grid::of(&[(1, vec![1, 1000]), (1000, vec![1])]).preview(Rect::new(0, 0, RIGHT - LEFT, (RIGHT - LEFT) * 9 / 16));
        let least = cells.iter().find(|cell| (cell.column, cell.row) == (0, 0)).unwrap().rect;
        assert!(least.width() < 40 && controls(least, size).is_empty(), "{least:?}");
        assert!(controls(Rect::new(0, 0, 77, 300), size).is_empty() && controls(Rect::new(0, 0, 300, 77), size).is_empty());
    }

    /// A line that is dragged keeps to whole hundredths of the display, and takes its halves, thirds and
    /// quarters where the mouse is within a few pixels of them.
    #[test]
    fn a_dragged_line_snaps() {
        let grid = Grid::regular(3, 1, crate::grid::Wide::None, 50);
        let picture = Rect::new(100, 50, 100 + 960, 50 + 540);
        let cells = grid.preview(Rect::new(0, 0, 1920, 1080));
        let mut view = View { scale: 1.0, page: GRID, display: (1920, 1080), sideways: true, grid: Some(grid), cells, picture, grab: Some(Grab::Line(0, None)), ..View::default() };
        let mut share = |at: f64| {
            view.carry(picture.left + (at * 960.0) as i32, 200);
            view.grid.unwrap().share(0, None)
        };
        assert_eq!([41, 50, 25, 33], [share(0.413), share(0.502), share(0.252), share(0.335)]);
    }

    /// A cell is added on the side it is asked for, as the display is seen: across the columns (one above
    /// the other on an upright display) a column beside the cell's own, along them a cell beside it.
    #[test]
    fn a_cell_is_added_on_the_side_asked_for() {
        let start = Grid::of(&[(500, vec![1, 1]), (500, vec![1])]);
        let added = |side, sideways| {
            let mut grid = start;
            let new = add_beside(&mut grid, (0, 1), side, sideways);
            (new, grid.columns().iter().map(|column| column.rows().len()).collect::<Vec<_>>())
        };
        assert_eq!((Some((0, 0)), vec![1, 2, 1]), added(Tool::AddLeft, true));
        assert_eq!((Some((1, 0)), vec![2, 1, 1]), added(Tool::AddRight, true));
        assert_eq!((Some((0, 1)), vec![3, 1]), added(Tool::AddAbove, true));
        assert_eq!((Some((0, 2)), vec![3, 1]), added(Tool::AddBelow, true));
        // Upright: the columns are rows, and left and right are along them.
        assert_eq!((Some((0, 1)), vec![3, 1]), added(Tool::AddLeft, false));
        assert_eq!((Some((1, 0)), vec![2, 1, 1]), added(Tool::AddBelow, false));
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
