//! The README's animations, drawn off screen: assets/tiling.gif, keyboard.gif and dragging.gif.
//!
//! A made-up display, 800 × 450 at 100%, with stand-in windows, where everything that is tiler's is
//! real. The workspace places the tiles as the service asks it to (`Service::register_on`, `move_window`,
//! `swap_focus`, `float_window`, the drop at the end of a drag and `drag_seam`); the overlay's painters
//! draw the focus outline, the drop cards and the pop-up as `App::update_overlay` and `App::toast` make
//! them, in the terminal look; windows, outlines and the pop-up move on the application's one curve
//! (`ui::approach`, `ui::Glide`). The settings are the defaults but one: the focus outline is always on
//! ("Outline the focused window"). Made up: the windows' insides, the wallpaper, the pointer and the
//! strip under the display that shows the keys pressed.
//!
//! Each story ends as it began, and the test checks that its last frame is its first, so that the
//! animation loops. The frames go to target/media/<name>, each NNNNN-MS.bmp (its place, and how long it
//! shows in milliseconds), and `assets/gif.py` puts them together. The same tests draw the README's
//! pictures of the settings window (`media_settings`, beside the settings window's other pictures in
//! `platform::windows::overlay`), which the last line makes PNGs of:
//!
//! ```text
//! cargo test media_ -- --ignored
//! uv run --with pillow assets/gif.py target/media/tiling assets/tiling.gif
//! uv run --with pillow assets/gif.py target/media/keyboard assets/keyboard.gif
//! uv run --with pillow assets/gif.py target/media/dragging assets/dragging.gif
//! uv run --with pillow assets/gif.py target/media/settings assets
//! ```

use std::collections::HashSet;

use tiny_skia::{FillRule, Paint, PathBuilder, PixmapPaint, Stroke, Transform};

use super::overlay::{icon_rect, logo, paint_card, paint_toast, text_font, toast_size};
use super::tests::save;
use super::{measure, Align, Canvas, Fit, Font, OPAQUE};
use crate::app::activation_rows;
use crate::geom::{Point, Rect};
use crate::keys::{keys_label, Action};
use crate::layout::Rules;
use crate::platform::window;
use crate::settings::Settings;
use crate::theme::{self, Theme};
use crate::tree::{Direction, WindowId};
use crate::ui::{approach, Frame, Glide, ToastRow};
use crate::workspace::{DesktopId, Preview, TilingWorkspace};

/// The made-up display, and the strip of keys under it.
const DISPLAY: Rect = Rect::new(0, 0, 800, 450);
const STRIP: i32 = 40;
const DESKTOP: DesktopId = 1;
/// Seconds a frame: 25 a second.
const DT: f64 = 0.04;

/// The stand-in programs, by window (window n is APPS[n - 1]): a title and the colour of the icon.
const APPS: [(&str, u32); 4] = [("Browser", 0x6A9BE8), ("Terminal", 0x7CC48D), ("Editor", 0xB295E6), ("Notes", 0xE2BC6A)];
/// The made-up world's colours: the wallpaper, and the windows' inside, edge, title and placeholder text.
const WALLPAPER: u32 = 0x2B3445;
const INSIDE: u32 = 0x1A1C21;
const EDGE: u32 = 0x3A3E47;
const TITLE: [u32; 2] = [0x8E929B, 0xE4E5E8];
const LINES: [u32; 3] = [0x2E323A, 0x434852, 0x626875];
/// A window's title bar and corners, as the system draws them.
const TITLE_BAR: i32 = 30;
const CORNER: i32 = 8;

/// A window on the display: where it is drawn (on its way to `goal`) and how opaque it is.
struct Shown {
    id: WindowId,
    at: [f64; 4],
    goal: Rect,
    alpha: f64,
    closing: bool,
}

/// A window held by its title bar: where the pointer holds it, what a drop now would do (the
/// service's `shown`, `aimed_at` and `aimed_since`) and whether Shift is down.
struct Drag {
    window: WindowId,
    grab: Point,
    size: Point,
    preview: Option<Preview>,
    aimed_at: Option<(Point, bool)>,
    aimed_since: f64,
}

/// The frames written so far. The first is held back until the end: the last is the same picture
/// (the story loops), and the two become one.
struct Film {
    name: &'static str,
    count: usize,
    first: Option<(Vec<u8>, u32)>,
    last: Option<(Vec<u8>, u32)>,
}

impl Film {
    fn add(&mut self, frame: &Canvas) {
        let (data, ms) = (frame.pixmap().data(), (DT * 1000.0).round() as u32);
        match &mut self.last {
            Some((last, shown)) if last.as_slice() == data => *shown += ms,
            last => {
                if let Some(done) = last.replace((data.to_vec(), ms)) {
                    self.write(done);
                }
            }
        }
    }

    fn write(&mut self, (data, ms): (Vec<u8>, u32)) {
        if self.first.is_none() {
            self.first = Some((data, ms));
            return;
        }
        self.count += 1;
        self.save(self.count, &data, ms);
    }

    fn save(&self, n: usize, data: &[u8], ms: u32) {
        let mut frame = Canvas::new(DISPLAY.width(), DISPLAY.height() + STRIP).unwrap();
        frame.pixmap_mut().data_mut().copy_from_slice(data);
        // An absolute name: `save` puts it there rather than in the temp directory.
        save(&frame, &format!("{}/{}/{n:05}-{ms}.bmp", dir(), self.name));
    }

