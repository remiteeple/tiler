//! Keeps the windows of one display tiled.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crate::flex::Grow;
use crate::geom::{Point, Rect};
use crate::grid::Grid;
use crate::settings::{Does, Matchers, Settings};
use crate::tree::{Direction, WindowId, NodeId, Orientation, Tree};
use crate::platform::{window as win, Display, WinState};
use crate::layout::{self, Area};
use crate::keys::Grip;
use crate::workspace::{DesktopId, Error, Preview, TilingError, TilingWorkspace};
use crate::world::{Event, World};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Interaction {
    None,
    Starting,
    Moving,
    Resizing,
}

/// Where a window was before it got minimised or maximised.
struct SavedLocation {
    parent: NodeId,
    index: usize,
    rect: Rect,
}

pub struct Service {
    pub display: Display,
    backend: TilingWorkspace,
    /// Every window we know about, tiled or not.
    window_set: HashSet<WindowId>,
    /// Windows the user (or a failed placement) took out of the tiling.
    floating: HashSet<WindowId>,
    /// Windows a rule never tiles, unless the user tiled them by hand.
    ignored: HashSet<WindowId>,
    /// What the first rule that matches each window says of it, as the rules were when it came or they last changed.
    ruled: HashMap<WindowId, Does>,
    /// Windows the user is dragging; these are left alone.
    ignore_reposition: HashSet<WindowId>,
    saved_locations: HashMap<WindowId, SavedLocation>,
    pub active: bool,
    pub dirty: bool,
    interaction: Interaction,
    auto_split_count: usize,
    delay_reposition: bool,
    auto_float_new_windows: bool,
    float_games: bool,
    animate: bool,
    show_focus: bool,
    window_padding: i32,
    /// The name of the layout new windows are placed by.
    layout: String,
    rules: Matchers,
    /// The grids a display can be split up into, which `next_grid` goes through.
    grids: Vec<Grid>,
    /// Windows that appeared since the last layout; these are placed without animation.
    new_windows: HashSet<WindowId>,
    /// Where the window being dragged would land.
    pub preview: Option<Rect>,
    /// All of what that drop would do, while there is one: who lands there, what comes along, and where
    /// the windows it displaces go.
    pub shown: Preview,
    /// New windows are tiled beside a tiled window of the same program.
    group_similar: bool,
    last_placement_failed: Option<Instant>,
    last_position_changed: Option<Instant>,
    /// A move of the dragged window that came too soon after the last, and the position it started from.
    behind: Option<(WindowId, Rect)>,
    /// The tiled window whose seams the user holds, which edges of its tile they are (see `keys::Grip`),
    /// its desktop's tree as it was then (for Esc), and the last cursor position applied.
    seam: Option<(WindowId, Point, Tree, Point)>,
    /// Where the cursor and the window were when the user grabbed it.
    grab: Option<(Point, Rect)>,
    /// The cursor has been away from the screen edges during this drag (see `edge_area`).
    edge_armed: bool,
    /// A resize drag hit a limit of the layout: the cursor is confined to this.
    clip: Option<Rect>,
    /// Where the cursor last was with the drop preview that is shown, if that is a place among the
    /// tiles, and whether Shift was down. The preview holds until the cursor is clear of there (see
    /// `holds`), and that is the drop: what is dropped lands where the preview is.
    aimed_at: Option<(Point, bool)>,
    /// Since when the drop preview has been what it is.
    aimed_since: Option<Instant>,
}

/// No confinement yet.
const EVERYWHERE: Rect = Rect::new(-(1 << 20), -(1 << 20), 1 << 20, 1 << 20);

/// Narrows `clip` so that the cursor (at `cursor` when the window was at `grabbed`) cannot drag the window's
/// edges beyond where the layout stops; `past` is how far they are beyond that in `new`.
fn clip_at_limit(mut clip: Rect, cursor: Point, grabbed: Rect, new: Rect, past: Point) -> Rect {
    // Only one edge per axis moves in a resize, so the sum is that edge's travel.
    let x = cursor.x + (new.left - grabbed.left) + (new.right - grabbed.right) - past.x;
    let y = cursor.y + (new.top - grabbed.top) + (new.bottom - grabbed.bottom) - past.y;
    match past.x.signum() {
        1 => clip.right = x + 1,
        -1 => clip.left = x,
        _ => {}
    }
    match past.y.signum() {
        1 => clip.bottom = y + 1,
        -1 => clip.top = y,
        _ => {}
    }
    clip
}

/// How far (pixels, before scaling) the cursor goes past where a drop preview last held true before
/// another place among the tiles is taken up instead.
const STEADY: i32 = 14;
/// How long a drop preview stays as it is before the windows it displaces are outlined too: only
/// the place itself follows the cursor, and what comes of it is shown where the cursor rests.
const SETTLED: Duration = Duration::from_millis(150);

/// Whether the preview that is `shown`, taken up with the cursor at `from`, holds against a `new`
/// one. On the line between two places a hand that trembles would otherwise flip between them.
fn holds(shown: Option<Rect>, new: Option<Rect>, from: Option<Point>, cursor: Point, reach: i32) -> bool {
    shown.is_some() && new.is_some() && shown != new && from.is_some_and(|from| (cursor.x - from.x).abs().max((cursor.y - from.y).abs()) < reach)
}

fn within(last: Option<Instant>, duration: Duration) -> bool {
    last.is_some_and(|t| t.elapsed() <= duration)
}

fn reason(e: Error) -> Option<TilingError> {
    match e {
        Error::Tiling(r) => Some(r),
        Error::NoPlacement => Some(TilingError::NoValidPlacementExists),
        // The windows' sizes cannot all be had there.
        Error::Unsatisfiable => Some(TilingError::TargetCannotFit),
        Error::AlreadyRegistered | Error::InvalidWindow | Error::Argument => None,
    }
}

impl Service {
    pub fn new(w: &mut World, display: Display, settings: &Settings) -> Self {
        let mut s = Service {
            display,
            backend: TilingWorkspace::new(win::min_size),
            window_set: HashSet::new(),
            floating: HashSet::new(),
            ignored: HashSet::new(),
            ruled: HashMap::new(),
            ignore_reposition: HashSet::new(),
            saved_locations: HashMap::new(),
            active: false,
            dirty: true,
            interaction: Interaction::None,
            auto_split_count: 100,
            delay_reposition: false,
            auto_float_new_windows: false,
            float_games: false,
            animate: false,
            show_focus: false,
            window_padding: 0,
            layout: String::new(),
            rules: Matchers::new(&[]),
            grids: Vec::new(),
            new_windows: HashSet::new(),
            preview: None,
            shown: Preview::default(),
            group_similar: false,
            last_placement_failed: None,
            last_position_changed: None,
            behind: None,
            seam: None,
            edge_armed: false,
            grab: None,
            clip: None,
            aimed_at: None,
            aimed_since: None,
        };
        crate::info!("Managing display {} (bounds {:?}, scale {})", s.display.name, s.display.bounds, s.display.scaling);
        s.apply_settings(w, settings);
        // Adopt the existing windows back to front, so that the top one ends up focused.
        let existing: Vec<WindowId> = win::top_level_windows().into_iter().rev().filter(|h| w.windows.contains_key(h)).collect();
        for hwnd in existing {
            s.window_added(w, hwnd, true);
            if s.backend.has_window(hwnd) {
                s.backend.set_focus_window(hwnd);
                s.update_tree(w, w.vd.current);
            }
        }
        // That decided the shape of the layout. Which window sits in which tile is decided by where
        // the windows are: each goes to the tile nearest to it, so that starting to tile jostles as
        // little as possible.
        let grouped = s.group_similar;
        for desktop in s.backend.desktops() {
            s.update_tree(w, desktop);
            s.backend.settle_near(desktop, &|hwnd| w.position(hwnd), &|a, b| grouped && !win::process_name(a).is_empty() && win::process_name(a) == win::process_name(b));
        }
        s
    }

    pub fn apply_settings(&mut self, w: &mut World, settings: &Settings) {
        self.auto_split_count = settings.auto_split_count.max(1) as usize;
        self.animate = settings.animate_window_movement;
        self.show_focus = settings.show_focus;
        self.layout = settings.layout.clone();
        self.reload_layout();
        self.grids = settings.grids.clone();
        let grid = settings.grid_for(&self.display.id);
        if grid != self.backend.grid {
            // Split up another way: every desktop is, and its windows are put in afresh.
            self.backend.grid = grid;
            for desktop in self.backend.desktops() {
                self.backend.set_grid(desktop, grid, self.auto_split_count);
            }
        }
        self.delay_reposition = settings.delay_reposition;
        // Re-tiling during the drag would move the drop zones under the cursor.
        self.backend.drop_zones = settings.delay_reposition;
        self.auto_float_new_windows = settings.auto_float_new_windows;
        let games_changed = std::mem::replace(&mut self.float_games, settings.float_games) != settings.float_games;
        // The windows that are open change sides at once where what a rule says of them changed, and
        // the games that no rule is about with the setting about games.
        self.rules = Matchers::new(&settings.window_rules);
        for hwnd in self.window_set.iter().copied().collect::<Vec<_>>() {
            let does = self.rule_for(hwnd);
            if does != self.ruled.get(&hwnd).copied() || games_changed && does.is_none() && win::is_game(hwnd) {
                self.follow_rule(hwnd, does, false);
            }
        }
        self.group_similar = settings.group_similar_windows;
        self.backend.scale = self.display.scaling;
        // Like windows the system has snapped, tiles meet edge to edge, and meet the edges of the display.
        self.window_padding = if settings.native_snap { 0 } else { settings.window_padding };
        self.restyle_groups();
        self.refresh(w);
    }

    /// The area the cursor asks for by being pushed against an edge of this display, as far as it
    /// goes: a title bar carried along the top of the screen is near that edge all the way, and is
    /// not thrown at it. Nor is a drag that begins at an edge: an edge counts once the cursor has
    /// been away from the edges.
    fn edge_area(&mut self, cursor: Point) -> Option<Area> {
        let area = Area::at_edge(cursor, self.display.bounds, self.display.work_area, (4.0 * self.display.scaling) as i32);
        self.edge_armed |= area.is_none();
        area.filter(|_| self.edge_armed)
    }

    /// What the first rule that matches the window says of it.
    fn rule_for(&self, hwnd: WindowId) -> Option<Does> {
        self.rules.first(&win::process_name(hwnd), &win::class_name(hwnd))
    }

    /// Puts a window where what a rule says of it puts it, or else what tiler takes it to be: out of the
    /// tiling, floating, or tiled. A dialog or a tool window of another window is left where its program
    /// puts it, and so is a game; like any floating window it can still be tiled by hand.
    fn follow_rule(&mut self, hwnd: WindowId, does: Option<Does>, new: bool) {
        match does {
            Some(does) => _ = self.ruled.insert(hwnd, does),
            None => _ = self.ruled.remove(&hwnd),
        }
        if does == Some(Does::NeverTile) {
            self.ignored.insert(hwnd);
        } else {
            self.ignored.remove(&hwnd);
        }
        let floats = match does {
            Some(Does::OpenFloating) => true,
            Some(Does::AlwaysTile) => false,
            _ => self.auto_float_new_windows && new || win::is_dialog(hwnd) || self.float_games && win::is_game(hwnd),
        };
        if floats {
            self.floating.insert(hwnd);
        } else {
            self.floating.remove(&hwnd);
        }
    }

    /// The gap between windows, in pixels.
    fn group_spacing(&self) -> i32 {
        (self.window_padding as f64 * self.display.scaling) as i32
    }

    fn style_parent(&mut self, node: NodeId) {
        let spacing = self.group_spacing();
        let Some(tree) = self.backend.tree_of(node) else { return };
        if let Some(parent) = tree.parent(node) {
            tree.node_mut(parent).spacing = spacing;
        }
    }

    /// The display changed size, scaling or work area.
    pub fn set_display(&mut self, display: Display) {
        self.display = display;
        self.backend.scale = self.display.scaling;
        self.backend.layout = self.backend.rules.hints(self.display.work_area, self.display.scaling);
        self.restyle_groups();
    }

    /// Reads the rules of the layout again: it was chosen, or its file was edited.
    pub fn reload_layout(&mut self) {
        let (rules, problem) = layout::load(&self.layout);
        if let Some(problem) = problem {
            crate::info!("{problem}");
        }
        self.backend.rules = rules;
        self.backend.layout = self.backend.rules.hints(self.display.work_area, self.display.scaling);
    }

    /// Re-applies spacing to every group, after a settings or DPI change.
    fn restyle_groups(&mut self) {
        let spacing = self.group_spacing();
        for tree in self.backend.trees_mut() {
            for node in tree.nodes(tree.root) {
                if tree.is_split(node) {
                    tree.node_mut(node).spacing = spacing;
                }
            }
        }
        self.invalidate();
    }

    pub fn invalidate(&mut self) {
        if self.active {
            self.dirty = true;
        }
    }

    pub fn start(&mut self) {
        self.active = true;
        self.invalidate();
    }

    /// The windows in the tiles, on every desktop; none while tiling is paused.
    pub fn tiled(&self) -> Vec<WindowId> {
        let trees = self.backend.desktops().into_iter().filter(|_| self.active).filter_map(|desktop| self.backend.tree(desktop));
        trees.flat_map(|tree| tree.windows(tree.root).into_iter().filter_map(move |node| tree.hwnd(node))).collect()
    }

    /// Stops tiling and puts the windows back where they were before they were tiled.
    pub fn stop(&mut self, w: &mut World) {
        self.active = false;
        if let Some(hwnd) = self.seam.as_ref().map(|s| s.0) {
            self.end_interaction(hwnd);
        }
        for desktop in self.backend.desktops() {
            let Some(tree) = self.backend.tree(desktop) else { continue };
            for hwnd in tree.windows(tree.root).into_iter().filter_map(|n| tree.hwnd(n)) {
                if let Some(original) = self.backend.original_position(hwnd) {
                    w.set_position(hwnd, original, false);
                }
            }
        }
    }

    // ---- window bookkeeping ----

    fn can_manage(&self, w: &World, hwnd: WindowId) -> bool {
        !self.floating.contains(&hwnd) && !self.ignored.contains(&hwnd) && self.tileable(w, hwnd)
    }

    /// Whether the window could be tiled at all, whatever the user and the rules have said about it; but
    /// one that a rule always tiles is tiled without a sizing border too, centred in its tile.
    fn tileable(&self, w: &World, hwnd: WindowId) -> bool {
        let Some(window) = w.windows.get(&hwnd) else { return false };
        let on_this_display = || {
            let center = window.position.center();
            self.display.bounds.contains(center) || !w.displays.iter().any(|d| d.name != self.display.name && d.bounds.contains(center))
        };
        !window.topmost
            && on_this_display()
            && (win::can_resize(hwnd) || self.ruled.get(&hwnd) == Some(&Does::AlwaysTile))
            && win::can_move(hwnd)
            && !w.vd.is_pinned(hwnd)
    }

    fn ensure_desktop(&mut self, desktop: DesktopId) {
        if self.backend.tree(desktop).is_none() {
            let _ = self.backend.register_desktop(desktop, self.display.work_area, self.backend.layout.orientation);
            // Styled from the start: the groups that are made in it (the columns of a grid) take after it.
            let spacing = self.group_spacing();
            if let Some(tree) = self.backend.tree_mut(desktop) {
                tree.node_mut(tree.root).spacing = spacing;
            }
        }
    }

    /// Adds the window to the tree of its desktop, next to that desktop's focused window.
    fn register(&mut self, w: &World, hwnd: WindowId) -> Result<NodeId, Error> {
        let desktop = w.vd.window_desktop(hwnd).ok_or(Error::InvalidWindow)?;
        self.register_on(w, hwnd, desktop, &win::process_name)
    }

    /// As `register`, on `desktop`; which windows are of one program, `program` tells.
    fn register_on(&mut self, w: &World, hwnd: WindowId, desktop: DesktopId, program: &dyn Fn(WindowId) -> String) -> Result<NodeId, Error> {
        self.ensure_desktop(desktop);
        // With a window of the same program if that is wanted, the first of them that has room for it;
        // otherwise where the layout policy says.
        // An empty cell of the grid first, and where the user asked for the next window: a window that
        // could go there does not go and share another window's tile.
        let decided = self.backend.wishes(desktop) || self.backend.tree(desktop).is_some_and(|tree| tree.nodes(tree.root).into_iter().any(|n| tree.is_empty_cell(n)));
        let app = Some(program(hwnd)).filter(|app| self.group_similar && !app.is_empty() && !decided);
        let alike: Vec<NodeId> = app.zip(self.backend.tree(desktop)).map_or(Vec::new(), |(app, tree)| {
            tree.windows(tree.root).into_iter().filter(|&n| tree.hwnd(n).is_some_and(|other| other != hwnd && program(other) == app)).collect()
        });
        let grouped = alike.into_iter().find_map(|like| self.backend.register_window_with(hwnd, like, w.position(hwnd)).ok());
        let node = match grouped {
            Some(node) => node,
            None => self.backend.register_window(hwnd, Some(desktop), w.position(hwnd), self.auto_split_count)?,
        };
        crate::info!("Tiling window {hwnd:08x} ({})", program(hwnd));
        self.style_parent(node);
        Ok(node)
    }

