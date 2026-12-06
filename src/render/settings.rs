//! The settings window as it is painted: compact and drawn in the palette and font of the theme, in
//! the manner of a terminal UI. Its pages, their rows and where on them the mouse is; what the rows
//! do is the settings window's own (see `platform::ConfigWindow`).

use super::{measure, Align, Canvas, Fit, Font, OPAQUE};
use crate::geom::Rect;
use crate::grid::{Cell, Grid};
use crate::theme::ink::{accent, bg, dim, hover, muted, rule, surface, text};
use crate::theme::{self, Palette};
use crate::ui::{approach, Clock};

pub const PAGES: [&str; 8] = ["general", "layout", "grid", "appearance", "keys", "exclusions", "experimental", "sharing"];
pub const LAYOUTS_PAGE: usize = 1;
pub const GRID: usize = 2;
/// Appearance, which the theme is part of.
pub const THEME: usize = 3;
pub const KEYS: usize = 4;
pub const EXCLUSIONS: usize = 5;
pub const EXPERIMENTS: usize = 6;
pub const SHARING: usize = 7;

// The layout, in unscaled pixels.
pub const WIDTH: i32 = 760;
pub const HEIGHT: i32 = 576;
const NAV: i32 = 168;
pub const LEFT: i32 = NAV + 28;
pub const RIGHT: i32 = WIDTH - 28;
/// Both columns start on this line: the name on the left, the first row on the right.
const TOP: i32 = 18;
/// Where the pages are listed from.
pub const NAV_TOP: i32 = TOP + ROW + 12;
/// Values end here; the arrow of the row under the cursor goes into the margin after it.
const VALUE_END: i32 = RIGHT - 16;
pub const ROW: i32 = 28;
pub const FOOT: i32 = HEIGHT - 62;
/// The box of the editor, which takes the place of the rows; below it, a line for the path of the file.
pub const EDITOR_TOP: i32 = TOP + ROW + 8;
pub const EDITOR_BOTTOM: i32 = FOOT - ROW - 2;
/// The grid page, from the top: the displays, where there are more than one; the frame of the editor
/// of the chosen one's grid (its heading, its picture, two lines of buttons); and five rows.
const STRIP: i32 = 92;
const GRID_ROWS: i32 = FOOT - 6 - 5 * ROW;
/// The chips of the buttons: how high, and how far apart.
const CHIP: i32 = 22;
const CHIP_GAP: i32 = 6;
/// The foot of the window: what the row under the cursor does, or what was just done, in two lines
/// up to here; after it, the button that resets every setting.
pub const HELP_END: i32 = RIGHT - 170;
/// Where the edit controls sit (search, processes, window classes, the editor), from the top; the
/// frames around them are painted to suit.
pub const EDIT_TOPS: [i32; 4] = [TOP + 5, TOP + ROW + 8, TOP + 2 * ROW + 176, EDITOR_TOP + 8];

/// What the rows about a layout or a theme as a whole are about.
#[derive(Clone, Copy, PartialEq)]
pub enum Subject {
    Layout,
    Theme,
}

/// What a row edits.
#[derive(Clone, Copy, PartialEq)]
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
    /// The grid page: which grid the chosen display uses, and the cell of it that is chosen: which,
    /// the share its column has (0), and the share it has of its column (1).
    Grid,
    Cell,
    CellShare(usize),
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
    /// The eyedropper of an ignore list.
    Pick(usize),
    /// A button of the editor (see `EV_EDIT`), and the path below it.
    Edit(usize),
    File,
    /// In the picture of the grid: a cell (its column and its row), and the line after a
    /// column or after a row of it.
    Cell(usize, usize),
    Line(usize, Option<usize>),
    /// On the grid page: a display (counted from 0), and a button of the editor.
    Display(usize),
    Button(usize),
}

/// A display as the grid page draws it: where it is among the others, the cells of its grid there,
/// the monitor's own name (or nothing), and whether it is tiled at all.
pub struct Screen {
    pub bounds: Rect,
    pub cells: Vec<Rect>,
    pub label: String,
    pub tiled: bool,
}