    fn finish(mut self) {
        let ((first, held), (last, shown)) = (self.first.take().unwrap(), self.last.take().unwrap());
        assert!(first == last, "{}: the last frame is not the first, so the animation would jump where it loops", self.name);
        self.save(0, &first, held + shown);
        println!("{}: {} frames", self.name, self.count + 1);
    }
}

fn dir() -> String {
    concat!(env!("CARGO_MANIFEST_DIR"), "/target/media").to_string()
}

fn rect(at: [f64; 4]) -> Rect {
    let [left, top, right, bottom] = at.map(|v| (v + 0.5).floor() as i32);
    Rect::new(left, top, right, bottom)
}

fn edges(r: Rect) -> [f64; 4] {
    [r.left, r.top, r.right, r.bottom].map(f64::from)
}

fn grown(r: Rect, by: i32) -> Rect {
    Rect::new(r.left - by, r.top - by, r.right + by, r.bottom + by)
}

/// A picture over another, `alpha` (0 to 255) strong.
fn copy(onto: &mut Canvas, part: &Canvas, left: i32, top: i32, alpha: u8) {
    let paint = PixmapPaint { opacity: alpha as f32 / 255.0, ..PixmapPaint::default() };
    onto.pixmap_mut().draw_pixmap(left, top, part.pixmap().as_ref(), &paint, Transform::identity(), None);
}

/// A shape of straight lines, filled and outlined.
fn shape(canvas: &mut Canvas, points: &[(f32, f32)], at: Point, fill: u32, line: Option<(u32, f32)>) {
    let mut path = PathBuilder::new();
    path.move_to(points[0].0, points[0].1);
    points[1..].iter().for_each(|&(x, y)| path.line_to(x, y));
    if fill != 0 {
        path.close();
    }
    let Some(path) = path.finish() else { return };
    let paint = |color: u32| {
        let mut paint = Paint::default();
        paint.set_color_rgba8((color >> 16) as u8, (color >> 8) as u8, color as u8, 255);
        paint
    };
    let transform = Transform::from_translate(at.x as f32, at.y as f32);
    if fill != 0 {
        canvas.pixmap_mut().fill_path(&path, &paint(fill), FillRule::Winding, transform, None);
    }
    if let Some((color, width)) = line {
        canvas.pixmap_mut().stroke_path(&path, &paint(color), &Stroke { width, ..Stroke::default() }, transform, None);
    }
}

/// The icon of a stand-in program: a rounded square in its colour.
fn icon(canvas: &mut Canvas, r: Rect, id: WindowId) {
    canvas.rounded(r, r.width() / 4, 0, 0, OPAQUE | APPS[id as usize - 1].1);
    let inner = r.width() / 4;
    canvas.rounded(Rect::new(r.left + inner, r.top + inner, r.right - inner, r.bottom - inner), inner / 2, 0, 0, 0x60 << 24 | INSIDE);
}

/// A line of placeholder text: its indent, its share of the width, its shade, its height, and whether a
/// mark goes before it.
type Row = (i32, f64, usize, i32, bool);