    /// Not `for_good` when the window was only minimised or maximised.
    fn unregister(&mut self, hwnd: WindowId, for_good: bool) {
        if self.backend.unregister_window(hwnd, for_good).is_ok() {
            crate::info!("No longer tiling window {hwnd:08x}");
            self.invalidate();
        }
    }

    /// Reconciles the tree with what the window currently is; returns whether the tree changed.
    fn detect_changes(&mut self, w: &mut World, hwnd: WindowId) -> bool {
        if w.state(hwnd) == WinState::Restored && self.can_manage(w, hwnd) {
            if !self.backend.has_window(hwnd) {
                match self.register(w, hwnd) {
                    Ok(_) => {
                        self.invalidate();
                        return true;
                    }
                    Err(Error::NoPlacement) => self.placement_failed(w, TilingError::NoValidPlacementExists, Some(hwnd)),
                    Err(_) => {}
                }
            }
        } else if self.backend.has_window(hwnd) {
            // Minimised or maximised it is expected back; anything else has taken it out for good.
            self.unregister(hwnd, w.state(hwnd) == WinState::Restored);
            return true;
        }
        false
    }

    /// Whether `hwnd` is currently tiled in this display's workspace.
    pub fn has_window(&self, hwnd: WindowId) -> bool {
        self.backend.has_window(hwnd)
    }

    /// Whether a drop preview on this display has displaced windows waiting for the 150 ms settle delay.
    pub fn has_pending_affected(&self, all: bool) -> bool {
        all && self.preview.is_some() && !self.shown.swap && !self.shown.others.is_empty() && self.aimed_since.is_some_and(|since| since.elapsed() < SETTLED)
    }

    /// Whether the ongoing drag was cancelled (Esc returned the window to its grabbed position).
    pub fn is_called_off(&self, w: &World, hwnd: WindowId) -> bool {
        self.grab.is_some_and(|(_, grabbed)| w.position(hwnd) == grabbed)
    }

    /// Whether this active display can accept a tiled window dragged in from another display.
    pub fn can_accept_drag(&self, w: &World, hwnd: WindowId) -> bool {
        self.active
            && !self.backend.has_window(hwnd)
            && !self.floating.contains(&hwnd)
            && !self.ignored.contains(&hwnd)
            && w.state(hwnd) == WinState::Restored
            && (win::can_resize(hwnd) || self.ruled.get(&hwnd) == Some(&Does::AlwaysTile))
            && win::can_move(hwnd)
            && !w.vd.is_pinned(hwnd)
    }

    /// Releases a tiled window that was dragged onto another display, returning its pre-tiling rect.
    pub fn release_to_other_display(&mut self, hwnd: WindowId) -> Option<Rect> {
        self.end_interaction(hwnd);
        let original = self.backend.original_position(hwnd);
        self.unregister(hwnd, true);
        self.invalidate();
        original
    }

    /// Clears drag state on displays that did not receive the drop.
    pub fn end_drag(&mut self, hwnd: WindowId) {
        self.end_interaction(hwnd);
    }

    /// Accepts a tiled window dropped from another display at `cursor`, matching its preview placement.
    pub fn accept_from_other_display(&mut self, w: &mut World, hwnd: WindowId, cursor: Point, original: Option<Rect>) {
        let (at, _) = self.aimed_at.unwrap_or((cursor, false));
        self.end_interaction(hwnd);
        if !self.active {
            return;
        }
        self.window_set.insert(hwnd);
        match self.edge_area(cursor) {
            Some(Area::Full) => w.set_state(hwnd, WinState::Maximized),
            Some(area) => self.snap(w, hwnd, area, false),
            None => {
                let has_tiles = self.backend.tree(w.vd.current).is_some_and(|t| !t.windows(t.root).is_empty());
                if has_tiles && self.delay_reposition {
                    self.join(w, hwnd, at);
                }
                if !self.backend.has_window(hwnd) {
                    self.floating.remove(&hwnd);
                    self.ignored.remove(&hwnd);
                    match self.register(w, hwnd) {
                        Ok(_) => self.backend.set_focus_window(hwnd),
                        Err(Error::NoPlacement) => self.placement_failed(w, TilingError::NoValidPlacementExists, Some(hwnd)),
                        Err(_) => {}
                    }
                }
            }
        }
        if let Some(orig) = original.filter(|_| self.backend.has_window(hwnd)) {
            self.backend.set_original_position(hwnd, orig);
        }
        self.invalidate();
    }

    fn placement_failed(&mut self, w: &mut World, reason: TilingError, source: Option<WindowId>) {
        crate::info!("Tiling failed: {} (window {source:x?})", reason.text());
        if let (TilingError::NoValidPlacementExists, Some(hwnd)) = (reason, source) {
            self.floating.insert(hwnd);
            if self.active {
                self.window_floated(w, hwnd);
            }
        }
        if self.active {
            w.failures.push(reason);
        }
    }

    /// Gives a window that left the tiling a sensible size centred inside this display's work area.
    fn window_floated(&mut self, w: &mut World, hwnd: WindowId) {
        let area = self.display.work_area;
        let original = self.backend.original_position(hwnd).unwrap_or_else(|| {
            let screen = area.size();
            let min = win::min_size(hwnd).unwrap_or_default();
            let max = win::max_size(hwnd).unwrap_or(screen);
            let pos = w.position(hwnd);
            Rect::offset_and_size(
                pos.left,
                pos.top,
                min.x.max(max.x.min(screen.x.min((screen.x + min.x) / 2))),
                min.y.max(max.y.min(screen.y.min((screen.y + min.y) / 2))),
            )
        });
        let width = original.width().min(area.width()).max(1);
        let height = original.height().min(area.height()).max(1);
        let left = (area.left + (area.width() - width) / 2).clamp(area.left, (area.right - width).max(area.left));
        let top = (area.top + (area.height() - height) / 2).clamp(area.top, (area.bottom - height).max(area.top));
        w.set_position(hwnd, Rect::offset_and_size(left, top, width, height), self.animate);
        win::force_activate(hwnd);
    }

    fn window_added(&mut self, w: &mut World, hwnd: WindowId, existed_at_startup: bool) {
        self.window_set.insert(hwnd);
        if !existed_at_startup {
            self.new_windows.insert(hwnd);
        }
        let does = self.rule_for(hwnd);
        self.follow_rule(hwnd, does, !existed_at_startup);
        if !self.active && !existed_at_startup {
            return;
        }
        if self.can_manage(w, hwnd) && w.state(hwnd) == WinState::Restored && !self.backend.has_window(hwnd) {
            match self.register(w, hwnd) {
                Ok(_) => {}
                Err(Error::NoPlacement) => self.placement_failed(w, TilingError::NoValidPlacementExists, Some(hwnd)),
                Err(_) => return,
            }
            self.invalidate();
        }
    }

    fn window_removed(&mut self, hwnd: WindowId) {
        self.saved_locations.remove(&hwnd); // closed while it was minimised
        if self.ignore_reposition.contains(&hwnd) || self.seam.as_ref().is_some_and(|s| s.0 == hwnd) {
            self.end_interaction(hwnd); // gone in the middle of a drag
        }
        self.new_windows.remove(&hwnd);
        if self.backend.has_window(hwnd) {
            self.unregister(hwnd, true);
        }
        self.backend.forget_window(hwnd);
        self.floating.remove(&hwnd);
        self.ignored.remove(&hwnd);
        self.ruled.remove(&hwnd);
        self.window_set.remove(&hwnd);
    }

    /// Picks up windows that became manageable without telling anyone. Returns whether any were found.
    pub fn discover_windows(&mut self, w: &mut World) -> bool {
        if !self.active {
            return false;
        }
        let mut any = false;
        for hwnd in self.window_set.iter().copied().collect::<Vec<_>>() {
            if !self.backend.has_window(hwnd) && w.state(hwnd) == WinState::Restored && self.can_manage(w, hwnd) {
                match self.register(w, hwnd) {
                    Ok(_) => {
                        self.invalidate();
                        any = true;
                    }
                    Err(Error::NoPlacement) => self.placement_failed(w, TilingError::NoValidPlacementExists, Some(hwnd)),
                    Err(_) => {}
                }
            }
        }
        any
    }

    pub fn refresh(&mut self, w: &mut World) {
        if !self.active {
            return;
        }
        let windows: Vec<WindowId> = self.window_set.iter().copied().collect();
        for &hwnd in &windows {
            self.detect_changes(w, hwnd);
        }
        // Windows that were moved to another virtual desktop change trees.
        let mut moved = Vec::new();
        for desktop in self.backend.desktops() {
            let Some(tree) = self.backend.tree(desktop) else { continue };
            moved.extend(tree.windows(tree.root).into_iter().filter_map(|n| tree.hwnd(n)).filter(|&h| !w.vd.has_window(desktop, h)));
        }
        for hwnd in moved {
            self.window_removed(hwnd);
            self.window_added(w, hwnd, true);
        }
        let live = w.vd.ordered();
        if !live.is_empty() {
            self.backend.drop_empty_desktops(&live);
        }
    }

    // ---- layout ----

    /// Measures and arranges a desktop's tree, floating the newest windows until everything fits.
    fn update_tree(&mut self, w: &mut World, desktop: DesktopId) {
        // Bounded: whatever goes wrong in here must not hang the window manager.
        for _ in 0..64 {
            let work_area = self.display.work_area;
            let Some(tree) = self.backend.tree_mut(desktop) else { return };
            tree.work_area = work_area;
            tree.measure(&win::min_size);
            if tree.arrange().is_ok() {
                tree.gc();
                return;
            }
            let Some(hwnd) = tree.windows(tree.root).into_iter().max().and_then(|n| tree.hwnd(n)) else { return };
            self.floating.insert(hwnd);
            self.detect_changes(w, hwnd);
            self.unregister(hwnd, true); // in case it is somehow still there
            self.placement_failed(w, TilingError::NoValidPlacementExists, Some(hwnd));
        }
    }

    /// Moves the windows of the current desktop to where the tree says they belong.
    pub fn update_layout(&mut self, w: &mut World) {
        if !self.active {
            return;
        }
        let desktop = w.vd.current;
        self.update_tree(w, desktop);
        let Some(tree) = self.backend.tree(desktop) else { return };
        // In a resize all that gives way moves at once, the window held included (see `World::set_positions`).
        let (resizing, mut batch) = (self.interaction == Interaction::Resizing, Vec::new());
        let smooth = self.animate && !resizing;
        for node in tree.windows(tree.root) {
            let Some(hwnd) = tree.hwnd(node).filter(|h| !self.ignore_reposition.contains(h)) else { continue };
            let (rect, current) = (tree.computed_rect(node), w.position(hwnd));
            let target = if win::can_resize(hwnd) {
                // The tile is the visible frame; the window rectangle includes invisible borders.
                let frame = win::frame_margins(hwnd);
                Rect::new(rect.left - frame.left, rect.top - frame.top, rect.right + frame.right, rect.bottom + frame.bottom)
            } else {
                // Centre it in its tile.
                Rect::offset_and_size(rect.left + (rect.width() - current.width()) / 2, rect.top + (rect.height() - current.height()) / 2, current.width(), current.height())
            };
            if target != current {
                crate::debug!("Relocating window {hwnd:08x} from {current:?} to {target:?}");
                match resizing {
                    true => batch.push((hwnd, target)),
                    false => w.set_position(hwnd, target, smooth && !self.new_windows.contains(&hwnd)),
                }
            }
        }
        w.set_positions(batch);
        self.new_windows.clear();
    }

    // ---- overlay ----

    /// The tiles of the current desktop as the mouse hook needs them, to know a press on a seam between
    /// two (see `keys::Grip`): takes hold within 5 scaled pixels of a tile edge or anywhere in the gap between tiles.
    pub fn grips(&self, w: &World) -> Vec<Grip> {
        let Some(tree) = self.backend.tree(w.vd.current).filter(|_| self.active) else { return Vec::new() };
        let reach = ((5.0 * self.display.scaling).round() as i32).max(self.group_spacing() / 2 + 2);
        let tiles = tree.windows(tree.root).into_iter().filter_map(|node| Some((tree.hwnd(node)?, tree.computed_rect(node))));
        tiles.map(|(hwnd, tile)| Grip { window: hwnd, tile, outer: w.position(hwnd), reach, seams: self.backend.seams(hwnd) }).collect()
    }

    /// The tile to highlight: the drop preview, or the focused window if `force`d or enabled.
    pub fn highlight(&self, w: &World, force: bool) -> Option<Rect> {
        let focus = || {
            let tree = self.backend.tree(w.vd.current)?;
            let node = self.backend.focus(w.vd.current).filter(|&n| tree.is_window(n) && tree.is_attached(n))?;
            (self.interaction == Interaction::None && w.focused == tree.hwnd(node)).then(|| tree.computed_rect(node))
        };
        self.preview.or_else(|| (self.active && (force || self.show_focus)).then(focus).flatten())
    }

    /// Shows what a drop would do, or nothing.
    fn show(&mut self, preview: Option<Preview>) {
        let rect = preview.as_ref().map(|p| p.rect);
        if rect != self.preview {
            self.aimed_since = Some(Instant::now());
        }
        (self.preview, self.shown) = (rect, preview.unwrap_or_default());
    }

    /// Shows what a drop at the cursor would do. From one place among the tiles to the next the
    /// preview holds for a few pixels (see `holds`); an edge of the screen and free space are taken
    /// at their word, as the drop takes them.
    fn aim_at(&mut self, preview: Option<Preview>, at_edge: bool, cursor: Point, shift: bool) {
        let (rect, from) = (preview.as_ref().map(|p| p.rect), self.aimed_at.filter(|aimed| aimed.1 == shift).map(|aimed| aimed.0));
        if !at_edge && holds(self.preview, rect, from, cursor, (STEADY as f64 * self.display.scaling) as i32) {
            return;
        }
        // Here is where this preview is true, others and all: the drop is made from here.
        self.aimed_at = rect.filter(|_| !at_edge).map(|_| (cursor, shift));
        self.show(preview);
    }

    /// Where the rest of the row or column carried along with the dragged window (Shift) would land,
    /// each with its window.
    pub fn carried(&self) -> &[(Rect, WindowId)] {
        if self.preview.is_some() { &self.shown.carried } else { &[] }
    }

    /// Where the drop that is being previewed would send the windows it displaces, each with the window
    /// that goes there. Both halves of a swap show at once: one alone means nothing. Otherwise they show
    /// if `all` are wanted, once the preview has stayed put for a moment: while the cursor travels,
    /// only the place itself is shown.
    pub fn affected(&self, all: bool) -> &[(Rect, WindowId)] {
        let settled = self.aimed_since.is_some_and(|since| since.elapsed() >= SETTLED);
        if self.preview.is_some() && (self.shown.swap || all && settled) { &self.shown.others } else { &[] }
    }

    /// Every tile of the current desktop, while something is being dragged.
    pub fn tiles(&self, w: &World) -> Vec<Rect> {
        let dragging = self.interaction == Interaction::Moving || self.preview.is_some();
        let Some(tree) = self.backend.tree(w.vd.current).filter(|_| self.active && dragging) else { return Vec::new() };
        tree.windows(tree.root).into_iter().map(|n| tree.computed_rect(n)).collect()
    }

    /// The commands that would currently do something, for the pop-up: while tiling is paused,
    /// none of those that work on tiles.
    pub fn available_actions(&self, w: &World) -> Vec<crate::keys::Action> {
        use crate::keys::Action::*;
        if !self.active {
            return vec![ShowDesktop, ToggleTiling, Cancel];
        }
        let mut out = vec![RetileDesktop, NextGrid];
        let focused = self.backend.focus(w.vd.current);
        let tree = self.backend.tree(w.vd.current);
        if let (Some(node), Some(tree)) = (focused, tree) {
            out.extend([OpenNextBelow, OpenNextBeside]);
            if tree.parent(node).is_some_and(|p| p != tree.root) {
                out.push(MoveOutOfGroup);
            }
        }
        if w.focused.is_some() {
            out.extend([ToggleFloating, SnapLeft, SnapRight]);
        }
        let directions = [Direction::Left, Direction::Up, Direction::Right, Direction::Down];
        let possible: Vec<Direction> = directions.into_iter().filter(|&d| self.can_move_focus(w, d)).collect();
        out.extend(possible.iter().map(|&d| MoveFocus(d)));
        out.extend(possible.iter().map(|&d| Move(d)));
        out.extend(possible.iter().map(|&d| Swap(d)));
        if self.focused_window(w).is_some() {
            out.extend([IncreaseWidth, DecreaseWidth, IncreaseHeight, DecreaseHeight]);
        }
        out.extend([ShowDesktop, ToggleTiling, Cancel]);
        out
    }