/// A button of the grid page's editor: what it says, what the foot of the window says of it while
/// the mouse is over it, and whether it can be used now.
pub struct Button {
    pub label: String,
    pub help: String,
    pub enabled: bool,
}

/// What the mouse holds in the picture of the grid.
#[derive(Clone, Copy, PartialEq)]
pub enum Grab {
    /// The line after this column, or after this row of it.
    Line(usize, Option<usize>),
    /// A cell: where the mouse took hold of it, and whether it has been carried off yet.
    Cell(usize, usize, (i32, i32), bool),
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
    pub highlight_level: f64,
    /// A page that was just opened arrives: its rows are this far (unscaled pixels) from where they
    /// belong, and this visible (0 to 255). From the page above they come from above.
    pub shift: f64,
    pub fade: f64,
    pub clock: Clock,
    pub mouse: (i32, i32),
    /// The ignore list (0: processes, 1: window classes) that gets the next window clicked, and the
    /// window the eyedropper came back with.
    pub picking: Option<usize>,
    pub picked: isize,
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
    /// is edited, and the buttons that edit it: the chosen cell's three, then the grid's three.
    pub screens: Vec<Screen>,
    pub screen: usize,
    pub buttons: Vec<Button>,
    /// Where things were painted last, topmost last.
    pub hits: Vec<(Rect, Hit)>,
}

impl View {
    /// The editor is open in place of the rows.
    pub fn editor(&self) -> bool {
        self.editing && (self.page == LAYOUTS_PAGE || self.page == THEME)
    }

    pub fn rows_top(&self) -> i32 {
        match self.page {
            KEYS => TOP + ROW + 12,
            GRID => GRID_ROWS,
            _ => TOP,
        }
    }

    pub fn visible(&self) -> usize {
        if self.editor() { 0 } else { ((FOOT - 6 - self.rows_top()) / ROW) as usize }
    }

    /// Where the highlight belongs: the top of the row under the cursor, if that row is in view.
    pub fn highlight_goal(&self) -> Option<f64> {
        let shown_row = self.cursor?.checked_sub(self.scroll).filter(|&shown_row| shown_row < self.visible())?;
        Some((self.rows_top() + ROW * shown_row as i32) as f64)
    }