/// A stand-in window as a quiet program in dark mode draws itself: a title bar with its icon, name and
/// buttons, and a few lines where its text would be, laid out by what kind of program it is.
fn stand_in(canvas: &mut Canvas, r: Rect, id: WindowId, active: bool) {
    canvas.rounded(r, CORNER, 1, OPAQUE | EDGE, OPAQUE | INSIDE);
    let bar = Rect::new(r.left, r.top, r.right, r.top + TITLE_BAR);
    icon(canvas, Rect::offset_and_size(r.left + 11, r.top + 8, 14, 14), id);
    let font = Font { family: window::font_family(false).into(), size: 12.0, bold: false };
    canvas.text(&font, APPS[id as usize - 1].0, Rect::new(r.left + 33, bar.top, r.right - 100, bar.bottom), OPAQUE | TITLE[active as usize], Align::Left, Fit::End);
    // Minimise, maximise, close.
    let (y, x) = (bar.top + TITLE_BAR / 2, r.right - 22);
    let mark = TITLE[0];
    if r.width() > 160 {
        shape(canvas, &[(-4.5, 0.5), (4.5, 0.5)], Point::new(x - 68, y), 0, Some((mark, 1.0)));
        shape(canvas, &[(-4.5, -4.5), (4.5, -4.5), (4.5, 4.5), (-4.5, 4.5), (-4.5, -4.5)], Point::new(x - 34, y), 0, Some((mark, 1.0)));
        shape(canvas, &[(-4.5, -4.5), (4.5, 4.5)], Point::new(x, y), 0, Some((mark, 1.0)));
        shape(canvas, &[(4.5, -4.5), (-4.5, 4.5)], Point::new(x, y), 0, Some((mark, 1.0)));
    }
    // The lines of text, as many as fit.
    let inside = Rect::new(r.left + 14, bar.bottom + 10, r.right - 14, r.bottom - 10);
    let (rows, step): (&[Row], i32) = match id {
        1 => (&[(0, 1.0, 0, 18, false), (0, 0.5, 2, 9, false), (0, 0.94, 1, 6, false), (0, 0.88, 1, 6, false), (0, 0.97, 1, 6, false), (0, 0.6, 1, 6, false), (0, 0.9, 1, 6, false), (0, 0.84, 1, 6, false), (0, 0.4, 1, 6, false)], 15),
        2 => (&[(10, 0.3, 2, 6, true), (0, 0.72, 1, 6, false), (0, 0.55, 1, 6, false), (0, 0.8, 1, 6, false), (10, 0.42, 2, 6, true), (0, 0.6, 1, 6, false), (0, 0.38, 1, 6, false), (10, 0.25, 2, 6, true)], 14),
        3 => (&[(0, 0.42, 2, 6, false), (16, 0.55, 1, 6, false), (32, 0.4, 1, 6, false), (32, 0.62, 1, 6, false), (16, 0.2, 1, 6, false), (0, 0.08, 2, 6, false), (0, 0.5, 2, 6, false), (16, 0.66, 1, 6, false), (16, 0.3, 1, 6, false)], 14),
        _ => (&[(0, 0.45, 2, 9, false), (14, 0.62, 1, 6, true), (14, 0.76, 1, 6, true), (14, 0.5, 1, 6, true), (14, 0.68, 1, 6, true), (14, 0.4, 1, 6, true)], 17),
    };
    let mut top = inside.top;
    for (n, &(indent, share, shade, height, marked)) in rows.iter().enumerate() {
        if top + height > inside.bottom {
            break;
        }
        let left = inside.left + indent + if id == 3 { 18 } else { 0 };
        if id == 3 {
            canvas.rounded(Rect::offset_and_size(inside.left, top, 8, height), 3, 0, 0, OPAQUE | LINES[0]);
        }
        if marked {
            let color = APPS[id as usize - 1].1;
            match id {
                2 => canvas.rounded(Rect::offset_and_size(inside.left, top, 6, height), 2, 0, 0, OPAQUE | color),
                _ => canvas.rounded(Rect::offset_and_size(inside.left, top - 1, 8, 8), 2, 1, OPAQUE | LINES[2], 0),
            }
        }
        let width = (((inside.right - left) as f64 * share) as i32).max(4);
        let color = if id == 3 && shade == 2 { APPS[2].1 } else { LINES[shade] };
        canvas.rounded(Rect::offset_and_size(left, top, width, height), height.min(18) / 2, 0, 0, OPAQUE | if id == 1 && n == 0 { 0x24272E } else { color });
        top += step + height - 6 + if id == 1 && n <= 1 { 8 } else { 0 };
    }
}

/// The pointer: an arrow, or while the line between tiles is held, the arrows of a resize.
fn pointer(canvas: &mut Canvas, at: Point, resize: bool) {
    const ARROW: [(f32, f32); 7] = [(0.5, 0.5), (0.5, 17.5), (4.5, 13.5), (7.5, 20.0), (10.0, 19.0), (7.0, 12.5), (12.5, 12.5)];
    const RESIZE: [(f32, f32); 10] = [(0.0, -11.0), (5.5, -5.5), (2.0, -5.5), (2.0, 5.5), (5.5, 5.5), (0.0, 11.0), (-5.5, 5.5), (-2.0, 5.5), (-2.0, -5.5), (-5.5, -5.5)];
    shape(canvas, if resize { &RESIZE } else { &ARROW }, at, 0xFFFFFF, Some((0x000000, 1.0)));
}

/// The display as tiler sees it, and everything on it.
struct Scene {
    ws: TilingWorkspace,
    settings: Settings,
    theme: Theme,
    /// Back to front.
    windows: Vec<Shown>,
    /// The window the keyboard goes to, tiled or floating.
    focused: Option<WindowId>,
    floating: HashSet<WindowId>,
    highlight: Option<Glide>,
    cards: Vec<Option<Glide>>,
    toast: Option<Canvas>,
    toast_level: f64,
    toast_wanted: bool,
    command_pending: bool,
    pointer: Option<Point>,
    keys: Vec<String>,
    drag: Option<Drag>,
    /// The window whose seam is held, which edges, where the pointer took hold, and its tile then.
    seam: Option<(WindowId, Point, Point, Rect)>,
    time: f64,
    busy: bool,
    film: Option<Film>,
}

impl Scene {
    /// An empty display, tiled as tiler comes, in the terminal look with the accent it has where the
    /// system tells none.
    fn new() -> Scene {
        let settings = Settings { show_focus: true, ..Settings::default() };
        let theme = Theme::from_settings(&settings, theme::accent_of(&settings, None), true, theme::rounded(&settings, true));
        let mut ws = TilingWorkspace::new(|_| None);
        (ws.rules, ws.drop_zones, ws.grid) = (Rules::built_in(&settings.layout), settings.delay_reposition, settings.grid_for(""));
        ws.layout = ws.rules.hints(DISPLAY, 1.0);
        ws.register_desktop(DESKTOP, DISPLAY, ws.layout.orientation).unwrap();
        let tree = ws.tree_mut(DESKTOP).unwrap();
        tree.node_mut(tree.root).spacing = settings.window_padding;
        Scene {
            ws, settings, theme, windows: Vec::new(), focused: None, floating: HashSet::new(), highlight: None, cards: Vec::new(),
            toast: None, toast_level: 0.0, toast_wanted: false, command_pending: false, pointer: None, keys: Vec::new(),
            drag: None, seam: None, time: 0.0, busy: false, film: None,
        }
    }