    // ---- events ----

    #[cfg(test)]
    pub fn handle(&mut self, w: &mut World, event: &Event) {
        self.handle_event(w, event, false);
    }

    pub fn handle_event(&mut self, w: &mut World, event: &Event, incoming_tiled: bool) {
        match *event {
            Event::Added(hwnd) => self.window_added(w, hwnd, false),
            Event::Removed(hwnd) => self.window_removed(hwnd),
            Event::StateChanged { hwnd, new, old } => self.state_changed(w, hwnd, new, old),
            Event::PositionChanged { hwnd, new, old, internal } => self.position_changed(w, hwnd, new, old, internal, incoming_tiled),
            Event::TopmostChanged(hwnd) => {
                if self.active {
                    self.detect_changes(w, hwnd);
                }
            }
            Event::MoveSizeStart(hwnd) => {
                if self.active {
                    self.ignore_reposition.insert(hwnd);
                    self.interaction = Interaction::Starting;
                    self.grab = Some((win::cursor(), w.position(hwnd)));
                    self.edge_armed = false;
                    self.edge_area(win::cursor()); // armed from the start, unless that is at an edge
                }
            }
            Event::MoveSizeEnd(hwnd) => self.move_size_end(w, hwnd, win::cursor()),
            Event::FocusChanged { new, old } => {
                // Not during a drag: grabbing a window often focuses it, and the drop still has to happen.
                if old.is_some() && self.grab.is_none() {
                    self.interaction = Interaction::None;
                }
                if let Some(hwnd) = new {
                    self.got_focus(w, hwnd);
                }
            }
            Event::DesktopChanged { .. } => {
                if let Some(hwnd) = self.seam.as_ref().map(|s| s.0) {
                    self.end_interaction(hwnd);
                }
                self.refresh(w);
                self.invalidate();
            }
            Event::DisplaysChanged => {}
        }
    }

    fn got_focus(&mut self, w: &mut World, hwnd: WindowId) {
        if !self.active || !self.backend.has_window(hwnd) {
            return;
        }
        self.backend.set_focus_window(hwnd);
        // Maximised windows would cover the tiles: send them to the back.
        let mut maximised: Vec<WindowId> = w
            .windows
            .iter()
            .filter(|(_, x)| x.state == WinState::Maximized && self.display.bounds.contains(x.position.center()))
            .map(|(&h, _)| h)
            .filter(|&h| w.vd.has_window(w.vd.current, h) && win::can_move(h))
            .collect();
        if !maximised.is_empty() {
            let z_order = win::top_level_windows();
            maximised.sort_by_key(|h| z_order.iter().position(|z| z == h));
            maximised.into_iter().for_each(win::send_to_back);
        }
        self.invalidate();
    }

    fn state_changed(&mut self, w: &mut World, hwnd: WindowId, new: WinState, old: WinState) {
        if !self.active {
            return;
        }
        if old == WinState::Restored {
            // Minimised or maximised: remember its place and take it out of the tree.
            if let Some((_, node)) = self.backend.find_window(hwnd) {
                if let Some(tree) = self.backend.tree_of(node) {
                    if let Some(parent) = tree.parent(node) {
                        let location = SavedLocation { parent, index: tree.index_of(parent, node), rect: tree.computed_rect(node) };
                        self.saved_locations.insert(hwnd, location);
                    }
                }
                self.unregister(hwnd, false);
            }
            self.detect_changes(w, hwnd);
        } else if new == WinState::Restored {
            if !self.can_manage(w, hwnd) {
                return;
            }
            self.register_and_restore_location(w, hwnd);
        } else {
            self.detect_changes(w, hwnd);
        }
        if w.focused == Some(hwnd) {
            // Updates focus when a maximised window is restored.
            self.got_focus(w, hwnd);
        }
    }

    /// Puts a restored window back into the group (and at the size) it had before.
    fn register_and_restore_location(&mut self, w: &mut World, hwnd: WindowId) {
        let saved = self.saved_locations.remove(&hwnd).filter(|s| self.backend.tree_of(s.parent).is_some_and(|t| t.is_attached(s.parent)));
        let mut result = Err(Error::NoPlacement);
        if let Some(saved) = &saved {
            // Already tiled again (the poll saw it first): it stays where it was put.
            result = self.backend.register_window_in(hwnd, saved.parent, w.position(hwnd));
            if let Ok(node) = result {
                self.style_parent(node);
                let current = w.vd.current;
                if let Some(tree) = self.backend.tree_of(saved.parent) {
                    tree.detach(saved.parent, node);
                    tree.attach_at(saved.parent, saved.index, node);
                }
                // Arrange first, so that there is a size to restore.
                if let Some(tree) = self.backend.tree_mut(current) {
                    tree.measure(&win::min_size);
                    let _ = tree.arrange();
                }
                if let Some(tree) = self.backend.tree_of(saved.parent) {
                    let horizontal = tree.can_resize_in(saved.parent, Orientation::Horizontal);
                    // The saved rectangle is the window's; its share of the group includes the gap.
                    let length = tree.node(saved.parent).spacing + if horizontal { saved.rect.width() } else { saved.rect.height() };
                    tree.resize_to(saved.parent, node, length as f64, Grow::Both);
                }
            }
        }
        if matches!(result, Err(Error::NoPlacement)) {
            result = self.register(w, hwnd);
        }
        if matches!(result, Err(Error::NoPlacement)) {
            self.placement_failed(w, TilingError::NoValidPlacementExists, Some(hwnd));
        }
        self.detect_changes(w, hwnd);
    }

    /// Drops the dragged window at `at`, or the `whole` row or column it is in (Shift).
    fn do_window_move(&mut self, hwnd: WindowId, at: Point, whole: bool) -> Result<(), Error> {
        if self.backend.has_window(hwnd) {
            self.backend.move_window(hwnd, at, whole)?;
            self.backend.set_focus_window(hwnd);
            if let Some((_, node)) = self.backend.find_window(hwnd) {
                self.style_parent(node); // the drop may have created a group
            }
        }
        Ok(())
    }

    /// A drag is over, or its window is gone: nothing of it may linger, least of all the cursor clip.
    fn end_interaction(&mut self, hwnd: WindowId) {
        self.ignore_reposition.remove(&hwnd);
        (self.interaction, self.preview, self.grab, self.aimed_at, self.behind, self.seam) = (Interaction::None, None, None, None, None, None);
        if self.clip.take().is_some() {
            win::clip_cursor(None);
        }
    }

    fn move_size_end(&mut self, w: &mut World, hwnd: WindowId, cursor: Point) {
        // The last move first, if it was held back: the drag ends where the window is, Esc or not.
        self.catch_up(w);
        // Called off (Esc): the system has put the window back where it was grabbed, and nothing is dropped.
        let called_off = self.grab.is_some_and(|(_, grabbed)| w.position(hwnd) == grabbed);
        let moved = self.interaction == Interaction::Moving && !called_off;
        // Where the preview that was shown was taken up, and with Shift or not: the drop is that, so that the two agree.
        let (at, whole) = self.aimed_at.unwrap_or_else(|| (cursor, win::is_shift_down()));
        self.end_interaction(hwnd);
        if !self.active {
            return;
        }
        match self.edge_area(cursor).filter(|_| moved && self.window_set.contains(&hwnd)) {
            // The top edge maximises, as it always did.
            Some(Area::Full) => w.set_state(hwnd, WinState::Maximized),
            Some(area) => self.snap(w, hwnd, area, win::is_shift_down()),
            None if moved && !self.backend.has_window(hwnd) => {
                if whole && self.joinable(w, hwnd) {
                    self.join(w, hwnd, at);
                }
            }
            None if moved && self.delay_reposition => {
                if !self.display.bounds.contains(cursor) {
                    // Dropped on an untiled monitor (multi-monitor off): let it leave this display cleanly.
                    self.detect_changes(w, hwnd);
                } else if let Some(reason) = self.do_window_move(hwnd, at, whole).err().and_then(reason) {
                    self.placement_failed(w, reason, Some(hwnd));
                }
            }
            None if moved && self.backend.has_window(hwnd) && !self.display.bounds.contains(cursor) => {
                self.detect_changes(w, hwnd);
            }
            None => {}
        }
        self.invalidate();
    }

    /// Thrown at a screen edge: the window, or the `whole` row or column it is in, is tiled on that
    /// side, whether it was tiled before or not.
    fn snap(&mut self, w: &mut World, hwnd: WindowId, area: Area, whole: bool) {
        self.floating.remove(&hwnd);
        self.ignored.remove(&hwnd);
        if !self.backend.has_window(hwnd) {
            self.detect_changes(w, hwnd);
        }
        if self.backend.has_window(hwnd) {
            match self.backend.snap_window(hwnd, area, whole) {
                Ok(()) => {
                    self.backend.set_focus_window(hwnd);
                    self.restyle_groups();
                }
                Err(e) => {
                    if let Some(reason) = reason(e) {
                        self.placement_failed(w, reason, Some(hwnd));
                    }
                }
            }
        }
    }

    /// Splits the current desktop up the next way there is; after the last, not at all. Returns
    /// what that way is called.
    pub fn next_grid(&mut self, w: &mut World) -> String {
        let desktop = w.vd.current;
        self.ensure_desktop(desktop);
        let now = self.backend.tree(desktop).and_then(|tree| tree.grid);
        let next = match now.map(|now| self.grids.iter().position(|grid| *grid == now)) {
            None => self.grids.first(),
            Some(at) => at.and_then(|at| self.grids.get(at + 1)),
        };
        let next = next.copied();
        self.backend.set_grid(desktop, next, self.auto_split_count);
        self.refresh(w);
        self.invalidate();
        let area = self.display.work_area;
        next.map_or("No grid".to_string(), |grid| grid.label(area.width() < area.height()))
    }

    /// "Re-tile": looks at every window again. A desktop that is split up is split up afresh.
    pub fn retile(&mut self, w: &mut World) {
        if let Some(grid) = self.backend.tree(w.vd.current).and_then(|tree| tree.grid) {
            self.backend.set_grid(w.vd.current, Some(grid), self.auto_split_count);
        }
        self.refresh(w);
        self.invalidate();
    }

    fn position_changed(&mut self, w: &mut World, hwnd: WindowId, new: Rect, old: Rect, internal: bool, incoming_tiled: bool) {
        if !self.active || within(self.last_placement_failed, Duration::from_millis(100)) {
            return;
        }
        if !self.ignore_reposition.contains(&hwnd) {
            // Tiler's own layout placement: preserve cached window min/max & margins instead of re-querying.
            if internal {
                return;
            }
            // External move: something else moved the window, perhaps the window itself because its
            // limits are no longer what we remember. Not paced: it must not take the dragged window's turn.
            win::invalidate(hwnd);
            self.detect_changes(w, hwnd);
            return;
        }
        // A drop preview costs next to nothing and has to be where the cursor is. What moves other
        // windows (a resize, or tiling while the drag goes on) is paced: a move that comes too soon
        // waits, and `catch_up` applies it at the next frame if no later one has come by then.
        let previewing = self.interaction == Interaction::Moving && (self.delay_reposition || incoming_tiled);
        let frame = Duration::from_secs_f64(0.5 / self.display.refresh_rate as f64);
        if self.interaction != Interaction::None && !previewing && within(self.last_position_changed, frame) {
            self.behind = Some((hwnd, self.behind.map_or(old, |(_, old)| old)));
            return;
        }
        self.last_position_changed = Some(Instant::now());
        // From where the first of the moves that waited started.
        let old = self.behind.take().map_or(old, |(_, old)| old);
        if self.interaction == Interaction::Starting {
            self.interaction = if old.size() == new.size() { Interaction::Moving } else { Interaction::Resizing };
        }
        // Decided once per drag: a window pushed along by a resize must not count as moved.
        let moving = match self.interaction {
            Interaction::Moving => true,
            Interaction::Resizing => false,
            _ => new.size() == old.size(),
        };
        let (cursor, shift) = (win::cursor(), win::is_shift_down());
        let on_this_display = self.display.bounds.contains(cursor);
        let edge = self.edge_area(cursor).filter(|_| moving && on_this_display);
        let tiled = self.backend.has_window(hwnd);
        // Never unregister a dragged tiled window mid-drag when the cursor crosses onto another display:
        // that preserves its original tile for Esc or dragging back, while the target display previews the drop.
        if moving && !on_this_display && (tiled || incoming_tiled) {
            self.aimed_at = None;
            self.show(None);
            return;
        }
        if moving && incoming_tiled && !tiled {
            let preview = self.aim_incoming(w, hwnd, edge, cursor);
            self.aim_at(preview, edge.is_some(), cursor, false);
            return;
        }
        if edge.is_none() && tiled && !moving {
            self.detect_changes(w, hwnd);
            if new == old {
                return;
            }
        }
        if edge.is_some() || !tiled || moving && self.delay_reposition {
            // Nothing is laid out while this goes on: the tiles hold still until the drop.
            let preview = if moving { self.aim(w, hwnd, edge, shift, cursor) } else { None };
            self.aim_at(preview, edge.is_some(), cursor, shift);
            return;
        }
        let result = if moving { self.do_window_move(hwnd, cursor, shift) } else { self.resize_dragged(w, hwnd, new) };
        match result.err().and_then(reason) {
            None => self.invalidate(),
            Some(reason) => {
                if !within(self.last_placement_failed, Duration::from_secs(1)) {
                    self.last_placement_failed = Some(Instant::now());
                    self.placement_failed(w, reason, Some(hwnd));
                }
            }
        }
    }

    /// Preview on a target display while a tiled window is dragged across from another display.
    fn aim_incoming(&self, w: &World, hwnd: WindowId, edge: Option<Area>, cursor: Point) -> Option<Preview> {
        if let Some(area) = edge {
            let (r, gap) = (area.of(self.display.work_area), if area == Area::Full { 0 } else { self.group_spacing() });
            return Some(Preview { rect: Rect::new(r.left + gap, r.top + gap, r.right - gap, r.bottom - gap), window: Some(hwnd), ..Preview::default() });
        }
        if !self.can_accept_drag(w, hwnd) {
            return None;
        }
        if let Some(preview) = self.backend.preview_join(hwnd, w.vd.current, cursor) {
            return Some(preview);
        }
        // Empty display (or no tiles yet on this desktop): preview filling the first grid cell or work area.
        if self.backend.tree(w.vd.current).is_none_or(|t| t.windows(t.root).is_empty()) {
            let area = self.display.work_area;
            let rect = self.backend.grid.and_then(|g| g.preview(area).first().map(|c| c.rect)).unwrap_or(area);
            return Some(Preview { rect, window: Some(hwnd), ..Preview::default() });
        }
        None
    }

    /// Where the window being dragged would land if it were let go at `cursor` now: with Shift, its
    /// row or column with it (a window that is not tiled is tiled there).
    fn aim(&self, w: &World, hwnd: WindowId, edge: Option<Area>, shift: bool, cursor: Point) -> Option<Preview> {
        if let Some(area) = edge {
            let tiled = Some(area).filter(|&a| a != Area::Full).and_then(|a| self.backend.preview_snap(hwnd, a, shift));
            // A window that is not tiled yet: that part of the display, less the gap around a tile.
            let (r, gap) = (area.of(self.display.work_area), if area == Area::Full { 0 } else { self.group_spacing() });
            return tiled.or(Some(Preview { rect: Rect::new(r.left + gap, r.top + gap, r.right - gap, r.bottom - gap), window: Some(hwnd), ..Preview::default() }));
        }
        if !self.backend.has_window(hwnd) {
            // Not tiled: it goes wherever it is taken, unless Shift asks for a place among the tiles.
            return if shift && self.joinable(w, hwnd) { self.backend.preview_join(hwnd, w.vd.current, cursor) } else { None };
        }
        if !self.delay_reposition {
            return None;
        }
        self.backend.preview_move(hwnd, cursor, shift)
    }

    /// Shift went down or up in the middle of a drag, and a drop means something else now: shows
    /// that at once, without waiting for the mouse to move. True if what is shown changed.
    pub fn review_drag(&mut self, w: &World, shift: bool, cursor: Point, incoming_tiled: bool) -> bool {
        let Some(&hwnd) = self.ignore_reposition.iter().next().filter(|_| self.interaction == Interaction::Moving) else { return false };
        let before = (self.preview, self.shown.clone());
        let on_this_display = self.display.bounds.contains(cursor);
        let edge = self.edge_area(cursor).filter(|_| on_this_display);
        let preview = if !on_this_display && (self.backend.has_window(hwnd) || incoming_tiled) {
            None
        } else if incoming_tiled && !self.backend.has_window(hwnd) {
            self.aim_incoming(w, hwnd, edge, cursor)
        } else {
            self.aim(w, hwnd, edge, shift, cursor)
        };
        self.show(preview);
        // Shift is meant: what it changes is shown at once, and dropped where the cursor is now.
        self.aimed_at = self.preview.filter(|_| edge.is_none()).map(|_| (cursor, shift && !incoming_tiled));
        before != (self.preview, self.shown.clone())
    }