    /// Moves marker, page, rows and highlight a step towards where they belong; true once they are there.
    pub fn step(&mut self, seconds: f64) -> bool {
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

    pub fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)).map(|h| h.1)
    }

    /// The mouse moved while it holds something in the picture of the grid: a line goes along,
    /// a cell is carried. False where it holds nothing.
    pub fn carry(&mut self, x: i32, y: i32) -> bool {
        let Some(grab) = self.grab else { return false };
        self.mouse = (x, y);
        match (grab, self.grid) {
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

    /// The mouse let go of what it held in the picture. A line stays where it was taken to. A cell
    /// that was carried onto another trades places with it; one that was only clicked is the chosen one.
    pub fn let_go(&mut self, x: i32, y: i32) {
        match self.grab.take() {
            Some(Grab::Line(..)) => self.edited = self.grid,
            Some(Grab::Cell(column, row, _, false)) => self.selected = Some((column, row)),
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
            }
            None => {}
        }
    }

    /// Puts the cursor on the row under the mouse: the one that is there once the rows have come to
    /// rest, so that the highlight stays with the mouse while they scroll.
    pub fn hover(&mut self) {
        let (x, y) = ((self.mouse.0 as f64 / self.scale) as i32, (self.mouse.1 as f64 / self.scale) as i32);
        let shown_row = (y - self.rows_top()).div_euclid(ROW);
        let row = self.scroll + shown_row.max(0) as usize;
        if (LEFT - 12..RIGHT + 12).contains(&x) && (0..self.visible() as i32).contains(&shown_row) && self.rows.get(row).is_some_and(|row| !matches!(row.field, Field::Heading(_))) {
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
}
/// The button at the foot that resets every setting and key, and what it says once clicked, waiting
/// for a second click.
const RESET_LABELS: [&str; 2] = ["reset all settings", "click again to reset"];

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
    let mut hits = Vec::new();
    // What the button under the mouse would do, for the foot of the window.
    let mut pointed: Option<String> = None;

    canvas.rounded(rect(0, 0, WIDTH, HEIGHT), 0, 0, 0, OPAQUE | bg());
    canvas.rounded(Rect::new(s(NAV), 0, s(NAV) + line, s(HEIGHT)), 0, 0, 0, OPAQUE | rule());
    canvas.text(&bold, "tiler", rect(28, TOP, NAV, TOP + ROW), OPAQUE | accent(), Align::Left, Fit::Clip);
    // The one accent mark: it travels to the page that is open.
    let marker = view.marker_y.round() as i32;
    canvas.rounded(rect(14, marker + 6, 17, marker + ROW - 6), line, 0, 0, OPAQUE | accent());
    for (i, name) in PAGES.iter().enumerate() {
        let y = NAV_TOP + ROW * i as i32;
        let item = rect(0, y, NAV, y + ROW);
        canvas.text(&regular, name, rect(28, y, NAV, y + ROW), if i == view.page { OPAQUE | text() } else { lit(&item, muted(), text()) }, Align::Left, Fit::Clip);
        hits.push((item, Hit::Nav(i)));
    }
    // What the keyboard does here, where a terminal program would say it: a page's own keys first.
    // Enter (or space) does what a click does.
    let usual = [("\u{2191}\u{2193}", "move"), ("\u{2190}\u{2192}", "change"), ("enter", "select"), ("tab", "next page"), ("esc", "close")];
    let legend: Vec<(&str, &str)> = match view.page {
        _ if view.editor() => vec![("esc", "back")],
        KEYS => vec![usual[0], ("enter", "set keys"), ("del", "clear"), usual[3], usual[4]],
        // Its lists are typed in: there are no rows to go through.
        EXCLUSIONS => usual[3..].to_vec(),
        GRID => (view.screens.len() > 1).then_some(("1\u{2013}9", "display")).into_iter().chain([("del", "delete"), ("ctrl+z", "undo"), ("ctrl+y", "redo")]).chain(usual).collect(),
        _ => usual.to_vec(),
    };
    for (i, (key, does)) in legend.iter().enumerate() {
        let y = HEIGHT - 20 - 22 * (legend.len() - i) as i32;
        canvas.text(&regular, key, rect(28, y, 82, y + 22), OPAQUE | muted(), Align::Left, Fit::Clip);
        canvas.text(&regular, does, rect(82, y, NAV, y + 22), OPAQUE | muted(), Align::Left, Fit::Clip);
    }

    // The highlight is one thing that moves from row to row, not a state of each row.
    if view.highlight_level > 0.0 {
        let y = view.highlight_y.round() as i32 + dy;
        canvas.rounded(rect(LEFT - 12, y + 1, RIGHT + 12, y + ROW - 1), s(5), 0, 0, (view.highlight_level as u32 * level / 255) << 24 | hover());
    }
    let (top, visible) = (view.rows_top() + dy, view.visible());
    let (bottom, scrolled) = (top + ROW * visible as i32, view.scroll_y.round() as i32);
    for (index, row) in view.rows.iter().enumerate() {
        let y = top + ROW * index as i32 - scrolled;
        if y + ROW <= top || y >= bottom {
            continue;
        }
        if let Field::Heading(title) = row.field {
            // A section: its name, and a rule from there to the end of the row.
            canvas.text(&regular, title, rect(LEFT, y, RIGHT, y + ROW), ink(muted()), Align::Left, Fit::Clip);
            let (start, middle) = (s(LEFT + 10) + measure(title), s(y + ROW / 2));
            canvas.rounded(Rect::new(start, middle, s(RIGHT), middle + line), 0, 0, 0, ink(rule()));
            continue;
        }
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
            Value::Keys { .. } => LEFT + 300,
        };
        // The row under the cursor stands out a little more: white on dark, black on light.
        let strong = if theme::ink::light(bg()) { 0 } else { 0xFFFFFF };
        canvas.text(&regular, &row.label, rect(left, y, label_end, y + ROW), tone(if current { strong } else { text() }), Align::Left, Fit::End);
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
                let (keys, tag, clear) = (rect(LEFT + 300, y, VALUE_END - 90, y + ROW), rect(VALUE_END - 78, y, VALUE_END - 22, y + ROW), rect(VALUE_END - 16, y, VALUE_END + 6, y + ROW));
                // Only a keybinding can be direct: the activation hotkey is what the others do without.
                let binding = matches!(row.field, Field::Binding(_));
                if view.capturing == Some(row.field) {
                    canvas.text(&regular, "press the new keys\u{2026}", keys, ink(accent()), Align::Right, Fit::Clip);
                } else {
                    let (shown, color) = if shown.is_empty() { ("none", muted()) } else { (shown.as_str(), text()) };
                    canvas.text(&regular, shown, keys, ink(color), Align::Right, Fit::End);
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
        }
    }
    if view.rows.len() > visible {
        let (track, count) = (ROW * visible as i32, view.rows.len() as i32);
        let thumb = rect(RIGHT + 18, top + track * scrolled / (ROW * count), RIGHT + 21, top + track * (scrolled + ROW * visible as i32) / (ROW * count));
        canvas.rounded(thumb, line, 0, 0, ink(dim()));
    }

    // Rows on their way into view or out of it are cut off where the list ends: what is above and
    // below the list is painted after them.
    for (from, to) in [(0, s(top)), (s(bottom), s(HEIGHT))] {
        canvas.rounded(Rect::new(s(NAV) + line, from, s(WIDTH), to), 0, 0, 0, OPAQUE | bg());
    }

    // The frames around the edit controls.
    let frame = |canvas: &mut Canvas, r: Rect| canvas.rounded(r, s(6), line, ink(rule()), ink(surface()));
    match view.page {
        LAYOUTS_PAGE | THEME if view.editing => {
            // The editor: the buttons that end it, what is being edited, the box, and where the text is kept.
            let mut right = RIGHT + 12;
            for (which, label) in [(2, "apply"), (1, "discard"), (0, "back")] {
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
            hits.push((path, Hit::File));
        }
        GRID => {
            let inset = |r: Rect, by: i32| Rect::new(r.left + by, r.top + by, r.right - by, r.bottom - by);
            // Where there are more displays than one, they are drawn as they are arranged, each with the
            // lines of its grid and the number the commands know it by: one is chosen, to be edited below.
            let mut top = TOP;
            if view.screens.len() > 1 {
                let places = arrange(&view.screens.iter().map(|screen| screen.bounds).collect::<Vec<_>>(), rect(LEFT - 12, TOP + dy, RIGHT + 12, TOP + STRIP + dy));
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
                }
                top += STRIP + 6;
            }
            // The editor: which display it is, the picture of its grid, and the buttons that change it.
            let bottom = GRID_ROWS - 6;
            frame(canvas, rect(LEFT - 12, top + dy, RIGHT + 12, bottom + dy));
            if let Some(screen) = view.screens.get(view.screen) {
                let mut heading = format!("display {} \u{00B7} {} \u{00D7} {}", view.screen + 1, screen.bounds.width(), screen.bounds.height());
                if !screen.label.is_empty() && measure(&format!("{heading} \u{00B7} {}", screen.label)) <= s(RIGHT - LEFT - 80) {
                    heading = format!("{heading} \u{00B7} {}", screen.label);
                }
                if !screen.tiled {
                    heading += " \u{00B7} not tiled";
                }
                canvas.text(&bold, &heading, rect(LEFT, top + 2 + dy, RIGHT, top + ROW + dy), ink(text()), Align::Left, Fit::End);
            }
            // The two lines of buttons at the foot of the frame: the chosen cell's, then the grid's.
            let first_chip = bottom - 10 - 2 * CHIP - CHIP_GAP;
            let lead = (measure("cell").max(measure("grid")) as f64 / scale) as i32 + 14;
            for (line_of, (title, range)) in [("cell", 0..3), ("grid", 3..6)].into_iter().enumerate() {
                let y = first_chip + line_of as i32 * (CHIP + CHIP_GAP);
                canvas.text(&regular, title, rect(LEFT, y + dy, LEFT + lead, y + CHIP + dy), ink(muted()), Align::Left, Fit::Clip);
                let mut x = LEFT + lead;
                for (i, button) in view.buttons.iter().enumerate().filter(|(i, _)| range.contains(i)) {
                    let width = (measure(&button.label) as f64 / scale) as i32 + 26;
                    let chip = rect(x, y + dy, x + width, y + CHIP + dy);
                    let hot = over(&chip) && view.grab.is_none();
                    canvas.rounded(chip, s(5), line, ink(rule()), ink(if hot && button.enabled { hover() } else { surface() }));
                    canvas.text(&regular, &button.label, chip, ink(if button.enabled { text() } else { dim() }), Align::Center, Fit::Clip);
                    if hot {
                        pointed = Some(button.help.clone());
                    }
                    hits.push((chip, Hit::Button(i)));
                    x += width + 8;
                }
            }
            // The display, as large as fits between the heading and the buttons, and the cells it is split
            // up into: numbered in the order windows are put into them, and there to be clicked and dragged.
            let (room_top, room) = (top + ROW + 2, first_chip - 10 - (top + ROW + 2));
            let (wide, high) = (view.display.0.max(1), view.display.1.max(1));
            let size = (s(RIGHT - LEFT) as f64 / wide as f64).min(s(room) as f64 / high as f64);
            let (width, height) = ((wide as f64 * size) as i32, (high as f64 * size) as i32);
            let (left, top) = (s(LEFT) + (s(RIGHT - LEFT) - width) / 2, s(room_top + dy) + (s(room) - height) / 2);
            let picture = Rect::offset_and_size(left, top, width, height);
            let at = |along: i32| (along as f64 * size) as i32;
            let on = |r: &Rect| Rect::new(left + at(r.left), top + at(r.top), left + at(r.right), top + at(r.bottom));
            let carried = match view.grab {
                Some(Grab::Cell(column, row, from, true)) => Some((column, row, from)),
                _ => None,
            };
            // The grid of a display that is not tiled is drawn dim, as in the strip; it can be shaped all the same.
            let tiled = view.screens.get(view.screen).is_none_or(|screen| screen.tiled);
            let tone = |color: u32| ink(if tiled { color } else { dim() });
            for (order, cell) in view.cells.iter().enumerate() {
                let (whole, here) = (on(&cell.rect), (cell.column, cell.row));
                let (chosen, moving) = (view.selected == Some(here), carried.is_some_and(|(column, row, _)| (column, row) == here));
                // What a carried cell is over is where it would go; otherwise what the mouse is over can be taken.
                let lit = over(&whole) && !moving && (carried.is_some() || view.grab.is_none());
                let tile = inset(whole, s(3));
                // The chosen one is tinted with the accent, to be told at a glance.
                let fill = if lit { ink(hover()) } else if chosen { (level * 48 / 255) << 24 | if tiled { accent() } else { dim() } } else { ink(bg()) };
                canvas.rounded(tile, s(4), if chosen { 2 * line } else { line }, tone(if chosen || lit && carried.is_some() { accent() } else { rule() }), fill);
                canvas.text(&regular, &(order + 1).to_string(), tile, tone(if moving { dim() } else if chosen { accent() } else { muted() }), Align::Center, Fit::Clip);
                hits.push((whole, Hit::Cell(cell.column, cell.row)));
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
                    }
                    hits.push((r, Hit::Line(column, row)));
                }
            }
            // A cell that is carried goes with the mouse.
            if let Some((column, row, from)) = carried {
                if let Some(r) = cell(column, row) {
                    let (r, by) = (inset(r, s(3)), (mouse.0 - from.0, mouse.1 - from.1));
                    canvas.rounded(Rect::new(r.left + by.0, r.top + by.1, r.right + by.0, r.bottom + by.1), s(4), 2 * line, ink(accent()), (level * 150 / 255) << 24 | hover());
                }
            }
            if view.cells.is_empty() {
                canvas.rounded(picture, s(4), line, ink(rule()), ink(bg()));
                canvas.text(&regular, "no grid: the layout alone places windows", inset(picture, s(8)), ink(muted()), Align::Center, Fit::Wrap);
            }
            view.picture = picture;
        }
        KEYS => frame(canvas, rect(LEFT - 12, TOP + dy, LEFT + 268, TOP + ROW + dy)),
        EXCLUSIONS => {
            canvas.text(&regular, "apps, by process name", rect(LEFT, TOP + dy, RIGHT, TOP + ROW + dy), ink(muted()), Align::Left, Fit::Clip);
            frame(canvas, rect(LEFT - 12, TOP + ROW + dy, RIGHT + 12, TOP + ROW + 156 + dy));
            canvas.text(&regular, "windows, by class name", rect(LEFT, TOP + ROW + 168 + dy, RIGHT, TOP + 2 * ROW + 168 + dy), ink(muted()), Align::Left, Fit::Clip);
            frame(canvas, rect(LEFT - 12, TOP + 2 * ROW + 168 + dy, RIGHT + 12, TOP + 2 * ROW + 324 + dy));
            // The eyedroppers, one for each list.
            for (list, top) in [TOP, TOP + ROW + 168].into_iter().enumerate() {
                let link = rect(RIGHT - 130, top + dy, RIGHT + 12, top + ROW + dy);
                let color = if view.picking == Some(list) { ink(accent()) } else { lit_ink(&link, muted(), text()) };
                canvas.text(&regular, "pick a window", Rect { right: s(RIGHT), ..link }, color, Align::Right, Fit::Clip);
                hits.push((link, Hit::Pick(list)));
            }
        }
        _ => {}
    }

    canvas.rounded(Rect::new(s(LEFT - 12), s(FOOT), s(RIGHT + 12), s(FOOT) + line), 0, 0, 0, OPAQUE | rule());
    let help = view.cursor.and_then(|c| view.rows.get(c)).map(|row| row.help).filter(|help| !help.is_empty() && !view.notice && !view.editor());
    let help = pointed.as_deref().filter(|_| !view.notice).or(help);
    canvas.text(&regular, help.unwrap_or(&view.status), rect(LEFT, FOOT + 10, HELP_END, HEIGHT - 6), OPAQUE | muted(), Align::Left, Fit::Wrap);
    let reset = rect(HELP_END + 10, FOOT + 6, RIGHT + 12, FOOT + 28);
    let (label, color) = if view.reset_armed { (RESET_LABELS[1], OPAQUE | accent()) } else { (RESET_LABELS[0], lit(&reset, muted(), text())) };
    canvas.text(&regular, label, Rect { right: s(RIGHT), ..reset }, color, Align::Right, Fit::Clip);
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
            let room = ((RIGHT as f64 * scale).round() - ((HELP_END + 10) as f64 * scale).round()) as i32;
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
        let family = crate::platform::window::font_family(true).to_string();
        let mut view = View { scale: 1.0, page: GRID, family, fade: 255.0, display: (1920, 1080), screens: vec![screen(Rect::new(0, 0, 1920, 1080)), screen(Rect::new(1920, 0, 3000, 1920))], ..View::default() };
        let mut canvas = Canvas::new(WIDTH, HEIGHT).unwrap();
        paint(&mut view, &mut canvas);
        let drawn: Vec<Rect> = view.hits.iter().filter(|hit| matches!(hit.1, Hit::Display(_))).map(|hit| hit.0).collect();
        assert_eq!(2, drawn.len());
        assert!(drawn[0].right <= drawn[1].left && drawn[1].height() > drawn[1].width(), "{drawn:?}");
        let center = drawn[1].center();
        assert!(view.hit(center.x, center.y) == Some(Hit::Display(1)));
        view.screens.truncate(1);
        paint(&mut view, &mut canvas);
        assert!(!view.hits.iter().any(|hit| matches!(hit.1, Hit::Display(_))));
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