    fn shown(&mut self, id: WindowId) -> &mut Shown {
        self.windows.iter_mut().find(|w| w.id == id).unwrap()
    }

    fn tile(&self, id: WindowId) -> Rect {
        self.ws.tree(DESKTOP).unwrap().computed_rect(self.ws.find_window(id).unwrap().1)
    }

    /// Arranges the tiles, and every tiled window sets off for its own (`Service::update_layout`);
    /// one that is held stays where the pointer has it.
    fn lay_out(&mut self) {
        let tree = self.ws.tree_mut(DESKTOP).unwrap();
        tree.measure(&|_| None);
        tree.arrange().expect("the stand-ins fit");
        tree.gc();
        let held = self.drag.as_ref().map(|d| d.window);
        let tree = self.ws.tree(DESKTOP).unwrap();
        for node in tree.windows(tree.root) {
            let (id, tile) = (tree.hwnd(node).unwrap(), tree.computed_rect(node));
            if Some(id) != held {
                self.windows.iter_mut().find(|w| w.id == id).unwrap().goal = tile;
            }
        }
    }

    /// The row or column a window is in takes the gap between windows (`Service::style_parent`).
    fn style(&mut self, id: WindowId) {
        let (spacing, node) = (self.settings.window_padding, self.ws.find_window(id).unwrap().1);
        let tree = self.ws.tree_of(node).unwrap();
        if let Some(parent) = tree.parent(node) {
            tree.node_mut(parent).spacing = spacing;
        }
    }

    /// The system gives a window the focus and brings it to the front; tiler follows (`Service::got_focus`).
    fn activate(&mut self, id: WindowId) {
        let at = self.windows.iter().position(|w| w.id == id).unwrap();
        let window = self.windows.remove(at);
        self.windows.push(window);
        self.focused = Some(id);
        self.ws.set_focus_window(id);
    }

    /// A program opens its window: it is tiled where the layout says (`Service::window_added`), and put
    /// there at once while the others glide aside.
    fn open(&mut self, id: WindowId) {
        // Where the program would put it by itself, which is where it goes when it floats.
        let home = Rect::offset_and_size(DISPLAY.width() / 2 - 240, DISPLAY.height() / 2 - 150, 480, 300);
        self.windows.push(Shown { id, at: edges(home), goal: home, alpha: 0.0, closing: false });
        self.tile_again(id, home);
        self.activate(id);
        self.lay_out();
        let window = self.shown(id);
        window.at = edges(window.goal);
    }

    /// `Service::register_on`: no two stand-ins are of one program, so where the layout says.
    fn tile_again(&mut self, id: WindowId, at: Rect) {
        self.ws.register_window(id, Some(DESKTOP), at, self.settings.auto_split_count as usize).unwrap();
        self.style(id);
    }

    /// A window closes; the system gives the focus to the one in front of the rest.
    fn close(&mut self, id: WindowId) {
        self.ws.unregister_window(id, true).unwrap();
        self.ws.forget_window(id);
        self.shown(id).closing = true;
        self.focused = None;
        if let Some(next) = self.windows.iter().rev().find(|w| !w.closing).map(|w| w.id) {
            self.activate(next);
        }
        self.lay_out();
    }

    /// The commands that would do something now, as the pop-up lists them (`Service::available_actions`,
    /// on one display and one desktop).
    fn available(&self) -> Vec<Action> {
        use Action::*;
        let (tree, focus) = (self.ws.tree(DESKTOP).unwrap(), self.ws.focus(DESKTOP));
        let mut out = vec![RetileDesktop, NextGrid];
        if let Some(node) = focus {
            out.extend([OpenNextBelow, OpenNextBeside]);
            if tree.parent(node).is_some_and(|parent| parent != tree.root) {
                out.push(MoveOutOfGroup);
            }
        }
        if self.focused.is_some() {
            out.extend([ToggleFloating, SnapLeft, SnapRight]);
        }
        let possible: Vec<Direction> = [Direction::Left, Direction::Up, Direction::Right, Direction::Down].into_iter().filter(|&d| self.ws.focus_and_adjacent_window(DESKTOP, d).is_ok()).collect();
        out.extend(possible.iter().map(|&d| MoveFocus(d)));
        out.extend(possible.iter().map(|&d| Move(d)));
        out.extend(possible.iter().map(|&d| Swap(d)));
        if focus.is_some() {
            out.extend([IncreaseWidth, DecreaseWidth, IncreaseHeight, DecreaseHeight]);
        }
        out.extend([ShowDesktop, ToggleTiling, Cancel]);
        out
    }

    /// The hotkey: the pop-up comes up with what can be done (`App::on_activated`).
    fn hotkey(&mut self) {
        self.keys = vec![keys_label(self.settings.activation_hotkey.as_ref().unwrap())];
        self.command_pending = true;
        let rows: Vec<ToastRow> = activation_rows(&self.settings, &self.available()).unwrap();
        // Lower case throughout, as `App::toast` shows it.
        let rows: Vec<ToastRow> = rows.into_iter().map(|(keys, text)| (keys.to_lowercase(), text.to_lowercase())).collect();
        let (width, height) = toast_size(&self.theme, &rows, 1.0);
        let mut toast = Canvas::new(width, height).unwrap();
        paint_toast(&mut toast, &self.theme, &rows, 1.0);
        (self.toast, self.toast_wanted) = (Some(toast), true);
    }