    /// Whether the user is moving a window about right now.
    pub fn is_dragging(&self) -> bool {
        self.interaction == Interaction::Moving
    }

    /// Applies the move of the dragged window that was held back, if there is one: however the
    /// mouse stops, its last move is never lost. True if there was one.
    pub fn catch_up(&mut self, w: &mut World) -> bool {
        let Some((hwnd, old)) = self.behind.take() else { return false };
        self.last_position_changed = None;
        self.position_changed(w, hwnd, w.position(hwnd), old, false, false);
        true
    }

    /// A move waits for `catch_up`.
    pub fn is_behind(&self) -> bool {
        self.behind.is_some()
    }

    /// Whether a window that is not tiled could be, by being dropped among the tiles with Shift held.
    fn joinable(&self, w: &World, hwnd: WindowId) -> bool {
        self.delay_reposition && self.window_set.contains(&hwnd) && w.state(hwnd) == WinState::Restored && self.tileable(w, hwnd)
    }

    /// A window that was not tiled was dropped on a tile with Shift held: it is tiled there, beside
    /// that tile or in the half of it nearer the cursor. Where there is nothing to join it stays as it was.
    fn join(&mut self, w: &mut World, hwnd: WindowId, at: Point) {
        let was = (self.floating.remove(&hwnd), self.ignored.remove(&hwnd));
        self.ensure_desktop(w.vd.current);
        match self.backend.join_window(hwnd, w.vd.current, w.position(hwnd), at) {
            Ok(node) => {
                crate::info!("Tiling window {hwnd:08x} ({})", win::process_name(hwnd));
                self.backend.set_focus_window(hwnd);
                self.style_parent(node);
            }
            Err(e) => {
                if was.0 {
                    self.floating.insert(hwnd);
                }
                if was.1 {
                    self.ignored.insert(hwnd);
                }
                if let Some(reason) = reason(e).filter(|_| e != Error::NoPlacement) {
                    self.placement_failed(w, reason, None);
                }
            }
        }
    }

    /// The window a tiled window's tile asks for: the tile is the visible frame, and around it the
    /// window has invisible borders.
    fn tile_window(&self, hwnd: WindowId) -> Option<Rect> {
        let (desktop, node) = self.backend.find_window(hwnd)?;
        let (tile, frame) = (self.backend.tree(desktop)?.computed_rect(node), win::frame_margins(hwnd));
        Some(Rect::new(tile.left - frame.left, tile.top - frame.top, tile.right + frame.right, tile.bottom + frame.bottom))
    }

    /// The user is resizing a tiled window: let its neighbour follow, and stop the drag where that ends.
    fn resize_dragged(&mut self, w: &mut World, hwnd: WindowId, new: Rect) -> Result<(), Error> {
        let (Some((desktop, _)), Some(old)) = (self.backend.find_window(hwnd), self.tile_window(hwnd)) else { return Ok(()) };
        let past = self.backend.resize_window(hwnd, new, old)?;
        self.update_tree(w, desktop);
        if let Some((cursor, grabbed)) = self.grab.filter(|_| past != Point::default()) {
            let clip = clip_at_limit(self.clip.unwrap_or(EVERYWHERE), cursor, grabbed, new, past);
            win::clip_cursor(Some(clip));
            self.clip = Some(clip);
        }
        Ok(())
    }

    /// A press took hold of the seams `edges` of a tiled window's tile at `at` (see `keys::Grip`): from
    /// here on tiler moves them itself, with all that gives way, in one go (see `drag_seam`). False if
    /// the window is not tiled here.
    pub fn grab_seam(&mut self, hwnd: WindowId, edges: Point, at: Point) -> bool {
        let Some((desktop, _)) = self.backend.find_window(hwnd).filter(|_| self.active && self.interaction == Interaction::None) else { return false };
        let (Some(grabbed), Some(before)) = (self.tile_window(hwnd), self.backend.tree(desktop).cloned()) else { return false };
        (self.seam, self.grab, self.interaction) = (Some((hwnd, edges, before, at)), Some((at, grabbed)), Interaction::Resizing);
        true
    }

    /// Takes the seams that are held to the `cursor`: the window held and every one that gives way are
    /// placed in one update. True while seams are held (stationary frames skip redundant layout work).
    pub fn drag_seam(&mut self, w: &mut World, cursor: Point) -> bool {
        let (Some((hwnd, edges, _, last)), Some((at, grabbed))) = (self.seam.as_mut(), self.grab) else { return false };
        if *last == cursor {
            return true;
        }
        let (hwnd, edges) = (*hwnd, *edges);
        *last = cursor;
        let along = |edge: i32, side: i32, by: i32| if edge == side { by } else { 0 };
        let (dx, dy) = (cursor.x - at.x, cursor.y - at.y);
        let new = Rect::new(grabbed.left + along(edges.x, -1, dx), grabbed.top + along(edges.y, -1, dy), grabbed.right + along(edges.x, 1, dx), grabbed.bottom + along(edges.y, 1, dy));
        if self.resize_dragged(w, hwnd, new).is_ok() {
            self.update_layout(w);
        }
        true
    }

    /// The button came up with the cursor at `release`: the seams stay there. Or Esc (`None`): the tiles
    /// are as they were when the seams were taken hold of, unless windows came or went since.
    pub fn let_go_seam(&mut self, w: &mut World, release: Option<Point>) {
        if let Some(cursor) = release {
            self.drag_seam(w, cursor);
        }
        let Some((hwnd, _, before, _)) = self.seam.take() else { return };
        let tree = self.backend.find_window(hwnd).and_then(|(desktop, _)| self.backend.tree_mut(desktop));
        if let Some(tree) = tree.filter(|tree| release.is_none() && tree.windows(tree.root) == before.windows(before.root)) {
            *tree = before;
            self.update_layout(w);
        }
        self.end_interaction(hwnd);
        self.invalidate();
    }

    /// Which edges of its tile the seams held are, if the user holds any.
    pub fn held_seam(&self) -> Option<Point> {
        self.seam.as_ref().map(|s| s.1)
    }

    // ---- commands ----

    fn focused_node(&self, w: &World) -> Result<NodeId, TilingError> {
        self.backend.focus(w.vd.current).ok_or(TilingError::MissingTarget)
    }

    /// The focused tiled window of the current desktop.
    pub fn focused_window(&self, w: &World) -> Option<WindowId> {
        let node = self.backend.focus(w.vd.current)?;
        self.backend.tree(w.vd.current)?.hwnd(node)
    }

    /// The tiled window whose centre is nearest to `point`.
    pub fn find_closest(&self, w: &World, point: Point) -> Option<WindowId> {
        let tree = self.backend.tree(w.vd.current)?;
        let distance = |n: &NodeId| {
            let c = tree.computed_rect(*n).center();
            (c.x - point.x) as i64 * (c.x - point.x) as i64 + (c.y - point.y) as i64 * (c.y - point.y) as i64
        };
        tree.windows(tree.root).into_iter().min_by_key(distance).and_then(|n| tree.hwnd(n))
    }

    pub fn can_move_focus(&self, w: &World, direction: Direction) -> bool {
        self.backend.focus_and_adjacent_window(w.vd.current, direction).is_ok()
    }

    pub fn move_focus(&mut self, w: &mut World, direction: Direction) -> Result<(), TilingError> {
        let (_, adjacent) = self.backend.focus_and_adjacent_window(w.vd.current, direction)?;
        let hwnd = self.backend.tree(w.vd.current).and_then(|t| t.hwnd(adjacent)).ok_or(TilingError::MissingAdjacentWindow)?;
        if win::force_activate(hwnd) {
            self.backend.set_focus(adjacent);
        }
        self.invalidate();
        Ok(())
    }

    pub fn move_window(&mut self, w: &mut World, direction: Direction) -> Result<(), TilingError> {
        let (focused, adjacent) = self.backend.focus_and_adjacent_window(w.vd.current, direction)?;
        let tree = self.backend.tree_mut(w.vd.current).ok_or(TilingError::MissingTarget)?;
        let result = match (tree.parent(focused), tree.parent(adjacent)) {
            (Some(a), Some(b)) if a == b => {
                tree.move_child(a, tree.index_of(a, focused), tree.index_of(a, adjacent));
                Ok(())
            }
            _ if matches!(direction, Direction::Left | Direction::Up) => self.backend.move_after(focused, adjacent),
            _ => self.backend.move_before(focused, adjacent),
        };
        self.invalidate();
        result.map_err(|e| reason(e).unwrap_or(TilingError::MoveFailed))
    }

    pub fn swap_focus(&mut self, w: &mut World, direction: Direction) -> Result<(), TilingError> {
        let (focused, adjacent) = self.backend.focus_and_adjacent_window(w.vd.current, direction)?;
        if let Some(tree) = self.backend.tree_mut(w.vd.current) {
            tree.swap(focused, adjacent);
        }
        self.invalidate();
        Ok(())
    }

    /// Where the next window opens: beside the focused one, after it `along` that way. Nothing moves
    /// now; returns what will happen, for the user to be told.
    pub fn open_next(&mut self, w: &World, along: Orientation) -> Result<&'static str, TilingError> {
        let node = self.focused_node(w)?;
        self.backend.open_next(node, along);
        Ok(match along {
            Orientation::Horizontal => "The next window opens to the right of this one",
            Orientation::Vertical => "The next window opens below this one",
        })
    }

    pub fn move_out_of_group(&mut self, w: &mut World) -> Result<(), TilingError> {
        let node = self.focused_node(w)?;
        self.backend.move_out_of_group(node).map_err(|e| reason(e).unwrap_or(TilingError::MoveFailed))?;
        self.style_parent(node);
        self.backend.set_focus(node);
        self.invalidate();
        Ok(())
    }

    /// The focused window takes that half of the display, as one thrown at that edge does.
    pub fn snap_focused(&mut self, w: &mut World, area: Area) -> Result<(), TilingError> {
        let hwnd = w.focused.ok_or(TilingError::MissingTarget)?;
        self.snap(w, hwnd, area, false);
        Ok(())
    }

    /// Toggles floating mode for the focused window.
    pub fn float(&mut self, w: &mut World) -> Result<(), TilingError> {
        let hwnd = w.focused.ok_or(TilingError::MissingTarget)?;
        self.float_window(w, hwnd)
    }

    pub fn float_window(&mut self, w: &mut World, hwnd: WindowId) -> Result<(), TilingError> {
        // Toggling also overrides a rule that never tiles it, until what the rules say of it changes.
        let floated = !(self.floating.remove(&hwnd) | self.ignored.remove(&hwnd));
        if floated {
            self.floating.insert(hwnd);
        }
        self.detect_changes(w, hwnd);
        if floated {
            self.window_floated(w, hwnd);
        } else {
            self.backend.set_focus_window(hwnd);
        }
        Ok(())
    }

    /// Grows (or shrinks) the focused window by a fraction of the display.
    pub fn resize(&mut self, w: &mut World, orientation: Orientation, display_percentage: f64) -> Result<(), TilingError> {
        let hwnd = self.focused_window(w).ok_or(TilingError::MissingTarget)?;
        let old = w.position(hwnd);
        let area = w.displays.iter().find(|d| d.work_area.contains(old.center())).ok_or(TilingError::OffDisplay)?.work_area;
        let new = match orientation {
            Orientation::Horizontal => {
                let delta = (area.width() as f64 * display_percentage) as i32;
                Rect::new(old.left - delta / 2, old.top, old.right + delta / 2, old.bottom)
            }
            Orientation::Vertical => {
                let delta = (area.height() as f64 * display_percentage) as i32;
                Rect::new(old.left, old.top - delta / 2, old.right, old.bottom + delta / 2)
            }
        };
        let _ = self.backend.resize_window(hwnd, new, old);
        self.invalidate();
        Ok(())
    }

    /// "Show desktop": stops tiling and minimises everything, or undoes that.
    pub fn toggle_desktop(&mut self, w: &mut World) -> Result<(), TilingError> {
        let windows: Vec<WindowId> = w.current_desktop_windows().into_iter().filter(|&h| win::can_minimize(h)).collect();
        if self.active {
            self.stop(w);
            windows.into_iter().for_each(|h| w.set_state(h, WinState::Minimized));
        } else {
            windows.into_iter().for_each(|h| w.set_state(h, WinState::Restored));
            self.start();
            self.refresh(w);
        }
        Ok(())
    }
}

/// What the service works out by itself, the same on every system.
#[cfg(test)]
mod portable_tests {
    use super::*;

    /// A drop preview is not given up for another the moment the cursor crosses the line between
    /// two places: it holds until the cursor is clear of where it was taken up.
    #[test]
    fn a_drop_preview_holds_until_the_cursor_is_clear() {
        let (a, b, from) = (Some(Rect::new(0, 0, 100, 100)), Some(Rect::new(100, 0, 200, 100)), Some(Point::new(100, 50)));
        let at = |x| Point::new(x, 50);
        assert_eq!([true, true, false, false], [at(101), at(87), at(86), at(120)].map(|cursor| holds(a, b, from, cursor, 14)));
        // The same place again is no change. Free space, and a preview that was not taken up among the tiles, give way at once.
        assert!(!holds(a, a, from, at(101), 14) && !holds(a, None, from, at(101), 14) && !holds(None, b, from, at(101), 14) && !holds(a, b, None, at(101), 14));
    }

    #[test]
    fn resize_drag_stops_the_cursor_at_the_limit() {
        // Grabbed 3px inside the right edge; the window is now 150px wider, 50px more than the layout allows.
        let (grabbed, new) = (Rect::new(0, 0, 500, 500), Rect::new(0, 0, 650, 500));
        let clip = clip_at_limit(EVERYWHERE, Point::new(497, 250), grabbed, new, Point::new(50, 0));
        assert_eq!(Rect::new(EVERYWHERE.left, EVERYWHERE.top, 598, EVERYWHERE.bottom), clip);
        // The top edge went 20px too far up as well: both limits hold.
        let new = Rect::new(0, -120, 650, 500);
        let clip = clip_at_limit(clip, Point::new(497, 2), grabbed, new, Point::new(0, -20));
        assert_eq!(Rect::new(EVERYWHERE.left, -98, 598, EVERYWHERE.bottom), clip);
    }
}

/// These tile real windows of their own, which only the system they are made on has.
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    /// The test's windows take any size they are given: the system holds a window to a little more than
    /// the screen unless the window says otherwise, and the display a test runs on may be small.
    unsafe extern "system" fn any_size(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if msg == WM_GETMINMAXINFO {
            (*(lparam as *mut MINMAXINFO)).ptMaxTrackSize = POINT { x: 30_000, y: 30_000 };
            return 0;
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    fn create_window(position: Rect) -> WindowId {
        let class = win::wide("TilerTestWindow");
        unsafe {
            let mut wc: WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(any_size);
            wc.lpszClassName = class.as_ptr();
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), WS_OVERLAPPEDWINDOW, position.left, position.top, position.width(), position.height(), null_mut(), null_mut(), null_mut(), null());
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            hwnd as WindowId
        }
    }

    /// The part of the window the user sees.
    fn visible_frame(hwnd: WindowId) -> Rect {
        let (r, m) = (win::rect(hwnd).unwrap(), win::frame_margins(hwnd));
        Rect::new(r.left + m.left, r.top + m.top, r.right - m.right, r.bottom - m.bottom)
    }

    /// `cargo test -- --ignored live`: tiles three windows of its own on the real desktop.
    /// A rule never tiles any other window, and each stays where it is.
    #[test]
    #[ignore = "opens windows on the live desktop"]
    fn live_tiling_of_own_windows() {
        unsafe {
            windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            windows_sys::Win32::System::Com::CoInitializeEx(null(), 0);
        }
        let display = win::displays().into_iter().find(|d| d.primary).unwrap();
        let (left, top) = (display.work_area.left + 100, display.work_area.top + 100);
        let originals = [0, 1, 2].map(|i| Rect::offset_and_size(left + 60 * i, top + 60 * i, 500, 400));
        let windows = originals.map(create_window);

        let mut w = World::new();
        assert!(windows.iter().all(|h| w.windows.contains_key(h)), "own windows are tracked");
        // The shell assigns new windows to a virtual desktop a moment after they appear; the
        // application simply picks them up on a later poll.
        let start = Instant::now();
        while windows.iter().any(|&h| w.vd.window_desktop(h).is_none()) && start.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(20));
        }
        // Any process whose name does not start with "tiler" (the test executable is tiler-<hash>).
        let others = "^(?:[^t]|t[^i]|ti[^l]|til[^e]|tile[^r]|t?$|ti$|til$|tile$)";
        // Not grouped: the three windows are one program's, and would share a tile.
        let rules = vec![crate::settings::Rule { app: others.into(), class: String::new(), does: Does::NeverTile, on: true }];
        let settings = Settings { window_rules: rules, animate_window_movement: false, layout: "Classic".into(), group_similar_windows: false, ..Settings::default() };
        let mut service = Service::new(&mut w, display.clone(), &settings);
        let desktop = w.vd.current;
        // Before anything is moved: nothing but our own windows may be in the tree.
        let adopted = service.backend.tree(desktop).map(|t| t.windows(t.root).into_iter().filter_map(|n| t.hwnd(n)).collect::<Vec<_>>()).unwrap_or_default();
        assert!(adopted.iter().all(|h| windows.contains(h)), "foreign windows were adopted: {adopted:x?}");
        service.start();
        service.update_layout(&mut w);

        let tiles = |service: &Service| -> Vec<(WindowId, Rect)> {
            let tree = service.backend.tree(desktop).unwrap();
            tree.windows(tree.root).into_iter().map(|n| (tree.hwnd(n).unwrap(), tree.computed_rect(n))).collect()
        };
        let check = |service: &Service| {
            let tiles = tiles(service);
            assert_eq!(3, tiles.len(), "only the test windows are tiled");
            for &(hwnd, tile) in &tiles {
                assert!(windows.contains(&hwnd));
                assert_eq!(tile, visible_frame(hwnd), "the window is where its tile is");
                assert!(display.work_area.contains(Point::new(tile.left, tile.top)) && display.work_area.contains(Point::new(tile.right, tile.bottom)));
            }
            tiles
        };

        // AutoSplitCount = 2: two columns, the second one split vertically.
        let tiles = check(&service);
        println!("{tiles:?}");
        let area: i64 = tiles.iter().map(|(_, r)| r.width() as i64 * r.height() as i64).sum();
        let total = display.work_area.width() as i64 * display.work_area.height() as i64;
        assert!(area > total * 9 / 10 && area <= total, "the tiles cover the work area: {area} of {total}");

        // Animated moves arrive after the animation has run.
        let home = win::rect(windows[0]).unwrap();
        let away = Rect::offset_and_size(home.left + 300, home.top + 200, home.width(), home.height());
        w.set_position(windows[0], away, true);
        assert!(w.is_animating() && w.position(windows[0]) == away && win::rect(windows[0]) == Some(home));
        std::thread::sleep(Duration::from_millis(50));
        w.tick_animations();
        let halfway = win::rect(windows[0]).unwrap();
        assert!(home.left < halfway.left && halfway.left < away.left, "{halfway:?}");
        std::thread::sleep(Duration::from_millis(500));
        w.tick_animations();
        assert!(!w.is_animating() && win::rect(windows[0]) == Some(away));
        w.set_position(windows[0], home, false);

        // Commands re-tile.
        service.backend.set_focus_window(windows[0]);
        let before = visible_frame(windows[0]);
        service.resize(&mut w, Orientation::Horizontal, RESIZE).unwrap();
        service.update_layout(&mut w);
        check(&service);
        assert_eq!(before.width() + (display.work_area.width() as f64 * RESIZE) as i32 / 2 * 2, visible_frame(windows[0]).width());

        service.swap_focus(&mut w, Direction::Right).unwrap();
        service.update_layout(&mut w);
        check(&service);

        // Where the next window is to open is only said: nothing moves.
        let before = visible_frame(windows[0]);
        service.open_next(&w, Orientation::Vertical).unwrap();
        service.update_layout(&mut w);
        check(&service);
        assert_eq!(before, visible_frame(windows[0]));

        // Floating takes a window out; the others fill the gap.
        w.focused = Some(windows[2]);
        service.floating.clear();
        service.floating.extend(w.windows.keys().filter(|h| !windows.contains(h)));
        service.float(&mut w).unwrap();
        service.update_layout(&mut w);
        assert_eq!(2, tiles_len(&service, desktop));

        // Split up into three columns, the two windows that are tiled have half of the display each:
        // the third column, empty, takes no room. The key for the next way there is gives the focused
        // window the wide middle of it, two thirds of what the two have.
        service.apply_settings(&mut w, &Settings { grid: 1, ..settings.clone() });
        service.update_layout(&mut w);
        let (half, tree) = (display.work_area.width() / 2, service.backend.tree(desktop).unwrap());
        assert!(tree.nodes(tree.root).into_iter().any(|node| tree.is_empty_cell(node)), "a cell is empty");
        for hwnd in &windows[..2] {
            assert!((visible_frame(*hwnd).width() - half).abs() < 40, "{:?} is not half of {:?}", visible_frame(*hwnd), display.work_area);
        }
        assert_eq!("3 columns, wide center", service.next_grid(&mut w));
        service.update_layout(&mut w);
        let widest = windows[..2].iter().map(|hwnd| visible_frame(*hwnd).width()).max().unwrap();
        assert!((widest - display.work_area.width() * 2 / 3).abs() < 40, "{widest} is not two thirds of {:?}", display.work_area);
        assert_eq!(2, tiles_len(&service, desktop));

        // Stopping puts the remaining windows back where they were.
        service.stop(&mut w);
        for (hwnd, original) in windows.iter().zip(originals).take(2) {
            assert_eq!(original, win::rect(*hwnd).unwrap());
        }
        for hwnd in windows {
            unsafe { DestroyWindow(hwnd as _) };
        }
    }

    // What the live tests that run tiler itself share.
    use std::path::PathBuf;
    use std::process::{Child, Command};

    // Answers what the system and tiler (from its own process) ask of the test's windows.
    fn pump() {
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    fn wait(done: &dyn Fn() -> bool, ms: u64) -> bool {
        let start = Instant::now();
        while !done() && start.elapsed() < Duration::from_millis(ms) {
            pump();
            std::thread::sleep(Duration::from_millis(15));
        }
        done()
    }
    // Asked, its message loop is told to end, as the system would; ended by force if not asked, or if it does not.
    fn end(tiler: &mut Child, ask: bool) -> String {
        use windows_sys::Win32::UI::Shell::{Shell_NotifyIconW, NIM_DELETE, NOTIFYICONDATAW};
        if let Ok(Some(status)) = tiler.try_wait() {
            return format!("had ended by itself ({status})");
        }
        let class = win::wide("TilerMessageWindow");
        let (hwnd, mut pid) = (unsafe { FindWindowW(class.as_ptr(), null()) }, 0);
        let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if ask && pid == tiler.id() && unsafe { PostThreadMessageW(thread, WM_QUIT, 0, 0) } != 0 {
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(5) {
                if let Ok(Some(status)) = tiler.try_wait() {
                    return format!("quit ({status})");
                }
                pump(); // it puts the test's windows back as it goes
                std::thread::sleep(Duration::from_millis(15));
            }
        }
        let _ = tiler.kill();
        let _ = tiler.wait();
        // Ended, it could not take its icon out of the notification area.
        if pid == tiler.id() {
            let mut icon: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
            (icon.cbSize, icon.hWnd, icon.uID) = (size_of::<NOTIFYICONDATAW>() as u32, hwnd, 1);
            unsafe { Shell_NotifyIconW(NIM_DELETE, &icon) };
        }
        "ended by force".into()
    }
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    struct Tiler(Child);
    impl Drop for Tiler {
        fn drop(&mut self) {
            if !matches!(self.0.try_wait(), Ok(Some(_))) {
                println!("tiler {}", end(&mut self.0, true));
            }
        }
    }
    struct Own(Vec<WindowId>);
    impl Drop for Own {
        fn drop(&mut self) {
            self.0.iter().for_each(|&h| unsafe { _ = DestroyWindow(h as _) });
        }
    }

    /// `cargo build`, then `cargo test -- --ignored --exact service::tests::live_tiling_like_snapped_windows`:
    /// tiler itself (target\debug\tiler.exe), with settings of its own in a scratch folder (tiles like
    /// snapped windows; every program but this test is ignored), tiles three windows of the test's. They
    /// get square corners and meet edge to edge; super + right and super + left put the one in front on
    /// that half, and once tiler quits their corners are what they were. Then tiler is ended by force
    /// while they are square: the next run, with the setting off, gives their corners back, and there
    /// super + right does nothing. No key is pressed unless the test's own window is in front, and no
    /// other keys are. Tiler is not started if one runs already, or if a maximised window would be sent
    /// behind the tiles.
    #[test]
    #[ignore = "runs tiler and presses its snap keys on the live desktop"]
    fn live_tiling_like_snapped_windows() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND};
        use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, VK_LEFT, VK_LWIN, VK_RIGHT};

        // The arrows the test's windows are told of: whether a snap key also reaches the application.
        static ARROWS: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "system" fn counting(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> isize {
            if msg == WM_KEYDOWN && (wparam == VK_LEFT as usize || wparam == VK_RIGHT as usize) {
                ARROWS.fetch_add(1, Ordering::Relaxed);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        // However the test ends: its windows go, then tiler, then the scratch folder, and the system
        // snaps windows as the user's profile says.
        struct AsTheProfileSays;
        impl Drop for AsTheProfileSays {
            fn drop(&mut self) {
                unsafe { SystemParametersInfoW(SPI_SETWINARRANGING, win::wants_snap() as u32, null_mut(), SPIF_SENDCHANGE) };
            }
        }

        // Nothing is touched before these hold.
        assert!(!crate::platform::is_already_running(), "tiler is running: another is not started, and nothing was touched");
        let maximised: Vec<String> = win::top_level_windows().into_iter().filter(|&h| unsafe { IsWindowVisible(h as _) != 0 && IsZoomed(h as _) != 0 }).map(win::process_name).collect();
        assert!(maximised.is_empty(), "maximised windows ({maximised:?}) would be sent to the back: tiler is not started");
        // target\debug\tiler.exe, beside the folder the tests run from.
        let exe = std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().join("tiler.exe");
        assert!(exe.exists(), "{} is not built", exe.display());
        let _snapping = AsTheProfileSays;
        unsafe { windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let scratch = Scratch(std::env::temp_dir().join(format!("tiler-live-{}", std::process::id())));
        let folder = scratch.0.join("tiler");
        assert_ne!(crate::platform::config_dir(), folder);
        std::fs::create_dir_all(&folder).unwrap();
        let others = "^(?:[^t]|t[^i]|ti[^l]|til[^e]|tile[^r]|t?$|ti$|til$|tile$)";
        let settings = |snapped: bool| {
            let settings = serde_json::json!({ "NativeSnap": snapped, "ShowStartupWindow": false, "GroupSimilarWindows": false, "WindowRules": [{ "App": others, "Do": "NeverTile" }] });
            std::fs::write(folder.join("settings.json"), settings.to_string()).unwrap();
        };
        let start = || {
            let tiler = Tiler(Command::new(&exe).arg("-v").env("APPDATA", &scratch.0).spawn().unwrap());
            let class = win::wide("TilerMessageWindow");
            let up = wait(&|| { let mut pid = 0; unsafe { GetWindowThreadProcessId(FindWindowW(class.as_ptr(), null()), &mut pid) }; pid == tiler.0.id() }, 10_000);
            assert!(up && folder.join("tiler.log").exists(), "tiler did not start with the scratch folder");
            tiler
        };

        let display = win::displays().into_iter().find(|d| d.primary).unwrap();
        let area = display.work_area;
        let class = win::wide("TilerTestKeys");
        let create = |position: Rect| unsafe {
            let mut wc: WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(counting);
            wc.lpszClassName = class.as_ptr();
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), WS_OVERLAPPEDWINDOW, position.left, position.top, position.width(), position.height(), null_mut(), null_mut(), null_mut(), null());
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            hwnd as WindowId
        };
        let own = Own([0, 1, 2].map(|i| create(Rect::offset_and_size(area.left + 100 + 60 * i, area.top + 100 + 60 * i, 500, 400))).to_vec());
        let windows = own.0.clone();
        let corners = || windows.iter().map(|&h| {
            let mut preference = -1;
            unsafe { DwmGetWindowAttribute(h as _, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &mut preference as *mut i32 as *mut _, 4) };
            preference
        }).collect::<Vec<i32>>();
        let had = corners();
        let at = |r: Rect| format!("({},{},{},{})", r.left, r.top, r.right, r.bottom);
        let frames = || windows.iter().map(|&h| visible_frame(h)).collect::<Vec<Rect>>();
        let show = |frames: &[Rect]| frames.iter().map(|&r| at(r)).collect::<Vec<_>>().join(" ");
        let front = |h: WindowId| format!("{} ({})", win::process_name(h), win::class_name(h));
        // Where tiler put them: still there after longer than it takes to glide there.
        let settled = || {
            let (start, mut since, mut last) = (Instant::now(), Instant::now(), frames());
            while start.elapsed() < Duration::from_secs(10) && since.elapsed() < Duration::from_millis(800) {
                wait(&|| false, 50);
                let now = frames();
                if now != last {
                    (last, since) = (now, Instant::now());
                }
            }
            last
        };
        let inside = |t: Rect, area: Rect| t.left >= area.left && t.top >= area.top && t.right <= area.right && t.bottom <= area.bottom;
        let overlap = |a: Rect, b: Rect| a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;
        let apart = |tiles: &[Rect]| tiles.iter().enumerate().all(|(i, &a)| tiles[i + 1..].iter().all(|&b| !overlap(a, b)));
        // Flush: each side of a tile is on an edge of the area or against another tile.
        let flush = |tiles: &[Rect], area: Rect| {
            let beside = |a: Rect, b: Rect| a.top < b.bottom && b.top < a.bottom;
            let above = |a: Rect, b: Rect| a.left < b.right && b.left < a.right;
            apart(tiles)
                && tiles.iter().all(|&a| {
                    inside(a, area)
                        && (a.left == area.left || tiles.iter().any(|&b| b.right == a.left && beside(a, b)))
                        && (a.right == area.right || tiles.iter().any(|&b| b.left == a.right && beside(a, b)))
                        && (a.bottom == area.bottom || tiles.iter().any(|&b| b.top == a.bottom && above(a, b)))
                        && (a.top == area.top || tiles.iter().any(|&b| b.bottom == a.top && above(a, b)))
                })
        };
        // The window is on that half, and the others share the other one.
        let on_half = |tiles: &[Rect], i: usize, right: bool| {
            let (one, middle) = (tiles[i], (area.left + area.right) / 2);
            let rest: Vec<Rect> = tiles.iter().enumerate().filter(|&(j, _)| j != i).map(|(_, &r)| r).collect();
            let (own, others) = if right { (Rect::new(one.left, area.top, area.right, area.bottom), Rect::new(area.left, area.top, one.left, area.bottom)) } else { (Rect::new(area.left, area.top, one.right, area.bottom), Rect::new(one.right, area.top, area.right, area.bottom)) };
            ((if right { one.left } else { one.right }) - middle).abs() <= 2 && flush(&[one], own) && flush(&rest, others)
        };
        let to_front = |hwnd: WindowId| unsafe {
            if SetForegroundWindow(hwnd as _) == 0 {
                let (ours, theirs) = (GetCurrentThreadId(), GetWindowThreadProcessId(GetForegroundWindow(), null_mut()));
                AttachThreadInput(ours, theirs, 1);
                SetForegroundWindow(hwnd as _);
                AttachThreadInput(ours, theirs, 0);
            }
            wait(&|| win::foreground() == hwnd, 1000);
        };
        // Super and the arrow, and nothing else; only with the test's own window in front.
        let press = |hwnd: WindowId, arrow: u16| {
            to_front(hwnd);
            let in_front = win::foreground();
            assert_eq!(hwnd, in_front, "{} is in front, not the test's window: nothing was pressed", front(in_front));
            let key = |vk: u16, up: u32| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: up | KEYEVENTF_EXTENDEDKEY, time: 0, dwExtraInfo: 0 } } };
            let inputs = [key(VK_LWIN, 0), key(arrow, 0), key(arrow, KEYEVENTF_KEYUP), key(VK_LWIN, KEYEVENTF_KEYUP)];
            assert_eq!(4, unsafe { SendInput(4, inputs.as_ptr(), size_of::<INPUT>() as i32) });
        };

        // Tiled like snapped windows: square corners, edge to edge.
        settings(true);
        let mut tiler = start();
        let square = wait(&|| corners().iter().all(|&c| c == DWMWCP_DONOTROUND), 5000);
        let tiled = settled();
        println!("corners before {had:?}, tiled {:?}; work area {}; tiled at {}", corners(), at(area), show(&tiled));
        assert!(square, "the tiled windows' corners are not square");
        assert!(flush(&tiled, area), "the tiles are not flush");
        // The snap keys.
        let arrows = ARROWS.load(Ordering::Relaxed);
        press(windows[0], VK_RIGHT);
        let right = settled();
        println!("super + right: {}; in front {}; arrows the window was told of: {}", show(&right), front(win::foreground()), ARROWS.load(Ordering::Relaxed) - arrows);
        assert!(on_half(&right, 0, true), "super + right did not put the window on the right half");
        press(windows[0], VK_LEFT);
        let left = settled();
        println!("super + left: {}; in front {}; arrows the window was told of: {}", show(&left), front(win::foreground()), ARROWS.load(Ordering::Relaxed) - arrows);
        assert!(on_half(&left, 0, false), "super + left did not put the window on the left half");
        let ended = end(&mut tiler.0, true);
        println!("tiler {ended}; corners after {:?}", corners());
        assert!(ended.starts_with("quit"), "tiler did not quit when asked");
        assert_eq!(had, corners(), "tiler did not give the corners back when it quit");

        // Ended by force while they are square, the next run gives them back.
        tiler = start();
        let square = wait(&|| corners().iter().all(|&c| c == DWMWCP_DONOTROUND), 5000);
        let ended = end(&mut tiler.0, false);
        println!("tiler {ended}; corners left {:?}", corners());
        assert!(square && ended == "ended by force" && corners().iter().all(|&c| c == DWMWCP_DONOTROUND));
        settings(false);
        tiler = start();
        let given_back = wait(&|| corners() == had, 5000);
        println!("tiler started again without the setting: corners {:?}", corners());
        assert!(given_back, "the next run did not give the corners back");
        // Without the setting, super + right does nothing: the system's snapping is off while tiler runs.
        let before = settled();
        let arrows = ARROWS.load(Ordering::Relaxed);
        press(windows[0], VK_RIGHT);
        wait(&|| false, 1000);
        let after = settled();
        println!("super + right without the setting: {} before, {} after; in front {}; arrows the window was told of: {}", show(&before), show(&after), front(win::foreground()), ARROWS.load(Ordering::Relaxed) - arrows);
        assert_eq!(before, after, "super + right did something without the setting");
        let ended = end(&mut tiler.0, true);
        let mut on = 0u32;
        unsafe { SystemParametersInfoW(SPI_GETWINARRANGING, 0, &mut on as *mut u32 as *mut _, 0) };
        println!("tiler {ended}; corners {:?}; the system snaps windows: {}", corners(), on != 0);
        let log = std::fs::read_to_string(folder.join("tiler.log")).unwrap_or_default();
        println!("the last run's log, from the end:\n{}", log.lines().rev().take(30).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"));
        assert!(ended.starts_with("quit") && corners() == had);
        assert_eq!(win::wants_snap(), on != 0, "tiler left the system's snapping not as the profile has it");
        drop(own);
        assert!(windows.iter().all(|&h| unsafe { IsWindow(h as _) } == 0), "a test window is left");
        let path = scratch.0.clone();
        drop(scratch);
        assert!(!path.exists(), "the scratch folder is left");
    }

    /// `cargo build`, then `cargo test -- --ignored --exact service::tests::live_dragging_a_seam --nocapture`:
    /// tiler itself (target\debug\tiler.exe), with settings of its own in a scratch folder (tiles like
    /// snapped windows; every program but this test is ignored), tiles two windows of the test's side by
    /// side. The seam between them is pressed, taken 120 pixels in 30 steps over 1.5 s and let go: both
    /// windows follow it as it goes, edge to edge whenever a frame is shown; the system starts no resize
    /// of its own; the windows see nothing of the mouse meanwhile, which shows the resize cursor; and
    /// afterwards the cursor is free and put back where it was. Nothing is pressed unless the seam is
    /// over the test's windows, and nothing but the drag is. Not run while tiler runs (it would be the
    /// user's own), nor if a maximised window would be sent behind the tiles.
    #[test]
    #[ignore = "runs tiler and drags on the live desktop"]
    fn live_dragging_a_seam() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
        use windows_sys::Win32::Graphics::Dwm::DwmFlush;
        use windows_sys::Win32::Graphics::Gdi::{GetSysColorBrush, COLOR_WINDOW};
        use windows_sys::Win32::System::Threading::GetCurrentThreadId;
        use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

        if crate::platform::is_already_running() {
            println!("skipped: tiler is running, and it would be the user's own; nothing was touched");
            return;
        }
        let maximised: Vec<String> = win::top_level_windows().into_iter().filter(|&h| unsafe { IsWindowVisible(h as _) != 0 && IsZoomed(h as _) != 0 }).map(win::process_name).collect();
        assert!(maximised.is_empty(), "maximised windows ({maximised:?}) would be sent to the back: tiler is not started");
        let exe = std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().join("tiler.exe");
        assert!(exe.exists(), "{} is not built", exe.display());
        unsafe { windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        // Only read: tiler turns the system's snapping off while it runs, and back as it was when it quits.
        let arranging = || {
            let mut on = 0u32;
            unsafe { SystemParametersInfoW(SPI_GETWINARRANGING, 0, &mut on as *mut u32 as *mut _, 0) };
            on
        };
        let snapping = arranging();
        let scratch = Scratch(std::env::temp_dir().join(format!("tiler-seam-{}", std::process::id())));
        let folder = scratch.0.join("tiler");
        assert_ne!(crate::platform::config_dir(), folder);
        std::fs::create_dir_all(&folder).unwrap();
        let others = "^(?:[^t]|t[^i]|ti[^l]|til[^e]|tile[^r]|t?$|ti$|til$|tile$)";
        let settings = serde_json::json!({ "NativeSnap": true, "ShowStartupWindow": false, "GroupSimilarWindows": false, "WindowRules": [{ "App": others, "Do": "NeverTile" }] });
        std::fs::write(folder.join("settings.json"), settings.to_string()).unwrap();

        // The windows answer tiler from a thread of their own, whatever this one does. The system
        // starting a resize of either, and what the mouse does to them, is counted there.
        static STARTED: AtomicUsize = AtomicUsize::new(0);
        static MOUSE: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "system" fn started(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
            STARTED.fetch_add(1, Ordering::Relaxed);
        }
        unsafe extern "system" fn counting(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
            if (WM_MOUSEFIRST..=WM_MOUSELAST).contains(&msg) || (WM_NCMOUSEMOVE..=WM_NCXBUTTONDBLCLK).contains(&msg) {
                MOUSE.fetch_add(1, Ordering::Relaxed);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        let area = win::displays().into_iter().find(|d| d.primary).unwrap().work_area;
        let (sender, receiver) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || unsafe {
            let class = win::wide("TilerTestSeam");
            let mut wc: WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(counting);
            (wc.lpszClassName, wc.hbrBackground, wc.hCursor) = (class.as_ptr(), GetSysColorBrush(COLOR_WINDOW), LoadCursorW(null_mut(), IDC_ARROW));
            RegisterClassW(&wc);
            // Of this program only: its windows are the test's.
            let hook = SetWinEventHook(EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZESTART, null_mut(), Some(started), std::process::id(), 0, WINEVENT_OUTOFCONTEXT);
            let windows = [0, 1].map(|i| {
                let hwnd = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), WS_OVERLAPPEDWINDOW, area.left + 100 + 60 * i, area.top + 100 + 60 * i, 500, 400, null_mut(), null_mut(), null_mut(), null());
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                hwnd as WindowId
            });
            sender.send((GetCurrentThreadId(), windows)).unwrap();
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            windows.iter().for_each(|&hwnd| _ = DestroyWindow(hwnd as HWND));
            UnhookWinEvent(hook);
        });
        let (thread_id, [a, b]) = receiver.recv().unwrap();
        // However the test ends, the windows go after tiler, and before the scratch folder.
        struct Windows(u32, Option<std::thread::JoinHandle<()>>);
        impl Drop for Windows {
            fn drop(&mut self) {
                unsafe { PostThreadMessageW(self.0, WM_QUIT, 0, 0) };
                let _ = self.1.take().map(|thread| thread.join());
            }
        }
        let windows = Windows(thread_id, Some(thread));
        let mut tiler = Tiler(Command::new(&exe).arg("-v").env("APPDATA", &scratch.0).spawn().unwrap());
        let class = win::wide("TilerMessageWindow");
        let up = wait(&|| { let mut pid = 0; unsafe { GetWindowThreadProcessId(FindWindowW(class.as_ptr(), null()), &mut pid) }; pid == tiler.0.id() }, 10_000);
        assert!(up && folder.join("tiler.log").exists(), "tiler did not start with the scratch folder");

        // Tiled, and still for a while: by then the mouse hook, which tiler checks for every second, is in place too.
        let (start, mut since, mut tiled) = (Instant::now(), Instant::now(), [a, b].map(visible_frame));
        while start.elapsed() < Duration::from_secs(10) && since.elapsed() < Duration::from_millis(1500) {
            wait(&|| false, 50);
            if [a, b].map(visible_frame) != tiled {
                (tiled, since) = ([a, b].map(visible_frame), Instant::now());
            }
        }
        // Left and right, whichever came first.
        let order = if tiled[0].left <= tiled[1].left { [a, b] } else { [b, a] };
        let frames = || order.map(visible_frame);
        let [left, right] = frames();
        assert!(left.right == right.left && right.top < left.bottom && left.top < right.bottom, "not side by side, edge to edge: {left:?} {right:?}");
        // In front, and the seam theirs: else nothing is pressed.
        for hwnd in [a, b] {
            unsafe { SetWindowPos(hwnd as HWND, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
        }
        let press = Point::new(left.right - 2, (left.top.max(right.top) + left.bottom.min(right.bottom)) / 2);
        let under = unsafe { GetAncestor(WindowFromPoint(POINT { x: press.x, y: press.y }), GA_ROOT) } as WindowId;
        assert!(under == a || under == b, "{} ({}) is over the seam: nothing was pressed", win::process_name(under), win::class_name(under));

        let cursor = || {
            let mut pt = POINT { x: 0, y: 0 };
            unsafe { GetCursorPos(&mut pt) };
            Point::new(pt.x, pt.y)
        };
        let clipped = || {
            let mut clip = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            unsafe { GetClipCursor(&mut clip) };
            (clip.left, clip.top, clip.right, clip.bottom)
        };
        let (was, free) = (cursor(), clipped());
        let [x, y, width, height] = [SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN].map(|m| unsafe { GetSystemMetrics(m) });
        // Absolute, over all displays: 0 to 65535 from end to end.
        let mouse = |at: Point, flags: u32| {
            let (dx, dy) = (((at.x - x) * 65535 + (width - 1) / 2) / (width - 1), ((at.y - y) * 65535 + (height - 1) / 2) / (height - 1));
            let flags = flags | MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
            let input = INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } } };
            assert_eq!(1, unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) });
        };
        // Pressed, then a step every 50 ms; the windows are looked at after every frame meanwhile.
        let (begun, started_before) = (Instant::now(), STARTED.load(Ordering::Relaxed));
        mouse(press, 0);
        unsafe { DwmFlush() };
        mouse(press, MOUSEEVENTF_LEFTDOWN);
        let pressed = cursor();
        let (mut samples, mut mouse_seen, mut shape, mut button) = (Vec::new(), 0, false, false);
        for step in 1..=30 {
            while begun.elapsed() < Duration::from_millis(50 * step as u64) {
                unsafe { DwmFlush() };
                samples.push(frames());
            }
            if step == 1 {
                mouse_seen = MOUSE.load(Ordering::Relaxed); // what came before tiler took the mouse
            }
            if step == 15 {
                let mut info: CURSORINFO = unsafe { std::mem::zeroed() };
                info.cbSize = size_of::<CURSORINFO>() as u32;
                shape = unsafe { GetCursorInfo(&mut info) != 0 && info.hCursor == LoadCursorW(null_mut(), IDC_SIZEWE) };
                // Tiler took the press: whether the system's own state of the button has it anyway.
                // The physical button that does the left button's work: the right one, where they are swapped.
                button = unsafe { GetAsyncKeyState(if GetSystemMetrics(SM_SWAPBUTTON) != 0 { VK_RBUTTON } else { VK_LBUTTON } as i32) < 0 };
            }
            mouse(Point::new(press.x + 4 * step, press.y), 0);
        }
        while begun.elapsed() < Duration::from_millis(1570) {
            unsafe { DwmFlush() };
            samples.push(frames());
        }
        let (released, mouse_seen) = (cursor(), MOUSE.load(Ordering::Relaxed) - mouse_seen);
        mouse(released, MOUSEEVENTF_LEFTUP);
        let injected = begun.elapsed();
        for _ in 0..10 {
            unsafe { DwmFlush() };
            samples.push(frames());
        }
        wait(&|| false, 200);
        let free = clipped() == free;
        unsafe { SetCursorPos(was.x, was.y) };
        let back = cursor() == was;

        let after = frames();
        let moved = released.x - pressed.x;
        let off: Vec<i32> = samples.iter().map(|[a, b]| b.left - a.right).collect();
        let mut seams: Vec<i32> = samples.iter().map(|[a, _]| a.right).collect();
        seams.dedup();
        let resizes = STARTED.load(Ordering::Relaxed) - started_before;
        println!("tiled at {left:?} {right:?}; pressed at {pressed:?}, let go at {released:?}, input over {injected:?}");
        println!("{} frames looked at, the seam at {} places on the way; off by {} px at worst, in {} frames; after: {:?} {:?}", samples.len(), seams.len(), off.iter().map(|d| d.abs()).max().unwrap_or(0), off.iter().filter(|&&d| d != 0).count(), after[0], after[1]);
        println!("resizes the system started: {resizes}; mouse messages the windows had meanwhile: {mouse_seen}; resize cursor: {shape}; the system saw the button down: {button}; cursor free: {free}, back where it was: {back}");
        let ended = end(&mut tiler.0, true);
        println!("tiler {ended}; the system snaps windows: {} before, {} after", snapping != 0, arranging() != 0);
        let log = std::fs::read_to_string(folder.join("tiler.log")).unwrap_or_default();
        println!("the log, from the end:\n{}", log.lines().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"));
        drop(windows);
        assert!(injected < Duration::from_secs(3), "input took {injected:?}");
        assert_eq!(0, resizes, "the system started a resize of its own");
        assert!(off.iter().all(|&d| d == 0), "the windows were apart or over each other");
        assert_eq!((left.right + moved, right.left + moved), (after[0].right, after[1].left), "the two did not follow the seam");
        assert!(seams.len() > 15, "the windows did not follow the seam as it went");
        assert!(shape && mouse_seen == 0, "the windows saw the drag, or the cursor was not the resize one");
        assert!(free && back, "the cursor is still held, or not back where it was");
        assert!(ended.starts_with("quit") && arranging() == snapping, "tiler did not quit, or left the system's snapping changed");
        assert!([a, b].iter().all(|&h| unsafe { IsWindow(h as _) } == 0), "a test window is left");
    }

    /// A window of the test's own to tile, never shown: a tool window, which a running tiler leaves alone.
    fn hidden_window(r: Rect) -> WindowId {
        let class = win::wide("TilerTestWindow");
        unsafe {
            let mut wc: WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(any_size);
            wc.lpszClassName = class.as_ptr();
            RegisterClassW(&wc);
            CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), null(), WS_POPUP | WS_THICKFRAME, r.left, r.top, r.width(), r.height(), null_mut(), null_mut(), null_mut(), null()) as WindowId
        }
    }

    /// Three of them tiled on a display that has nothing else on it, by the built-in Classic rules:
    /// the first in the left column, the other two one above the other in a column on the right. Its
    /// refresh rate is 1, so that any two moves in a row are within half a frame of each other.
    fn three_tiled(native_snap: bool) -> (World, Service, [WindowId; 3]) {
        let area = Rect::new(0, 0, 1600, 1000);
        let display = Display { name: "test".into(), id: "test".into(), label: String::new(), bounds: area, work_area: area, scaling: 1.0, refresh_rate: 1, primary: true };
        let windows = [0, 1, 2].map(|i| hidden_window(Rect::offset_and_size(100 * i, 100, 500, 400)));
        let mut w = World::new();
        w.windows.clear();
        w.displays = vec![display.clone()];
        let settings = Settings { native_snap, layout: "Classic".into(), group_similar_windows: false, ..Settings::default() };
        let mut service = Service::new(&mut w, display, &settings);
        for hwnd in windows {
            w.windows.insert(hwnd, crate::world::Win { position: win::rect(hwnd).unwrap(), state: WinState::Restored, topmost: false });
        }
        (service.backend.rules, service.backend.layout) = (layout::Rules::built_in("Classic"), layout::Rules::built_in("Classic").hints(area, 1.0));
        let desktop = w.vd.current;
        service.ensure_desktop(desktop);
        for hwnd in windows {
            service.window_set.insert(hwnd);
            service.backend.register_window(hwnd, Some(desktop), w.position(hwnd), 2).unwrap();
            service.backend.set_focus_window(hwnd);
            service.update_tree(&mut w, desktop);
        }
        service.restyle_groups();
        service.start();
        service.new_windows.extend(windows);
        service.update_layout(&mut w);
        let [a, b, c] = windows.map(|h| tile(&service, h));
        assert!(a.right <= b.left && b.left == c.left && b.bottom <= c.top, "not the expected layout: {a:?} {b:?} {c:?}");
        (w, service, windows)
    }

    fn tile(service: &Service, hwnd: WindowId) -> Rect {
        let (desktop, node) = service.backend.find_window(hwnd).unwrap();
        service.backend.tree(desktop).unwrap().computed_rect(node)
    }

    /// What the system does while an edge is dragged: it resizes the window, and that is reported.
    fn drag_to(w: &mut World, service: &mut Service, hwnd: WindowId, new: Rect) {
        let old = w.position(hwnd);
        unsafe { SetWindowPos(hwnd as _, null_mut(), new.left, new.top, new.width(), new.height(), SWP_NOZORDER | SWP_NOACTIVATE) };
        w.windows.get_mut(&hwnd).unwrap().position = new;
        service.handle(w, &Event::PositionChanged { hwnd, new, old, internal: false });
    }

    fn close(windows: impl IntoIterator<Item = WindowId>) {
        for hwnd in windows {
            unsafe { DestroyWindow(hwnd as _) };
        }
    }

    /// Dropped on a window, the held one trades places with it: the preview names that window, at the
    /// tile the held one leaves, and both halves show at once, whatever the settings. Dropped beside,
    /// the others go elsewhere and wait for the preview to rest.
    #[test]
    fn a_swap_shows_both_halves_at_once() {
        let (_w, mut service, [a, b, c]) = three_tiled(false);
        let swap = service.backend.preview_move(a, tile(&service, b).center(), false).unwrap();
        assert_eq!((vec![(tile(&service, a), b)], true, Some(a)), (swap.others.clone(), swap.swap, swap.window));
        service.show(Some(swap));
        assert_eq!(&[(tile(&service, a), b)], service.affected(false));
        let r = tile(&service, c);
        let beside = service.backend.preview_move(a, Point::new(r.center().x, r.bottom - 5), false).unwrap();
        assert!(!beside.swap && !beside.others.is_empty(), "{beside:?}");
        service.show(Some(beside));
        assert!(service.affected(true).is_empty(), "shown before the preview rests");
        service.aimed_since = Some(Instant::now() - SETTLED);
        assert!(!service.affected(true).is_empty() && service.affected(false).is_empty());
        close([a, b, c]);
    }

    /// A service on a display of this size with nothing else on it, as `settings` have it, with the
    /// layout that is built in by that name.
    fn service_on(area: Rect, settings: &Settings) -> (World, Service) {
        let display = Display { name: "test".into(), id: "test".into(), label: String::new(), bounds: area, work_area: area, scaling: 1.0, refresh_rate: 1, primary: true };
        let mut w = World::new();
        w.windows.clear();
        w.displays = vec![display.clone()];
        let mut service = Service::new(&mut w, display, settings);
        let rules = layout::Rules::built_in(&settings.layout);
        (service.backend.layout, service.backend.rules) = (rules.hints(area, 1.0), rules);
        service.ensure_desktop(w.vd.current);
        service.start();
        (w, service)
    }

    /// Each display is split up by the grid it chose, and one that chose none by the main display's.
    #[test]
    fn each_display_has_its_own_grid() {
        let settings = Settings { grid: 1, display_grids: [("right".to_string(), 2), ("below".to_string(), 0)].into(), ..Settings::default() };
        let on = |id: &str, left: i32| {
            let area = Rect::offset_and_size(left, 0, 1920, 1080);
            let display = Display { name: id.into(), id: id.into(), label: String::new(), bounds: area, work_area: area, scaling: 1.0, refresh_rate: 1, primary: left == 0 };
            let mut w = World::new();
            w.windows.clear();
            w.displays = vec![display.clone()];
            Service::new(&mut w, display, &settings).backend.grid
        };
        assert_eq!([Some(settings.grids[0]), Some(settings.grids[1]), None, Some(settings.grids[0])], [on("main", 0), on("right", 1920), on("below", 3840), on("never seen", 5760)]);
    }

    /// What the first rule that matches says of a window becomes of it, and of the windows that are open
    /// when the rules change: never tiled, floating to begin with, or tiled where tiler would float it
    /// (new windows here, and a dialog) or leave it out (a window without a sizing border). What the user
    /// does to one window by hand wins for it until what the rules say of it changes.
    #[test]
    fn rules_decide_what_becomes_of_a_window() {
        let rule = |does| crate::settings::Rule { app: String::new(), class: "TilerTestWindow".into(), does, on: true };
        let settings = |rules: Vec<crate::settings::Rule>| Settings { window_rules: rules, auto_float_new_windows: true, layout: "Classic".into(), group_similar_windows: false, ..Settings::default() };
        let (mut w, mut service) = service_on(Rect::new(0, 0, 1600, 1000), &settings(Vec::new()));
        let mut add = |hwnd: WindowId| {
            w.windows.insert(hwnd, crate::world::Win { position: win::rect(hwnd).unwrap(), state: WinState::Restored, topmost: false });
            service.window_added(&mut w, hwnd, false);
            hwnd
        };
        let window = add(hidden_window(Rect::offset_and_size(100, 100, 500, 400)));
        // Of the same class: one that belongs to the first (a dialog), and one that cannot be sized.
        let other = |style, owner| unsafe { CreateWindowExW(WS_EX_TOOLWINDOW, win::wide("TilerTestWindow").as_ptr(), null(), WS_POPUP | style, 300, 300, 400, 300, owner as HWND, null_mut(), null_mut(), null()) as WindowId };
        let dialog = add(other(WS_THICKFRAME, window));
        let fixed = add(other(0, 0));
        let windows = [window, dialog, fixed];
        let tiled = |service: &Service| windows.map(|hwnd| service.backend.has_window(hwnd));
        assert_eq!([false; 3], tiled(&service));
        service.apply_settings(&mut w, &settings(vec![rule(Does::AlwaysTile)]));
        assert_eq!([true; 3], tiled(&service));
        service.apply_settings(&mut w, &settings(vec![rule(Does::OpenFloating)]));
        assert_eq!([false; 3], tiled(&service));
        // The float command tiles one, and it stays tiled when something else changes.
        service.float_window(&mut w, window).unwrap();
        service.apply_settings(&mut w, &Settings { window_padding: 9, ..settings(vec![rule(Does::OpenFloating)]) });
        assert_eq!([true, false, false], tiled(&service));
        service.apply_settings(&mut w, &settings(vec![rule(Does::NeverTile)]));
        assert_eq!(([false; 3], true), (tiled(&service), service.ignored.contains(&window)));
        // A rule that is off is no rule: open windows are as tiler takes them to be, and none of them is new.
        service.apply_settings(&mut w, &settings(vec![crate::settings::Rule { on: false, ..rule(Does::AlwaysTile) }]));
        assert_eq!(([true, false, false], 0), (tiled(&service), service.ignored.len()));
        close([dialog, fixed, window]);
    }

    /// Opens a window of `program` (one of the test's own, never shown) and tiles it as a new window
    /// is tiled, focused; `programs` remembers which window is of which.
    fn open(w: &mut World, service: &mut Service, programs: &mut HashMap<WindowId, &'static str>, program: &'static str) -> WindowId {
        let hwnd = hidden_window(Rect::offset_and_size(100, 100, 500, 400));
        programs.insert(hwnd, program);
        w.windows.insert(hwnd, crate::world::Win { position: win::rect(hwnd).unwrap(), state: WinState::Restored, topmost: false });
        service.window_set.insert(hwnd);
        let known = programs.clone();
        let node = service.register_on(w, hwnd, w.vd.current, &|h| known.get(&h).map_or(String::new(), |p| p.to_string())).unwrap();
        service.backend.set_focus(node);
        service.new_windows.insert(hwnd);
        service.update_layout(w);
        hwnd
    }

    /// The user's display: 3440x1440 split into a column of 750 and one of 250 in two rows, and the
    /// windows of a program put side by side. Firefox and three terminals, these from the top down.
    fn firefox_and_terminals() -> (World, Service, WindowId, [WindowId; 3]) {
        let grid = Grid::of(&[(750, vec![1000]), (250, vec![500, 500])]);
        let settings = Settings { layout: "Auto".into(), group_similar_windows: true, grids: vec![grid], grid: 1, ..Settings::default() };
        let (mut w, mut service) = service_on(Rect::new(0, 0, 3440, 1440), &settings);
        let mut programs = HashMap::new();
        let [firefox, mut terminals @ ..] = ["firefox", "terminal", "terminal", "terminal"].map(|program| open(&mut w, &mut service, &mut programs, program));
        terminals.sort_by_key(|&hwnd| tile(&service, hwnd).top);
        (w, service, firefox, terminals)
    }

    /// Firefox has the wide column, the terminals are one above the other in the narrow one from the
    /// very top, and the tiles fill the display.
    #[test]
    fn the_users_layout_fills_the_display() {
        let (w, service, firefox, opened) = firefox_and_terminals();
        let (firefox, terminals) = (tile(&service, firefox), opened.map(|hwnd| tile(&service, hwnd)));
        assert!(firefox.width() > 2 * terminals[0].width() && terminals.iter().all(|t| t.left > firefox.right && t.left == terminals[0].left), "{firefox:?} {terminals:?}");
        assert!(terminals[0].top == firefox.top && terminals[2].bottom == firefox.bottom && terminals.windows(2).all(|pair| pair[0].bottom < pair[1].top), "{firefox:?} {terminals:?}");
        service.backend.tree(w.vd.current).unwrap().check_geometry(&|_| None);
        close(opened);
    }

    type Shown = (Option<Rect>, Vec<(Rect, WindowId)>);

    /// The user takes hold of `hwnd` and carries it through `path`, Shift down or not at each point
    /// (a change of it alone is seen at once, as the hook reports it), and lets go at the last. What
    /// was previewed at each point: where the window lands, and where the rest of its row or column does.
    fn drag(w: &mut World, service: &mut Service, hwnd: WindowId, path: &[(Point, bool)]) -> Vec<Shown> {
        service.handle(w, &Event::MoveSizeStart(hwnd));
        service.interaction = Interaction::Moving;
        let (mut shown, mut shift) = (Vec::new(), path[0].1);
        for &(cursor, down) in path {
            let held = w.position(hwnd);
            w.windows.get_mut(&hwnd).unwrap().position = Rect::offset_and_size(cursor.x - 50, cursor.y - 10, held.width(), held.height());
            if down != shift {
                service.review_drag(w, down, cursor, false);
            } else {
                let preview = service.aim(w, hwnd, None, down, cursor);
                service.aim_at(preview, false, cursor, down);
            }
            shift = down;
            shown.push((service.preview, service.carried().to_vec()));
        }
        service.move_size_end(w, hwnd, path.last().unwrap().0);
        service.update_layout(w);
        shown
    }

    /// Dropped on any of the terminals, Firefox trades places with that one, or with Shift with the
    /// whole column of them; a terminal dropped on Firefox with Shift brings it back, column and all.
    #[test]
    fn firefox_and_the_terminals_trade_places_one_or_all() {
        let (mut w, mut service, firefox, terminals) = firefox_and_terminals();
        let tiles = |service: &Service| (tile(service, firefox), terminals.map(|hwnd| tile(service, hwnd)));
        let (f, t) = tiles(&service);
        let column = Rect::new(t[0].left, t[0].top, t[2].right, t[2].bottom);
        // Alone: with the middle one.
        let shown = drag(&mut w, &mut service, firefox, &[(t[1].center(), false)]);
        assert_eq!(vec![(Some(t[1]), vec![])], shown);
        assert_eq!((t[1], [t[0], f, t[2]]), tiles(&service));
        let shown = drag(&mut w, &mut service, terminals[1], &[(t[1].center(), false)]);
        assert_eq!(vec![(Some(t[1]), vec![])], shown);
        assert_eq!((f, t), tiles(&service), "back");
        // Shift: with all three. Firefox lands where the column was, the column where Firefox was.
        let shown = drag(&mut w, &mut service, firefox, &[(t[2].center(), true)]);
        assert_eq!(vec![(Some(column), vec![])], shown);
        let (now, moved) = tiles(&service);
        assert_eq!(column, now);
        assert!(moved.iter().all(|r| (r.left, r.right) == (f.left, f.right)) && moved[0].top == f.top && moved[2].bottom == f.bottom, "{moved:?}");
        // A terminal dropped on Firefox with Shift: the same from the other side, and all is as it was.
        let shown = drag(&mut w, &mut service, terminals[0], &[(now.center(), true)]);
        assert_eq!(vec![(Some(t[0]), vec![(t[1], terminals[1]), (t[2], terminals[2])])], shown);
        assert_eq!((f, t), tiles(&service));
        close([firefox].into_iter().chain(terminals));
    }

    /// Shift: a terminal carried to Firefox's far edge takes its column there, the column whole.
    #[test]
    fn a_column_carried_to_the_far_edge_goes_there_whole() {
        let (mut w, mut service, firefox, terminals) = firefox_and_terminals();
        let (f, right) = (tile(&service, firefox), tile(&service, terminals[0]).right);
        let shown = drag(&mut w, &mut service, terminals[1], &[(Point::new(f.left + 20, f.center().y), true)]);
        let after = terminals.map(|hwnd| tile(&service, hwnd));
        let carried = vec![(after[0], terminals[0]), (after[2], terminals[2])];
        assert_eq!(vec![(Some(after[1]), carried)], shown, "the preview is what the drop does");
        let now = tile(&service, firefox);
        assert!(after.iter().all(|r| r.left == f.left && r.right < now.left) && after[0].top == f.top && after[2].bottom == f.bottom, "{after:?} {now:?}");
        assert_eq!((now.right, now.top, now.bottom), (right, f.top, f.bottom), "Firefox has the rest");
        service.backend.tree(w.vd.current).unwrap().check_geometry(&|_| None);
        close([firefox].into_iter().chain(terminals));
    }

    /// Shift over its own column: the column goes nowhere, and the preview shows it in place.
    #[test]
    fn a_column_over_itself_stays_where_it_is() {
        let (mut w, mut service, firefox, terminals) = firefox_and_terminals();
        let t = terminals.map(|hwnd| tile(&service, hwnd));
        let shown = drag(&mut w, &mut service, terminals[0], &[(t[1].center(), true), (t[2].center(), true)]);
        assert_eq!(vec![(Some(t[0]), vec![(t[1], terminals[1]), (t[2], terminals[2])]); 2], shown);
        assert_eq!(t, terminals.map(|hwnd| tile(&service, hwnd)));
        close([firefox].into_iter().chain(terminals));
    }

    /// Shift pressed and let go while the cursor rests: the preview changes at once each time, and the
    /// drop does what is shown when the button comes up.
    #[test]
    fn shift_changes_the_preview_at_once() {
        let (mut w, mut service, firefox, terminals) = firefox_and_terminals();
        let (f, t) = (tile(&service, firefox), terminals.map(|hwnd| tile(&service, hwnd)));
        let column = Rect::new(t[0].left, t[0].top, t[2].right, t[2].bottom);
        let at = t[1].center();
        let shown = drag(&mut w, &mut service, firefox, &[(at, false), (at, true), (at, false), (at, true)]);
        assert_eq!(vec![Some(t[1]), Some(column), Some(t[1]), Some(column)], shown.into_iter().map(|(rect, _)| rect).collect::<Vec<_>>());
        assert_eq!(column, tile(&service, firefox));
        // Back over a terminal, now where Firefox was: with Shift all of them, let go of it the one.
        let now = tile(&service, terminals[0]);
        let shown = drag(&mut w, &mut service, firefox, &[(now.center(), true), (now.center(), false)]);
        assert_eq!(vec![Some(f), Some(now)], shown.into_iter().map(|(rect, _)| rect).collect::<Vec<_>>());
        assert_eq!((now, column), (tile(&service, firefox), tile(&service, terminals[0])), "Firefox swapped with the one");
        close([firefox].into_iter().chain(terminals));
    }

    /// A window that is not tiled, dropped with Shift in the middle of a tile, is tiled in the half of
    /// it nearer the cursor; the window there keeps the other half.
    #[test]
    fn a_floating_window_dropped_with_shift_takes_the_nearer_half() {
        let (mut w, mut service, [a, b, c]) = three_tiled(false);
        let floating = hidden_window(Rect::offset_and_size(300, 300, 500, 400));
        w.windows.insert(floating, crate::world::Win { position: win::rect(floating).unwrap(), state: WinState::Restored, topmost: false });
        service.window_set.insert(floating);
        service.floating.insert(floating);
        let r = tile(&service, a);
        assert!(r.height() > r.width());
        let shown = drag(&mut w, &mut service, floating, &[(Point::new(r.center().x, r.center().y - 50), true)]);
        let (upper, lower) = (tile(&service, floating), tile(&service, a));
        assert_eq!(vec![(Some(upper), vec![])], shown);
        assert!((upper.top, upper.left, upper.right, lower.bottom, lower.left, lower.right) == (r.top, r.left, r.right, r.bottom, r.left, r.right) && upper.bottom < lower.top, "{r:?}: {upper:?} {lower:?}");
        assert!((upper.height() - lower.height()).abs() <= 1, "{upper:?} {lower:?}");
        close([a, b, c, floating]);
    }

    /// Alone, a window fills the work area, whatever the grid.
    #[test]
    fn one_window_fills_the_work_area_whatever_the_grid() {
        use crate::grid::Wide;
        let area = Rect::new(0, 0, 1600, 1000);
        for grid in [Grid::regular(3, 1, Wide::None, 50), Grid::regular(3, 2, Wide::Center, 60), Grid::regular(1, 4, Wide::None, 50), Grid::of(&[(750, vec![1000]), (250, vec![500, 500])])] {
            let settings = Settings { native_snap: true, layout: "Classic".into(), grids: vec![grid], grid: 1, ..Settings::default() };
            let (mut w, mut service) = service_on(area, &settings);
            let hwnd = open(&mut w, &mut service, &mut HashMap::new(), "app");
            assert_eq!(area, tile(&service, hwnd), "{}", grid.label(false));
            close([hwnd]);
        }
    }

    /// Two windows, one thrown at a corner: it has that side, and the other the rest. No quarter is free.
    #[test]
    fn a_corner_snap_of_two_windows_leaves_no_free_quarter() {
        let area = Rect::new(0, 0, 1600, 1000);
        let (mut w, mut service) = service_on(area, &Settings { native_snap: true, layout: "Classic".into(), ..Settings::default() });
        let mut programs = HashMap::new();
        let [a, b] = ["a", "b"].map(|program| open(&mut w, &mut service, &mut programs, program));
        service.snap(&mut w, b, Area::TopLeft, false);
        service.update_layout(&mut w);
        assert_eq!((Rect::new(0, 0, 800, 1000), Rect::new(800, 0, 1600, 1000)), (tile(&service, b), tile(&service, a)));
        close([a, b]);
    }

    /// H and V say where the next window opens, and move nothing: beside the focused window to its
    /// right, or below it. The next window opens there, and that uses the wish up.
    #[test]
    fn the_next_window_opens_where_it_was_asked_to() {
        let area = Rect::new(0, 0, 1600, 1000);
        for (along, told) in [(Orientation::Horizontal, "to the right"), (Orientation::Vertical, "below")] {
            let (mut w, mut service) = service_on(area, &Settings { native_snap: true, layout: "Classic".into(), ..Settings::default() });
            let mut programs = HashMap::new();
            let [a, b] = ["a", "b"].map(|program| open(&mut w, &mut service, &mut programs, program));
            service.backend.set_focus_window(a);
            let before = [a, b].map(|hwnd| tile(&service, hwnd));
            let toast = service.open_next(&w, along).unwrap();
            service.update_layout(&mut w);
            assert!(toast.contains(told) && before == [a, b].map(|hwnd| tile(&service, hwnd)), "{toast}: something moved");
            let c = open(&mut w, &mut service, &mut programs, "c");
            let (ra, rc) = (tile(&service, a), tile(&service, c));
            let placed = match along {
                Orientation::Horizontal => rc.left == ra.right && (rc.top, rc.bottom) == (ra.top, ra.bottom),
                Orientation::Vertical => rc.top == ra.bottom && (rc.left, rc.right) == (ra.left, ra.right),
            };
            assert!(placed && !service.backend.wishes(w.vd.current), "{told}: {ra:?} {rc:?}");
            close([a, b, c]);
        }
    }

    /// Resized by the system (by keyboard, say), the others follow the edge as it goes, all in one
    /// update and without animation, gaps or none.
    #[test]
    fn resized_by_the_system_the_others_follow_the_edge() {
        for snapped in [true, false] {
            let (mut w, mut service, [a, b, c]) = three_tiled(snapped);
            service.handle(&mut w, &Event::MoveSizeStart(b));
            let grabbed = w.position(b);
            drag_to(&mut w, &mut service, b, Rect { bottom: grabbed.bottom + 40, ..grabbed });
            service.update_layout(&mut w);
            assert_eq!(tile(&service, c), visible_frame(c));
            assert!(!w.is_animating());
            service.handle(&mut w, &Event::MoveSizeEnd(b));
            close([a, b, c]);
        }
    }

    /// Only the dragged window's moves are paced: one of another window that comes first does not
    /// take its turn, and the dragged window's next move is applied at once.
    #[test]
    fn what_other_windows_report_never_takes_the_dragged_windows_turn() {
        let (mut w, mut service, [a, b, c]) = three_tiled(true);
        let grabbed_tile = tile(&service, b);
        service.handle(&mut w, &Event::MoveSizeStart(b));
        let (grabbed, at) = (w.position(b), w.position(a));
        service.handle(&mut w, &Event::PositionChanged { hwnd: a, new: at, old: at, internal: false });
        drag_to(&mut w, &mut service, b, Rect { bottom: grabbed.bottom + 30, ..grabbed });
        assert!(!service.is_behind());
        assert_eq!(grabbed_tile.bottom + 30, tile(&service, b).bottom);
        close([a, b, c]);
    }

    /// A move that comes too soon after the last waits, and is not lost: the next frame applies it,
    /// and so does the drop, Esc's included.
    #[test]
    fn no_move_of_the_dragged_window_is_lost() {
        let (mut w, mut service, [a, b, c]) = three_tiled(true);
        let grabbed_tile = tile(&service, b);
        service.handle(&mut w, &Event::MoveSizeStart(b));
        let grabbed = w.position(b);
        drag_to(&mut w, &mut service, b, Rect { bottom: grabbed.bottom + 20, ..grabbed });
        drag_to(&mut w, &mut service, b, Rect { bottom: grabbed.bottom + 50, ..grabbed });
        assert!(service.is_behind());
        assert_eq!(grabbed_tile.bottom + 20, tile(&service, b).bottom);
        assert!(service.catch_up(&mut w) && !service.is_behind());
        assert_eq!(grabbed_tile.bottom + 50, tile(&service, b).bottom);
        // Esc: the system puts the window back where it was grabbed. That move waits as well.
        drag_to(&mut w, &mut service, b, grabbed);
        assert!(service.is_behind());
        service.handle(&mut w, &Event::MoveSizeEnd(b));
        assert!(!service.is_behind());
        assert_eq!(grabbed_tile, tile(&service, b));
        service.update_layout(&mut w);
        assert_eq!(tile(&service, c), visible_frame(c), "Esc leaves nothing behind");
        close([a, b, c]);
    }

    /// Every window as its tile says, the one held included: nothing is left behind.
    fn at_their_tiles(service: &Service, windows: [WindowId; 3]) -> bool {
        windows.iter().all(|&h| visible_frame(h) == tile(service, h))
    }

    /// A seam taken hold of follows the cursor frame by frame, gaps or none: the window on either side
    /// of it moves in the same update, and nothing is animated or left behind. Let go, it stays.
    #[test]
    fn a_seam_held_moves_both_sides_at_once() {
        for snapped in [true, false] {
            let (mut w, mut service, [a, b, c]) = three_tiled(snapped);
            let (left, right) = (tile(&service, a), tile(&service, b));
            let at = Point::new(left.right, left.center().y);
            assert!(service.grab_seam(a, Point::new(1, 0), at));
            for dx in [30, 60, -20, 45, 45] {
                assert!(service.drag_seam(&mut w, Point::new(at.x + dx, at.y + 7)));
                assert_eq!((left.right + dx, right.left + dx), (visible_frame(a).right, visible_frame(b).left), "snapped {snapped}");
                assert!(at_their_tiles(&service, [a, b, c]) && !w.is_animating());
                assert_eq!((left.top, left.bottom), (tile(&service, a).top, tile(&service, a).bottom), "only along the seam");
            }
            service.let_go_seam(&mut w, Some(Point::new(at.x + 50, at.y)));
            assert_eq!((None, left.right + 50, right.left + 50), (service.held_seam(), visible_frame(a).right, visible_frame(c).left));
            assert!(at_their_tiles(&service, [a, b, c]) && !service.drag_seam(&mut w, at), "let go");
            close([a, b, c]);
        }
    }

    /// Taken hold of at a corner, both seams there move: the one between the columns and the one
    /// between the two windows of the column.
    #[test]
    fn a_corner_moves_two_seams() {
        let (mut w, mut service, [a, b, c]) = three_tiled(false);
        let (left, top, below) = (tile(&service, a), tile(&service, b), tile(&service, c));
        let at = Point::new(top.left, top.bottom);
        assert!(service.grab_seam(b, Point::new(-1, 1), at));
        service.drag_seam(&mut w, Point::new(at.x - 40, at.y + 30));
        assert_eq!([left.right - 40, top.left - 40, below.left - 40], [tile(&service, a).right, tile(&service, b).left, tile(&service, c).left]);
        assert_eq!([top.bottom + 30, below.top + 30], [tile(&service, b).bottom, tile(&service, c).top]);
        assert!(at_their_tiles(&service, [a, b, c]));
        service.let_go_seam(&mut w, None);
        close([a, b, c]);
    }

    /// Edges on the border of the work area are no seams, nor is anything on a window that is not
    /// tiled, though it lies over a seam: a press there is the system's.
    #[test]
    fn only_seams_between_tiles_are_taken() {
        for snapped in [true, false] {
            let (mut w, mut service, [a, b, c]) = three_tiled(snapped);
            let floating = hidden_window(Rect::new(400, 300, 900, 700));
            w.windows.insert(floating, crate::world::Win { position: win::rect(floating).unwrap(), state: WinState::Restored, topmost: false });
            let (grips, left) = (service.grips(&w), tile(&service, a));
            let seam = Point::new(left.right, left.center().y);
            assert_eq!(Some((a, Point::new(1, 0))), crate::keys::seam_at(&grips, a, seam));
            // Clicking the desktop gap between tiles (under == 0) also grabs the seam cleanly.
            let mid_gap = Point::new((left.right + tile(&service, b).left) / 2, left.center().y);
            assert!(crate::keys::seam_at(&grips, 0, mid_gap).is_some(), "snapped {snapped}");
            assert_eq!(None, crate::keys::seam_at(&grips, a, Point::new(left.left, left.center().y)), "the left border");
            assert_eq!(None, crate::keys::seam_at(&grips, a, Point::new(left.center().x, left.top)), "the top border");
            assert_eq!(None, crate::keys::seam_at(&grips, b, Point::new(tile(&service, b).right - 1, 200)), "the right border");
            assert_eq!(None, crate::keys::seam_at(&grips, floating, seam), "a window over the seam");
            assert!(!service.grab_seam(floating, Point::new(1, 0), seam));
            unsafe { DestroyWindow(floating as _) };
            close([a, b, c]);
        }
    }

    /// Esc puts every tile back where it was when the seam was taken hold of, however far it went.
    #[test]
    fn esc_restores_the_layout() {
        let (mut w, mut service, [a, b, c]) = three_tiled(false);
        let before = [a, b, c].map(|h| tile(&service, h));
        let at = tile(&service, b).center();
        let at = Point::new(at.x, tile(&service, b).bottom);
        assert!(service.grab_seam(b, Point::new(0, 1), at));
        for dy in [50, 120, 90, -70] {
            service.drag_seam(&mut w, Point::new(at.x, at.y + dy));
        }
        assert_ne!(before, [a, b, c].map(|h| tile(&service, h)));
        service.let_go_seam(&mut w, None);
        assert_eq!((before, None), ([a, b, c].map(|h| tile(&service, h)), service.held_seam()));
        assert!(at_their_tiles(&service, [a, b, c]));
        close([a, b, c]);
    }

    /// Cross-monitor drag: dragging a tiled window onto a second display previews its drop without
    /// Shift, transfers cleanly on drop, and leaves the origin display untouched if cancelled (Esc).
    #[test]
    fn cross_monitor_drag_previews_transfers_and_respects_esc() {
        let left_area = Rect::new(0, 0, 1600, 1000);
        let right_area = Rect::new(1600, 0, 3200, 1000);
        let d1 = Display { name: "D1".into(), id: "d1".into(), label: String::new(), bounds: left_area, work_area: left_area, scaling: 1.0, refresh_rate: 1, primary: true };
        let d2 = Display { name: "D2".into(), id: "d2".into(), label: String::new(), bounds: right_area, work_area: right_area, scaling: 1.0, refresh_rate: 1, primary: false };
        let settings = Settings { native_snap: true, layout: "Classic".into(), group_similar_windows: false, delay_reposition: true, ..Settings::default() };
        let mut w = World::new();
        w.windows.clear();
        w.displays = vec![d1.clone(), d2.clone()];
        let mut s1 = Service::new(&mut w, d1, &settings);
        let mut s2 = Service::new(&mut w, d2, &settings);
        let rules = layout::Rules::built_in("Classic");
        (s1.backend.rules, s1.backend.layout) = (rules.clone(), rules.hints(left_area, 1.0));
        (s2.backend.rules, s2.backend.layout) = (rules.clone(), rules.hints(right_area, 1.0));
        s1.ensure_desktop(w.vd.current);
        s2.ensure_desktop(w.vd.current);
        s1.start();
        s2.start();
        let mut programs = HashMap::new();
        let a = open(&mut w, &mut s1, &mut programs, "a");
        let b = open(&mut w, &mut s1, &mut programs, "b");
        let c = open(&mut w, &mut s2, &mut programs, "c");
        // Verify cross-monitor preview on display 2 without Shift (and display 1 keeps `a` intact!).
        let target_pt = Point::new(right_area.left + 120, right_area.center().y);
        let preview = s2.aim_incoming(&w, a, None, target_pt);
        assert!(preview.is_some(), "target display should preview incoming tiled window without Shift");
        assert!(s1.has_window(a), "origin display keeps window until drop");
        // Transfer on drop: origin releases `a` and target tiles it alongside `c`.
        let original = s1.release_to_other_display(a);
        s2.accept_from_other_display(&mut w, a, target_pt, original);
        s1.update_layout(&mut w);
        s2.update_layout(&mut w);
        assert!(!s1.has_window(a) && s1.has_window(b));
        assert!(s2.has_window(a) && s2.has_window(c));
        assert_eq!(left_area, tile(&s1, b), "remaining window on origin expands to fill display");
        close([a, b, c]);
    }

    /// Pausing tiling stops all automatic registration, discovery, and focus-driven z-order changes.
    #[test]
    fn paused_tiling_leaves_windows_alone() {
        let (mut w, mut service, [a, b, c]) = three_tiled(false);
        service.stop(&mut w);
        assert!(!service.active);
        let extra = hidden_window(Rect::offset_and_size(200, 200, 400, 300));
        w.windows.insert(extra, crate::world::Win { position: win::rect(extra).unwrap(), state: WinState::Restored, topmost: false });
        service.window_added(&mut w, extra, false);
        assert!(!service.has_window(extra), "new window must not be tiled while paused");
        assert!(!service.discover_windows(&mut w), "discover_windows must be a no-op while paused");
        service.dirty = false;
        service.got_focus(&mut w, a);
        assert!(!service.dirty, "got_focus must not act while paused");
        close([a, b, c, extra]);
    }

    /// Floating a window centers it inside the current display's work area (never teleporting to
    /// another monitor or letting its titlebar clip under a top taskbar).
    #[test]
    fn floating_stays_inside_current_display_work_area() {
        let bounds = Rect::new(1920, 0, 3840, 1080);
        let work_area = Rect::new(1920, 48, 3840, 1040);
        let display = Display { name: "D2".into(), id: "d2".into(), label: String::new(), bounds, work_area, scaling: 1.0, refresh_rate: 1, primary: false };
        let mut w = World::new();
        w.windows.clear();
        w.displays = vec![display.clone()];
        let settings = Settings { layout: "Classic".into(), animate_window_movement: false, ..Settings::default() };
        let mut service = Service::new(&mut w, display, &settings);
        service.ensure_desktop(w.vd.current);
        service.start();
        let hwnd = hidden_window(Rect::offset_and_size(2000, 100, 500, 400));
        w.windows.insert(hwnd, crate::world::Win { position: win::rect(hwnd).unwrap(), state: WinState::Restored, topmost: false });
        service.window_set.insert(hwnd);
        // Simulate an oversized pre-tiling rect from a different monitor.
        service.backend.set_original_position(hwnd, Rect::offset_and_size(100, 100, 2400, 1400));
        service.window_floated(&mut w, hwnd);
        let pos = w.position(hwnd);
        assert!(pos.left >= work_area.left && pos.top >= work_area.top && pos.right <= work_area.right && pos.bottom <= work_area.bottom, "{pos:?} outside {work_area:?}");
        close([hwnd]);
    }

    const RESIZE: f64 = 1.0 / 12.0;

    fn tiles_len(service: &Service, desktop: DesktopId) -> usize {
        let tree = service.backend.tree(desktop).unwrap();
        tree.windows(tree.root).len()
    }
}