    /// The key of a command after the hotkey: the pop-up goes, and the command is carried out as the
    /// service does it.
    fn command(&mut self, action: Action) {
        let keys = self.settings.keybindings.iter().find(|(a, _)| *a == action).and_then(|(_, b)| b.as_ref()).unwrap();
        self.keys.push(keys_label(&keys.keys));
        (self.toast_wanted, self.command_pending) = (false, false);
        let focus_and = |ws: &TilingWorkspace, d: Direction| ws.focus_and_adjacent_window(DESKTOP, d).unwrap();
        match action {
            Action::MoveFocus(d) => {
                let (_, next) = focus_and(&self.ws, d);
                let id = self.ws.tree(DESKTOP).unwrap().hwnd(next).unwrap();
                self.activate(id);
            }
            Action::Move(d) => {
                let (focused, adjacent) = focus_and(&self.ws, d);
                let tree = self.ws.tree_mut(DESKTOP).unwrap();
                match (tree.parent(focused), tree.parent(adjacent)) {
                    (Some(a), Some(b)) if a == b => {
                        let (from, to) = (tree.index_of(a, focused), tree.index_of(a, adjacent));
                        tree.move_child(a, from, to);
                    }
                    _ if matches!(d, Direction::Left | Direction::Up) => self.ws.move_after(focused, adjacent).unwrap(),
                    _ => self.ws.move_before(focused, adjacent).unwrap(),
                }
            }
            Action::Swap(d) => {
                let (focused, adjacent) = focus_and(&self.ws, d);
                self.ws.tree_mut(DESKTOP).unwrap().swap(focused, adjacent);
            }
            Action::ToggleFloating => {
                let id = self.focused.unwrap();
                if self.floating.remove(&id) {
                    let at = self.shown(id).goal;
                    self.tile_again(id, at);
                    self.ws.set_focus_window(id);
                } else {
                    // `Service::window_floated`: as large as before it was tiled, in the middle of the
                    // display, put there at once.
                    self.floating.insert(id);
                    self.ws.unregister_window(id, true).unwrap();
                    let home = self.ws.original_position(id).unwrap();
                    let middle = Rect::offset_and_size(DISPLAY.width() / 2 - home.width() / 2, DISPLAY.height() / 2 - home.height() / 2, home.width(), home.height());
                    let window = self.shown(id);
                    (window.goal, window.at) = (middle, edges(middle));
                }
            }
            _ => unimplemented!("{action:?}"),
        }
        self.lay_out();
    }

    /// The hotkey, a moment later the key of the command, and time to see it done.
    fn give(&mut self, action: Action) {
        self.hotkey();
        self.wait(0.36);
        self.command(action);
        self.wait(0.84);
        self.keys.clear();
        self.wait(0.2);
    }

    /// The pointer goes to `to` in so many seconds, slow, fast, slow, as a hand moves it; whatever it
    /// holds goes along.
    fn point(&mut self, to: Point, seconds: f64) {
        let from = self.pointer.unwrap();
        let frames = (seconds / DT).round().max(1.0) as i32;
        for i in 1..=frames {
            let t = i as f64 / frames as f64;
            let t = t * t * (3.0 - 2.0 * t);
            let along = |a: i32, b: i32| a + ((b - a) as f64 * t).round() as i32;
            self.move_pointer(Point::new(along(from.x, to.x), along(from.y, to.y)));
            self.frame();
        }
    }

    fn move_pointer(&mut self, at: Point) {
        self.pointer = Some(at);
        if let Some((id, sides, from, grabbed)) = self.seam {
            // `Service::drag_seam`: the edges held follow the pointer, and all that gives way moves at once.
            let along = |edge: i32, side: i32, by: i32| if edge == side { by } else { 0 };
            let (dx, dy) = (at.x - from.x, at.y - from.y);
            let new = Rect::new(grabbed.left + along(sides.x, -1, dx), grabbed.top + along(sides.y, -1, dy), grabbed.right + along(sides.x, 1, dx), grabbed.bottom + along(sides.y, 1, dy));
            self.ws.resize_window(id, new, self.tile(id)).unwrap();
            self.lay_out();
            for window in self.windows.iter_mut() {
                window.at = edges(window.goal);
            }
        }
        let Some(drag) = &self.drag else { return };
        // The window held goes where the pointer has it, and tiler shows what a drop there would do
        // (`Service::position_changed`, `aim`, `aim_at`).
        let (id, held) = (drag.window, Rect::offset_and_size(at.x - drag.grab.x, at.y - drag.grab.y, drag.size.x, drag.size.y));
        let window = self.shown(id);
        (window.goal, window.at) = (held, edges(held));
        let shift = self.keys.iter().any(|k| k == "Shift");
        let preview = self.ws.preview_move(id, at, shift);
        let drag = self.drag.as_mut().unwrap();
        let (rect, shown) = (preview.as_ref().map(|p| p.rect), drag.preview.as_ref().map(|p| p.rect));
        let from = drag.aimed_at.filter(|aimed| aimed.1 == shift).map(|aimed| aimed.0);
        // `holds`: from one place to the next, the preview stays until the pointer is 14 pixels clear.
        if shown.is_some() && rect.is_some() && shown != rect && from.is_some_and(|from| (at.x - from.x).abs().max((at.y - from.y).abs()) < 14) {
            return;
        }
        drag.aimed_at = rect.map(|_| (at, shift));
        if rect != shown {
            drag.aimed_since = self.time;
        }
        drag.preview = preview;
    }

    /// The left button goes down on a window's title bar: the system gives it the focus, and it is held.
    fn grab(&mut self, id: WindowId) {
        let at = self.pointer.unwrap();
        self.activate(id);
        let r = self.shown(id).goal;
        self.drag = Some(Drag { window: id, grab: Point::new(at.x - r.left, at.y - r.top), size: r.size(), preview: None, aimed_at: None, aimed_since: self.time });
    }

    /// The left button goes down on the line between two tiles: the bottom edge of `id`'s.
    fn grab_seam(&mut self, id: WindowId) {
        self.seam = Some((id, Point::new(0, 1), self.pointer.unwrap(), self.tile(id)));
    }

    /// Shift goes down or up: what a drop would do changes at once (`Service::review_drag`).
    fn shift(&mut self, down: bool) {
        self.keys = if down { vec!["Shift".into()] } else { Vec::new() };
        let (Some(drag), Some(at)) = (self.drag.as_mut(), self.pointer) else { return };
        let preview = self.ws.preview_move(drag.window, at, down);
        if preview.as_ref().map(|p| p.rect) != drag.preview.as_ref().map(|p| p.rect) {
            drag.aimed_since = self.time;
        }
        drag.aimed_at = preview.as_ref().map(|_| (at, down));
        drag.preview = preview;
    }

    /// The left button comes up: what is held is dropped where its preview was taken up, and every
    /// window glides to its tile, the dropped one from where it was let go (`Service::move_size_end`).
    fn release(&mut self) {
        if let Some(drag) = self.drag.take() {
            let (at, whole) = drag.aimed_at.expect("a drop somewhere");
            self.ws.move_window(drag.window, at, whole).unwrap();
            self.ws.set_focus_window(drag.window);
            self.style(drag.window);
        }
        self.seam = None;
        self.lay_out();
    }

    /// What the overlay shows, as `App::update_overlay` asks for it: where a drop would put the window
    /// held, and what comes along or moves aside; else the outline around the focused window.
    fn update_overlay(&mut self) {
        let (theme, interaction) = (&self.theme, self.drag.is_some() || self.seam.is_some());
        let (inset, width) = (4, theme.focus_border_width);
        let tile_radius = theme.focus_radius.unwrap_or(if theme::rounded(&self.settings, true) { 8 } else { 0 });
        let card = |r: Rect, width: i32, fill: u8| Frame { rect: grown(r, -inset), color: theme.preview_border, width, radius: tile_radius, fill, opacity: 255, icon: None, scale: 1.0 };
        let mut wanted: Vec<Frame> = Vec::new();
        let preview = self.drag.as_ref().and_then(|drag| Some((drag.preview.as_ref()?, self.time - drag.aimed_since >= 0.15)));
        if let Some((preview, settled)) = preview {
            if preview.swap || self.settings.show_affected_windows && settled {
                wanted.extend(preview.others.iter().map(|&(r, window)| Frame { rect: r, color: theme.palette.muted, icon: Some(window), ..card(r, 1, 40) }));
            }
            wanted.extend(preview.carried.iter().map(|&(r, window)| Frame { rect: r, icon: Some(window), ..card(r, width, 64) }));
        }
        let focus = || {
            let (tree, node) = (self.ws.tree(DESKTOP)?, self.ws.focus(DESKTOP)?);
            (!interaction && self.focused == tree.hwnd(node)).then(|| tree.computed_rect(node))
        };
        let shows_focus = self.settings.show_focus || self.command_pending && self.settings.show_focus_during_action;
        let highlight = match preview {
            Some((preview, _)) => Some(Frame { rect: preview.rect, icon: preview.window, ..card(preview.rect, width, 64) }),
            None => shows_focus.then(focus).flatten().map(|rect| {
                // It runs outside the window, its corners wider by its thickness.
                let radius = theme.focus_radius.unwrap_or(CORNER).max(0);
                Frame { rect: grown(rect, width.max(1)), color: theme.focus_border, width, radius: if radius > 0 { radius + width } else { 0 }, fill: 0, opacity: 255, icon: None, scale: 1.0 }
            }),
        };
        for glide in self.cards.iter_mut().flatten() {
            glide.leaving = !wanted.contains(&glide.target);
        }
        for card in wanted {
            if !self.cards.iter().flatten().any(|glide| glide.target == card) {
                match self.cards.iter_mut().find(|entry| entry.is_none()) {
                    Some(empty) => *empty = Some(Glide::new(card)),
                    None => self.cards.push(Some(Glide::new(card))),
                }
            }
        }
        match (&mut self.highlight, highlight) {
            (Some(glide), Some(target)) => (glide.target, glide.leaving) = (target, false),
            (Some(glide), None) => glide.leaving = true,
            (none, target) => *none = target.map(Glide::new),
        }
    }

    /// One frame on: everything moves a step towards where it is going, and the picture is filmed.
    fn frame(&mut self) {
        self.update_overlay();
        let mut busy = false;
        for window in self.windows.iter_mut() {
            let goal = edges(window.goal);
            for (at, goal) in window.at.iter_mut().zip(goal) {
                *at = approach(*at, goal, DT);
            }
            // The system's own fade as a window opens or closes (made up: a quick straight one).
            window.alpha = (window.alpha + if window.closing { -64.0 } else { 64.0 }).clamp(0.0, 255.0);
            busy |= window.at != goal || !matches!(window.alpha as i32, 0 | 255);
        }
        self.windows.retain(|w| !(w.closing && w.alpha == 0.0));
        for glide in self.cards.iter_mut().flatten().chain(&mut self.highlight) {
            busy |= !glide.step(DT);
        }
        for entry in self.cards.iter_mut().chain([&mut self.highlight]) {
            entry.take_if(|glide| glide.is_gone());
        }
        while self.cards.last().is_some_and(Option::is_none) {
            self.cards.pop();
        }
        let goal = if self.toast_wanted { 255.0 } else { 0.0 };
        self.toast_level = approach(self.toast_level, goal, DT);
        self.busy = busy || self.toast_level != goal;
        self.time += DT;
        if let Some(mut film) = self.film.take() {
            film.add(&self.paint());
            self.film = Some(film);
        }
    }

    fn wait(&mut self, seconds: f64) {
        for _ in 0..(seconds / DT).round() as i32 {
            self.frame();
        }
    }

    /// Until nothing moves.
    fn settle(&mut self) {
        for _ in 0..100 {
            self.frame();
            if !self.busy {
                return;
            }
        }
        panic!("still moving");
    }

    fn record(&mut self, name: &'static str) {
        self.film = Some(Film { name, count: 0, first: None, last: None });
        let _ = std::fs::remove_dir_all(format!("{}/{name}", dir()));
        std::fs::create_dir_all(format!("{}/{name}", dir())).unwrap();
    }

    fn finish(&mut self) {
        self.film.take().unwrap().finish();
    }

    /// The picture: the wallpaper, the windows, what tiler draws over them, the pointer, and the
    /// strip of keys under it all.
    fn paint(&self) -> Canvas {
        let mut canvas = Canvas::new(DISPLAY.width(), DISPLAY.height() + STRIP).unwrap();
        canvas.rounded(DISPLAY, 0, 0, 0, OPAQUE | WALLPAPER);
        for window in &self.windows {
            let r = rect(window.at);
            let active = Some(window.id) == self.focused;
            if window.alpha >= 255.0 {
                stand_in(&mut canvas, r, window.id, active);
            } else if let Some(mut alone) = Canvas::new(r.width(), r.height()) {
                stand_in(&mut alone, Rect::new(0, 0, r.width(), r.height()), window.id, active);
                copy(&mut canvas, &alone, r.left, r.top, window.alpha as u8);
            }
        }
        // The cards, then the outline over them (on screen, each is a window of the overlay's).
        for frame in self.cards.iter().flatten().chain(&self.highlight).map(Glide::frame) {
            let Some(mut card) = Canvas::new(frame.rect.width(), frame.rect.height()) else { continue };
            paint_card(&mut card, &frame, 1.0, 0, 0);
            if let (Some(r), Some(id)) = (icon_rect(&frame, 1.0), frame.icon) {
                icon(&mut card, Rect::offset_and_size(r.left - frame.rect.left, r.top - frame.rect.top, r.width(), r.height()), id);
            }
            copy(&mut canvas, &card, frame.rect.left, frame.rect.top, frame.opacity);
        }
        // The pop-up, at the bottom of the display: it fades in as it rises into place (`show_toast`, `place_toast`).
        if let Some(toast) = self.toast.as_ref().filter(|_| self.toast_level > 0.0) {
            let lower = (10.0 * (255.0 - self.toast_level) / 255.0).round() as i32;
            let (left, top) = (DISPLAY.left + (DISPLAY.width() - toast.width()) / 2, DISPLAY.bottom - toast.height() - 72);
            copy(&mut canvas, toast, left, top.max(DISPLAY.top) + lower, self.toast_level as u8);
        }
        if let Some(at) = self.pointer {
            pointer(&mut canvas, at, self.seam.is_some());
        }
        self.paint_strip(&mut canvas);
        canvas
    }

    /// Under the display: tiler's icon and name, and the keys being pressed, in the colours of the look.
    fn paint_strip(&self, canvas: &mut Canvas) {
        let (palette, top) = (self.theme.palette, DISPLAY.bottom);
        canvas.rounded(Rect::new(0, top, DISPLAY.width(), top + STRIP), 0, 0, 0, OPAQUE | palette.background);
        canvas.rounded(Rect::new(0, top, DISPLAY.width(), top + 1), 0, 0, 0, OPAQUE | palette.border);
        if let Some(mark) = logo(16, palette.accent) {
            copy(canvas, &mark, 16, top + 12, 255);
        }
        let font = text_font(Some(&self.theme), 13, false);
        canvas.text(&font, "tiler", Rect::new(40, top, 160, top + STRIP), OPAQUE | palette.muted, Align::Left, Fit::Clip);
        // Key caps, "+" between the keys of one press and "then" between presses, in the middle.
        let label = |key: &str| match key {
            "Left" => "\u{2190}".to_string(),
            "Up" => "\u{2191}".to_string(),
            "Right" => "\u{2192}".to_string(),
            "Down" => "\u{2193}".to_string(),
            key => key.to_lowercase(),
        };
        let mut parts: Vec<(String, bool)> = Vec::new();
        for (n, press) in self.keys.iter().enumerate() {
            if n > 0 {
                parts.push(("then".into(), false));
            }
            for (k, key) in press.split(" + ").enumerate() {
                if k > 0 {
                    parts.push(("+".into(), false));
                }
                parts.push((label(key), true));
            }
        }
        let (pad, gap) = (9, 8);
        let width = |(text, cap): &(String, bool)| measure(&font, text) + if *cap { 2 * pad } else { 0 };
        let total: i32 = parts.iter().map(width).sum::<i32>() + gap * (parts.len() as i32 - 1).max(0);
        let mut left = (DISPLAY.width() - total) / 2;
        for part in &parts {
            let r = Rect::offset_and_size(left, top + 8, width(part), STRIP - 16);
            if part.1 {
                canvas.rounded(r, 5, 1, OPAQUE | palette.border, OPAQUE | palette.surface);
            }
            canvas.text(&font, &part.0, r, OPAQUE | if part.1 { palette.text } else { palette.dim }, Align::Center, Fit::Clip);
            left = r.right + gap;
        }
    }
}

/// Where a window is held to be dragged: on its title bar, a little in from its left.
fn title_bar(r: Rect) -> Point {
    Point::new(r.left + 96, r.top + TITLE_BAR / 2)
}

/// tiling.gif: on an empty display windows open one after another, and the tiles make room for each;
/// one closes and the rest fill in, and so on until the display is empty again.
#[test]
#[ignore = "writes the frames of an animation in the README"]
fn media_tiling() {
    let mut s = Scene::new();
    s.record("tiling");
    s.wait(0.4);
    for id in 1..=4 {
        s.open(id);
        s.wait(1.1);
    }
    s.wait(0.5);
    for (id, then) in [(2, 1.3), (4, 0.8), (3, 0.8), (1, 0.6)] {
        s.close(id);
        s.wait(then);
    }
    s.settle();
    s.finish();
}

/// keyboard.gif: the hotkey brings up the pop-up with the commands; then, each after the hotkey, the
/// focus moves, a window moves, two swap, one floats and is tiled again, and the focus goes back.
#[test]
#[ignore = "writes the frames of an animation in the README"]
fn media_keyboard() {
    use crate::tree::Direction::*;
    let mut s = Scene::new();
    // Browser floated and tiled again: Terminal and Editor in a column, Browser beside them.
    (1..=3).for_each(|id| s.open(id));
    s.activate(1);
    s.command(Action::ToggleFloating);
    s.command(Action::ToggleFloating);
    s.activate(3);
    s.keys.clear();
    s.settle();
    s.record("keyboard");
    s.wait(0.6);
    s.hotkey();
    s.wait(2.4);
    s.command(Action::MoveFocus(Right));
    s.wait(0.84);
    s.keys.clear();
    s.wait(0.2);
    for action in [Action::Move(Left), Action::Swap(Up), Action::ToggleFloating, Action::ToggleFloating, Action::MoveFocus(Left)] {
        s.give(action);
    }
    s.settle();
    s.finish();
}

/// dragging.gif: Terminal dropped on Browser, and the two swap; Editor dropped on the bottom edge of
/// Terminal, and it goes below it; Terminal dragged with Shift held, and its whole column comes along;
/// then the line between Terminal and Editor dragged, and both follow it.
#[test]
#[ignore = "writes the frames of an animation in the README"]
fn media_dragging() {
    let mut s = Scene::new();
    (1..=3).for_each(|id| s.open(id));
    // The line between Terminal and Editor where the story leaves it: dragged up from halfway.
    let (seam, up) = (Point::new(s.tile(2).center().x, s.tile(2).bottom + 2), Point::new(s.tile(2).center().x, s.tile(2).bottom - 41));
    s.pointer = Some(seam);
    s.grab_seam(2);
    s.move_pointer(up);
    s.release();
    s.activate(2);
    s.settle();
    s.record("dragging");
    s.wait(0.5);
    // Onto another window: the two swap.
    s.point(title_bar(s.tile(2)), 0.6);
    s.grab(2);
    s.point(s.tile(1).center(), 1.0);
    s.wait(0.7);
    assert!(s.drag.as_ref().unwrap().preview.as_ref().unwrap().swap);
    s.release();
    s.wait(0.8);
    // Onto the edge of one: it goes beside it.
    s.point(title_bar(s.tile(3)), 0.6);
    s.grab(3);
    let below = Point::new(s.tile(2).center().x, s.tile(2).bottom - 24);
    s.point(below, 1.0);
    s.wait(0.8);
    assert!(!s.drag.as_ref().unwrap().preview.as_ref().unwrap().swap);
    s.release();
    s.wait(0.8);
    // With Shift: the whole column comes along.
    s.point(title_bar(s.tile(2)), 0.6);
    s.shift(true);
    s.wait(0.2);
    s.grab(2);
    s.point(s.tile(1).center(), 1.0);
    s.wait(0.8);
    assert!(!s.drag.as_ref().unwrap().preview.as_ref().unwrap().carried.is_empty());
    s.release();
    s.shift(false);
    s.wait(0.8);
    // The line between two tiles.
    s.point(seam, 0.5);
    s.grab_seam(2);
    s.point(up, 0.8);
    s.wait(0.2);
    s.release();
    s.settle();
    s.finish();
}
