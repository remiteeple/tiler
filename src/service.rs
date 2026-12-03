//! Keeps the windows of one display tiled.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use regex_lite::Regex;

use crate::flex::Grow;
use crate::geom::{Point, Rect};
use crate::segments::Segments;
use crate::settings::Settings;
use crate::tree::{Direction, WindowId, Kind, NodeId, Orientation};
use crate::platform::{window as win, Display, WinState};
use crate::layout::{self, Area, Grouping};
use crate::ui::{Bar, Tab};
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

/// An ignore-list entry: an exact name or a regular expression, case-insensitive.
struct Matcher {
    pattern: String,
    regex: Option<Regex>,
    by_class: bool,
}

impl Matcher {
    fn new(pattern: &str, by_class: bool) -> Self {
        let regex = if pattern.is_empty() { None } else { Regex::new(&format!("(?i){pattern}")).ok() };
        Matcher { pattern: pattern.to_string(), regex, by_class }
    }

    fn matches(&self, hwnd: WindowId) -> bool {
        let input = if self.by_class { win::class_name(hwnd) } else { win::process_name(hwnd) };
        input.eq_ignore_ascii_case(&self.pattern) || self.regex.as_ref().is_some_and(|r| r.is_match(&input))
    }
}

pub struct Service {
    pub display: Display,
    backend: TilingWorkspace,
    /// Every window we know about, tiled or not.
    window_set: HashSet<WindowId>,
    /// Windows the user (or a failed placement) took out of the tiling.
    floating: HashSet<WindowId>,
    /// Windows the ignore lists keep out of it.
    ignored: HashSet<WindowId>,
    /// Windows the user is dragging; these are left alone.
    ignore_reposition: HashSet<WindowId>,
    saved_locations: HashMap<WindowId, SavedLocation>,
    pub active: bool,
    pub dirty: bool,
    interaction: Interaction,
    allocate_new_panel_space: bool,
    auto_split_count: usize,
    delay_reposition: bool,
    auto_float_new_windows: bool,
    float_games: bool,
    animate: bool,
    show_focus: bool,
    window_padding: i32,
    panel_height: i32,
    /// The name of the layout new windows are placed by.
    layout: String,
    matchers: Vec<Matcher>,
    /// The ways there are to split a display up, which `next_segmentation` goes through.
    segmentations: Vec<Segments>,
    /// Windows that appeared since the last layout; these are placed without animation.
    new_windows: HashSet<WindowId>,
    /// Where the window being dragged would land.
    pub preview: Option<Rect>,
    /// Where that drop would send the windows it displaces.
    affected: Vec<Rect>,
    /// New windows join a tiled window of the same program, in this way.
    group_similar: bool,
    group_mode: Grouping,
    /// The window of a tab that was carried off its bar; until it is dropped it has no tab.
    torn: Option<WindowId>,
    last_update_layout: Option<Instant>,
    last_placement_failed: Option<Instant>,
    last_position_changed: Option<Instant>,
    /// Where the cursor and the window were when the user grabbed it.
    grab: Option<(Point, Rect)>,
    /// The cursor has been away from the screen edges during this drag (see `edge_area`).
    edge_armed: bool,
    /// A resize drag hit a limit of the layout: the cursor is confined to this.
    clip: Option<Rect>,
    /// Where the cursor last was with the drop preview that is shown, if that is a place among the
    /// tiles. The preview holds until the cursor is clear of there (see `holds`), and there is where
    /// the drop happens: what is dropped lands where the preview is.
    aimed_at: Option<Point>,
    /// Since when the drop preview has been what it is.
    aimed_since: Option<Instant>,
    /// How long the cursor rests at the edge of a window before a place beside it is offered.
    split_delay: Duration,
    /// The edge the cursor is resting at (by where the dragged window would go) and since when.
    resting: Option<(Rect, Instant)>,
    /// Whether the preview worked out last, and the one that is shown, put the window beside another.
    aim_beside: bool,
    aimed_beside: bool,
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

/// Which of the two things a drop at the edge of a window could mean is offered: a place `beside`
/// that window, or what the middle of it means (`plain`: the two trade places). Beside is offered
/// once the cursor has rested at that edge for `delay`; `resting` keeps which edge (by where the
/// dragged window would go) and since when. True with a preview that is the `beside` one.
fn offered(beside: Option<Preview>, plain: Option<Preview>, resting: &mut Option<(Rect, Instant)>, delay: Duration, now: Instant) -> (Option<Preview>, bool) {
    // Not at an edge, or no room beside: nothing to wait for.
    let Some(rect) = beside.as_ref().map(|preview| preview.rect).filter(|_| beside != plain) else {
        *resting = None;
        return (plain, false);
    };
    let since = resting.filter(|(edge, _)| *edge == rect).map_or(now, |(_, since)| since);
    *resting = Some((rect, since));
    // Where trading places is not to be had, beside is all a drop there can mean.
    if plain.is_none() || now.duration_since(since) >= delay { (beside, true) } else { (plain, false) }
}

fn within(last: Option<Instant>, duration: Duration) -> bool {
    last.is_some_and(|t| t.elapsed() <= duration)
}

fn reason(e: Error) -> Option<TilingError> {
    match e {
        Error::Tiling(r) => Some(r),
        Error::NoPlacement => Some(TilingError::NoValidPlacementExists),
        Error::Unsatisfiable => Some(TilingError::Failed),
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
            ignore_reposition: HashSet::new(),
            saved_locations: HashMap::new(),
            active: false,
            dirty: true,
            interaction: Interaction::None,
            allocate_new_panel_space: true,
            auto_split_count: 100,
            delay_reposition: false,
            auto_float_new_windows: false,
            float_games: false,
            animate: false,
            show_focus: false,
            window_padding: 0,
            panel_height: 0,
            layout: String::new(),
            matchers: Vec::new(),
            segmentations: Vec::new(),
            new_windows: HashSet::new(),
            preview: None,
            affected: Vec::new(),
            group_similar: false,
            group_mode: Grouping::Panel,
            torn: None,
            last_update_layout: None,
            last_placement_failed: None,
            last_position_changed: None,
            edge_armed: false,
            grab: None,
            clip: None,
            aimed_at: None,
            aimed_since: None,
            split_delay: Duration::ZERO,
            resting: None,
            aim_beside: false,
            aimed_beside: false,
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
        self.allocate_new_panel_space = settings.allocate_new_panel_space;
        self.auto_split_count = settings.auto_split_count.max(1) as usize;
        self.animate = settings.animate_window_movement;
        self.show_focus = settings.show_focus;
        self.panel_height = settings.panel_height;
        self.layout = settings.layout.clone();
        self.reload_layout();
        self.segmentations = settings.segmentations.clone();
        let segments = settings.segments();
        if segments != self.backend.segments {
            // Split up another way: every desktop is, and its windows are put in afresh.
            self.backend.segments = segments;
            for desktop in self.backend.desktops() {
                self.backend.segment(desktop, segments, self.auto_split_count);
            }
        }
        self.delay_reposition = settings.delay_reposition;
        self.split_delay = Duration::from_millis(settings.split_delay.max(0) as u64);
        // Re-tiling during the drag would move the drop zones under the cursor.
        self.backend.drop_zones = settings.delay_reposition;
        self.auto_float_new_windows = settings.auto_float_new_windows;
        if settings.float_games != self.float_games {
            // The games that are open change sides with the setting.
            let games: Vec<WindowId> = self.window_set.iter().copied().filter(|&h| win::is_game(h)).collect();
            for hwnd in games {
                if settings.float_games {
                    self.floating.insert(hwnd);
                } else {
                    self.floating.remove(&hwnd);
                }
            }
        }
        self.float_games = settings.float_games;
        (self.group_similar, self.group_mode) = (settings.group_similar_windows, settings.group_mode);
        self.backend.scale = self.display.scaling;
        self.window_padding = settings.window_padding;
        self.backend.auto_collapse = settings.auto_collapse_panels;
        self.matchers = (settings.process_ignore_list.iter().map(|p| Matcher::new(p, false)))
            .chain(settings.class_ignore_list.iter().map(|p| Matcher::new(p, true)))
            .collect();
        self.ignored = self.window_set.iter().copied().filter(|&h| self.is_ignored(h)).collect();
        self.restyle_panels();
        self.refresh(w);
    }

    /// The area the cursor asks for by being at an edge of this display. A drag that begins at an
    /// edge (by a title bar at the top of the screen, say) is not a throw at that edge: an edge counts
    /// once the cursor has been away from the edges.
    fn edge_area(&mut self) -> Option<Area> {
        let area = Area::at_edge(win::cursor(), self.display.bounds, self.display.work_area, (16.0 * self.display.scaling) as i32);
        self.edge_armed |= area.is_none();
        area.filter(|_| self.edge_armed)
    }

    fn is_ignored(&self, hwnd: WindowId) -> bool {
        self.matchers.iter().any(|m| m.matches(hwnd))
    }

    /// The gap between windows, in pixels.
    fn panel_spacing(&self) -> i32 {
        (self.window_padding as f64 * self.display.scaling) as i32
    }

    /// The strip above each nested panel that holds its bar.
    fn panel_padding(&self) -> Rect {
        Rect::new(0, ((self.panel_height + self.window_padding) as f64 * self.display.scaling) as i32, 0, 0)
    }

    fn style_parent(&mut self, node: NodeId) {
        let (spacing, padding) = (self.panel_spacing(), self.panel_padding());
        let Some(tree) = self.backend.tree_of(node) else { return };
        if let Some(parent) = tree.parent(node) {
            let p = tree.node_mut(parent);
            (p.spacing, p.padding) = (spacing, padding);
        }
    }

    /// The display changed size, scaling or work area.
    pub fn set_display(&mut self, display: Display) {
        self.display = display;
        self.backend.scale = self.display.scaling;
        self.backend.layout = self.backend.rules.hints(self.display.work_area, self.display.scaling);
        self.restyle_panels();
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

    /// Re-applies spacing to every panel, after a settings or DPI change.
    fn restyle_panels(&mut self) {
        let (spacing, padding) = (self.panel_spacing(), self.panel_padding());
        for tree in self.backend.trees_mut() {
            for node in tree.nodes(tree.root) {
                if tree.is_panel(node) {
                    let p = tree.node_mut(node);
                    (p.spacing, p.padding) = (spacing, padding);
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

    /// Stops tiling and puts the windows back where they were before they were tiled.
    pub fn stop(&mut self, w: &mut World) {
        self.active = false;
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

    /// Whether the window could be tiled at all, whatever the user and the lists have said about it.
    fn tileable(&self, w: &World, hwnd: WindowId) -> bool {
        let Some(window) = w.windows.get(&hwnd) else { return false };
        let on_this_display = || {
            let center = window.position.center();
            self.display.bounds.contains(center) || !w.displays.iter().any(|d| d.name != self.display.name && d.bounds.contains(center))
        };
        !window.topmost
            && on_this_display()
            && win::can_resize(hwnd)
            && win::can_move(hwnd)
            && !w.vd.is_pinned(hwnd)
    }

    fn ensure_desktop(&mut self, desktop: DesktopId) {
        if self.backend.tree(desktop).is_none() {
            let _ = self.backend.register_desktop(desktop, self.display.work_area, self.backend.layout.orientation);
            // Styled from the start: the panels that are made in it (its segments) take after it.
            let (spacing, padding) = (self.panel_spacing(), self.panel_padding());
            if let Some(tree) = self.backend.tree_mut(desktop) {
                let root = tree.node_mut(tree.root);
                (root.spacing, root.padding) = (spacing, padding);
            }
        }
    }

    /// Adds the window to the tree of its desktop, next to that desktop's focused window.
    fn register(&mut self, w: &World, hwnd: WindowId) -> Result<NodeId, Error> {
        let desktop = w.vd.window_desktop(hwnd).ok_or(Error::InvalidWindow)?;
        self.ensure_desktop(desktop);
        // With a window of the same program if that is wanted, the first of them that has room for it;
        // otherwise where the layout policy says.
        // Free space first: a window that could fill it does not go and share another window's tile.
        let free = self.backend.tree(desktop).is_some_and(|tree| tree.nodes(tree.root).into_iter().any(|n| tree.is_placeholder(n)));
        let app = Some(win::process_name(hwnd)).filter(|app| self.group_similar && !app.is_empty() && !free);
        let alike: Vec<NodeId> = app.zip(self.backend.tree(desktop)).map_or(Vec::new(), |(app, tree)| {
            tree.windows(tree.root).into_iter().filter(|&n| tree.hwnd(n).is_some_and(|other| other != hwnd && win::process_name(other) == app)).collect()
        });
        let stacked = self.group_mode == Grouping::Stack;
        let grouped = alike.into_iter().find_map(|like| self.backend.register_window_with(hwnd, like, stacked, w.position(hwnd)).ok());
        let node = match grouped {
            Some(node) => node,
            None => self.backend.register_window(hwnd, Some(desktop), w.position(hwnd), self.auto_split_count)?,
        };
        crate::info!("Tiling window {hwnd:08x} ({})", win::process_name(hwnd));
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

    fn placement_failed(&mut self, w: &mut World, reason: TilingError, source: Option<WindowId>) {
        crate::info!("Tiling failed: {} (window {source:x?})", reason.text());
        if let (TilingError::NoValidPlacementExists, Some(hwnd)) = (reason, source) {
            self.floating.insert(hwnd);
            self.window_floated(w, hwnd);
        }
        w.failures.push(reason);
    }

    /// Gives a window that left the tiling a sensible size in the middle of its display.
    fn window_floated(&mut self, w: &mut World, hwnd: WindowId) {
        let original = self.backend.original_position(hwnd).unwrap_or_else(|| {
            let screen = self.display.work_area.size();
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
        let center = original.center();
        let Some(bounds) = w.displays.iter().find(|d| d.bounds.contains(center)).or(w.primary_display()).map(|d| d.bounds) else { return };
        let centered = Rect::offset_and_size(
            bounds.left + bounds.width() / 2 - original.width() / 2,
            bounds.top + bounds.height() / 2 - original.height() / 2,
            original.width(),
            original.height(),
        );
        w.set_position(hwnd, centered, false);
        win::force_activate(hwnd);
    }

    fn window_added(&mut self, w: &mut World, hwnd: WindowId, existed_at_startup: bool) {
        self.window_set.insert(hwnd);
        if !existed_at_startup {
            self.new_windows.insert(hwnd);
        }
        if self.is_ignored(hwnd) {
            self.ignored.insert(hwnd);
        }
        // A dialog or a tool window of another window is left where its program puts it, and so is a
        // game; like any floating window it can still be tiled by hand.
        if self.auto_float_new_windows && !existed_at_startup || win::is_dialog(hwnd) || self.float_games && win::is_game(hwnd) {
            self.floating.insert(hwnd);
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
        if let Some(saved) = self.saved_locations.remove(&hwnd) {
            self.backend.tidy(saved.parent); // closed while it was minimised
        }
        if self.ignore_reposition.contains(&hwnd) {
            self.end_interaction(hwnd); // gone in the middle of a drag
        }
        self.new_windows.remove(&hwnd);
        if self.backend.has_window(hwnd) {
            self.unregister(hwnd, true);
        }
        self.backend.forget_window(hwnd);
        self.floating.remove(&hwnd);
        self.ignored.remove(&hwnd);
        self.window_set.remove(&hwnd);
    }

    /// Picks up windows that became manageable without telling anyone. Returns whether any were found.
    pub fn discover_windows(&mut self, w: &mut World) -> bool {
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
        // Half a frame: a whole one would drop every other update that arrives at the refresh rate.
        let frame = Duration::from_secs_f64(0.5 / self.display.refresh_rate as f64);
        if self.interaction != Interaction::None && within(self.last_update_layout, frame) {
            return;
        }
        self.last_update_layout = Some(Instant::now());
        let desktop = w.vd.current;
        self.update_tree(w, desktop);
        let Some(tree) = self.backend.tree(desktop) else { return };
        let smooth = self.animate && self.interaction != Interaction::Resizing;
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
                w.set_position(hwnd, target, smooth && !self.new_windows.contains(&hwnd));
            }
        }
        self.new_windows.clear();
    }

    // ---- overlay ----

    /// The bars to draw: one above every nested panel of the current desktop, with a tab per child.
    pub fn bars(&self, w: &World) -> Vec<Bar> {
        let Some(tree) = self.backend.tree(w.vd.current).filter(|_| self.active) else { return Vec::new() };
        let focused_path = self.backend.focus(w.vd.current).map(|f| tree.path_to_root(f)).unwrap_or_default();
        let height = (self.panel_height as f64 * self.display.scaling) as i32;
        let panels = tree.nodes(tree.root).into_iter().skip(1).filter(|&n| tree.is_panel(n) && height > 0);
        panels
            .map(|panel| {
                let (r, p) = (tree.computed_rect(panel), tree.node(panel));
                let (inset, top) = (p.spacing / 2, r.top - p.padding.top + p.spacing / 2);
                let tabs = tree.children(panel).iter().filter(|&&c| !tree.is_placeholder(c) && (self.torn.is_none() || tree.hwnd(c) != self.torn));
                let tabs = tabs.map(|&child| {
                    let windows = tree.windows(child);
                    let mut title = windows.first().and_then(|&n| tree.hwnd(n)).map(win::title).unwrap_or_default();
                    if windows.len() > 1 {
                        title = format!("[{}] {title}", windows.len());
                    }
                    Tab { node: child, title, window: windows.first().and_then(|&n| tree.hwnd(n)), active: focused_path.contains(&child) }
                });
                Bar { panel, rect: Rect::new(r.left + inset, top, r.right - inset, top + height), scale: self.display.scaling, tabs: tabs.collect() }
            })
            // (A segment that is nothing but free places has no windows to name.)
            .filter(|bar: &Bar| !bar.tabs.is_empty())
            .collect()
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

    /// The slots reserved in new panels: empty space a window can be dropped into.
    pub fn placeholders(&self, w: &World) -> Vec<Rect> {
        let Some(tree) = self.backend.tree(w.vd.current).filter(|_| self.active) else { return Vec::new() };
        let dragging = self.interaction == Interaction::Moving || self.preview.is_some();
        // Not the free space at the top level: that is simply where nothing is tiled. A segment that
        // is free is desktop too, and shown while something is dragged that could go there.
        let reserved = |n: &NodeId| {
            tree.is_placeholder(*n) && tree.parent(*n).is_some_and(|panel| if tree.keeps_slots(panel) { dragging } else { panel != tree.root })
        };
        tree.nodes(tree.root).into_iter().filter(reserved).map(|n| tree.computed_rect(n)).collect()
    }

    /// Shows what a drop would do, or nothing.
    fn show(&mut self, preview: Option<Preview>) {
        let (rect, others) = preview.map(|p| (p.rect, p.others)).unzip();
        if rect != self.preview {
            self.aimed_since = Some(Instant::now());
        }
        (self.preview, self.affected) = (rect, others.unwrap_or_default());
    }

    /// Shows what a drop at the cursor would do. From one place among the tiles to the next the
    /// preview holds for a few pixels (see `holds`); an edge of the screen and free space are taken
    /// at their word, as the drop takes them.
    fn aim_at(&mut self, preview: Option<Preview>, at_edge: bool) {
        let (cursor, rect) = (win::cursor(), preview.as_ref().map(|p| p.rect));
        if !at_edge && holds(self.preview, rect, self.aimed_at, cursor, (STEADY as f64 * self.display.scaling) as i32) {
            return;
        }
        // Here is where this preview is true, others and all: the drop is made from here.
        (self.aimed_at, self.aimed_beside) = (rect.filter(|_| !at_edge).map(|_| cursor), self.aim_beside);
        self.show(preview);
    }

    /// Where the drop that is being previewed would send the windows it displaces, once the preview
    /// has stayed put for a moment: while the cursor travels, only the place itself is shown.
    pub fn affected(&self) -> &[Rect] {
        if self.preview.is_some() && self.aimed_since.is_some_and(|since| since.elapsed() >= SETTLED) { &self.affected } else { &[] }
    }

    /// Every tile and every free space of the current desktop, while something is being dragged.
    pub fn tiles(&self, w: &World) -> Vec<Rect> {
        let dragging = self.interaction == Interaction::Moving || self.preview.is_some();
        let Some(tree) = self.backend.tree(w.vd.current).filter(|_| self.active && dragging) else { return Vec::new() };
        let tile = |n: &NodeId| tree.is_window(*n) || tree.is_placeholder(*n) && tree.parent(*n) == Some(tree.root);
        tree.nodes(tree.root).into_iter().filter(tile).map(|n| tree.computed_rect(n)).collect()
    }

    /// A tab was carried off its bar: from here on its window is dragged like any other.
    pub fn tear_off(&mut self, hwnd: WindowId) {
        (self.torn, self.preview) = (Some(hwnd), None);
    }

    /// A tab is being dragged, or the bar itself (`tab` is none): show where it would land. On the
    /// bar a tab moves among its neighbours (`to` is the place); off it, it goes wherever the cursor
    /// is, like a dragged window. The bar takes its whole panel along, and the outline takes in all of it.
    pub fn preview_bar_drag(&mut self, panel: NodeId, tab: Option<NodeId>, to: Option<usize>) {
        let preview = match (tab, to) {
            (Some(tab), Some(place)) => self.backend.preview_reorder(tab, place),
            _ => self.backend.preview_move_node(tab.unwrap_or(panel), win::cursor(), !win::is_shift_down()),
        };
        self.show(preview);
    }

    /// The drag ended: do what the preview showed.
    pub fn drop_bar_drag(&mut self, w: &mut World, panel: NodeId, tab: Option<NodeId>, to: Option<usize>) {
        self.preview = None;
        let node = tab.unwrap_or(panel);
        let result = match (tab, to) {
            (Some(tab), Some(place)) => self.backend.reorder(tab, place),
            _ => self.backend.move_node(node, win::cursor(), !win::is_shift_down()),
        };
        match result {
            Ok(()) => {
                self.style_parent(node);
                self.invalidate();
                // Focus only now: activating a window in the middle of the drag could take the mouse away from the bar.
                if tab.is_some() {
                    self.focus_node(node);
                }
            }
            // A panel put down on its own windows stays where it is, as its outline showed.
            Err(Error::Tiling(TilingError::CausesRecursiveNesting)) => {}
            Err(e) => {
                if let Some(reason) = reason(e) {
                    self.placement_failed(w, reason, None);
                }
            }
        }
    }

    fn node_windows(&mut self, node: NodeId) -> Vec<WindowId> {
        let Some(tree) = self.backend.tree_of(node) else { return Vec::new() };
        tree.windows(node).into_iter().filter_map(|n| tree.hwnd(n)).collect()
    }

    /// A tab was clicked: focus what it stands for.
    pub fn focus_node(&mut self, node: NodeId) {
        if let Some(&hwnd) = self.node_windows(node).first() {
            if win::force_activate(hwnd) {
                self.backend.set_focus_window(hwnd);
            }
            self.invalidate();
        }
    }

    pub fn close_node(&mut self, node: NodeId) {
        self.node_windows(node).into_iter().for_each(win::close);
    }

    pub fn owns(&self, node: NodeId) -> bool {
        self.backend.contains(node)
    }

    /// The window a tab stands for, if it is a single window.
    pub fn node_window(&mut self, node: NodeId) -> Option<WindowId> {
        match self.node_windows(node).as_slice() {
            &[hwnd] => Some(hwnd),
            _ => None,
        }
    }

    /// Makes `node` the target of the next command, as if it had focus. False if it no longer exists.
    pub fn select_node(&mut self, node: NodeId) -> bool {
        let attached = self.backend.tree_of(node).is_some_and(|t| t.is_attached(node));
        if attached {
            self.backend.set_focus(node);
        }
        attached
    }

    /// The commands that would currently do something, for the hint popup.
    pub fn available_actions(&self, w: &World) -> Vec<crate::keys::Action> {
        use crate::keys::Action::*;
        let mut out = Vec::new();
        let focused = self.backend.focus(w.vd.current);
        let tree = self.backend.tree(w.vd.current);
        if let (Some(node), Some(tree)) = (focused, tree) {
            if !tree.path_to_root(node).iter().any(|&n| tree.is_stack(n)) {
                out.extend([CreateVerticalPanel, CreateHorizontalPanel, CreateStackPanel]);
            }
            if tree.parent(node).is_some_and(|p| p != tree.root) {
                out.push(PullWindowUp);
            }
        }
        if w.focused.is_some() {
            out.push(ToggleFloatingMode);
        }
        let directions = [Direction::Left, Direction::Up, Direction::Right, Direction::Down];
        let possible: Vec<Direction> = directions.into_iter().filter(|&d| self.can_move_focus(w, d)).collect();
        out.extend(possible.iter().map(|&d| MoveFocus(d)));
        out.extend(possible.iter().map(|&d| Move(d)));
        out.extend(possible.iter().map(|&d| Swap(d)));
        if self.focused_window(w).is_some() {
            out.extend([IncreaseWidth, DecreaseWidth, IncreaseHeight, DecreaseHeight]);
        }
        out.extend([ShowDesktop, ToggleManager, Cancel]);
        out
    }

    // ---- events ----

    pub fn handle(&mut self, w: &mut World, event: &Event) {
        match *event {
            Event::Added(hwnd) => self.window_added(w, hwnd, false),
            Event::Removed(hwnd) => self.window_removed(hwnd),
            Event::StateChanged { hwnd, new, old } => self.state_changed(w, hwnd, new, old),
            Event::PositionChanged { hwnd, new, old } => self.position_changed(w, hwnd, new, old),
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
                    self.edge_area(); // armed from the start, unless that is at an edge
                }
            }
            Event::MoveSizeEnd(hwnd) => self.move_size_end(w, hwnd),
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
                self.refresh(w);
                self.invalidate();
            }
            Event::DisplaysChanged => {}
        }
    }

    fn got_focus(&mut self, w: &mut World, hwnd: WindowId) {
        if !self.backend.has_window(hwnd) {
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

    /// Puts a restored window back into the panel (and at the size) it had before.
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
                    // The saved rectangle is the window's; its share of the panel includes the gap.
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

    /// Drops the dragged window where the cursor is.
    fn do_window_move(&mut self, hwnd: WindowId, at: Point, beside: bool) -> Result<(), Error> {
        if self.backend.has_window(hwnd) {
            // As the preview had it: beside the window it is dropped on only if that was what was offered.
            self.backend.edge_drops = beside;
            let moved = self.backend.move_window(hwnd, at, !win::is_shift_down());
            self.backend.edge_drops = true;
            moved?;
            self.backend.set_focus_window(hwnd);
            if let Some((_, node)) = self.backend.find_window(hwnd) {
                self.style_parent(node); // the drop may have created a panel
            }
        }
        Ok(())
    }

    /// A drag is over, or its window is gone: nothing of it may linger, least of all the cursor clip.
    fn end_interaction(&mut self, hwnd: WindowId) {
        self.ignore_reposition.remove(&hwnd);
        (self.interaction, self.preview, self.grab, self.torn, self.aimed_at) = (Interaction::None, None, None, None, None);
        (self.resting, self.aim_beside, self.aimed_beside) = (None, false, false);
        if self.clip.take().is_some() {
            win::clip_cursor(None);
        }
    }

    fn move_size_end(&mut self, w: &mut World, hwnd: WindowId) {
        let moved = self.interaction == Interaction::Moving;
        // Where the preview that was shown was taken up: the drop is there, so that the two agree.
        let (at, beside) = (self.aimed_at.unwrap_or_else(win::cursor), self.aimed_beside);
        self.end_interaction(hwnd);
        if !self.active {
            return;
        }
        match self.edge_area().filter(|_| moved && self.window_set.contains(&hwnd)) {
            // The top edge maximises, as it always did.
            Some(Area::Full) => w.set_state(hwnd, WinState::Maximized),
            Some(area) => self.snap(w, hwnd, area),
            None if moved && self.backend.over_free_space(hwnd, win::cursor()) => self.let_go(w, hwnd),
            None if moved && !self.backend.has_window(hwnd) => {
                if win::is_shift_down() && self.joinable(w, hwnd) {
                    self.join(w, hwnd, at);
                }
            }
            None if moved && self.delay_reposition => {
                if let Some(reason) = self.do_window_move(hwnd, at, beside).err().and_then(reason) {
                    self.placement_failed(w, reason, Some(hwnd));
                }
            }
            None => {}
        }
        self.invalidate();
    }

    /// Thrown at a screen edge: the window is tiled on that side, whether it was tiled before or not.
    fn snap(&mut self, w: &mut World, hwnd: WindowId, area: Area) {
        self.floating.remove(&hwnd);
        self.ignored.remove(&hwnd);
        if !self.backend.has_window(hwnd) {
            self.detect_changes(w, hwnd);
        }
        if self.backend.has_window(hwnd) {
            match self.backend.snap_window(hwnd, area) {
                Ok(()) => {
                    self.backend.set_focus_window(hwnd);
                    self.restyle_panels();
                }
                Err(e) => {
                    if let Some(reason) = reason(e) {
                        self.placement_failed(w, reason, Some(hwnd));
                    }
                }
            }
        }
    }

    /// Dropped where nothing is tiled: the window leaves the tiling and stays there, at the size it
    /// had before it was tiled.
    fn let_go(&mut self, w: &mut World, hwnd: WindowId) {
        let (at, size) = (w.position(hwnd), self.backend.original_position(hwnd).map(|r| r.size()));
        self.floating.insert(hwnd);
        self.detect_changes(w, hwnd);
        let size = size.unwrap_or(at.size());
        // All of it on the display it was dropped on: its old size may be more than fits below the cursor.
        let area = w.displays.iter().find(|d| d.bounds.contains(at.center())).map_or(self.display.work_area, |d| d.work_area);
        let (left, top) = (at.left.clamp(area.left, (area.right - size.x).max(area.left)), at.top.clamp(area.top, (area.bottom - size.y).max(area.top)));
        w.set_position(hwnd, Rect::offset_and_size(left, top, size.x, size.y), false);
    }

    /// Splits the current desktop up the next way there is; after the last, not at all. Returns
    /// what that way is called.
    pub fn next_segmentation(&mut self, w: &mut World) -> String {
        let desktop = w.vd.current;
        self.ensure_desktop(desktop);
        let now = self.backend.tree(desktop).and_then(|tree| tree.segments);
        let next = match now.map(|now| self.segmentations.iter().position(|segments| *segments == now)) {
            None => self.segmentations.first(),
            Some(at) => at.and_then(|at| self.segmentations.get(at + 1)),
        };
        let next = next.copied();
        self.backend.segment(desktop, next, self.auto_split_count);
        self.refresh(w);
        self.invalidate();
        next.map_or("Not split up".to_string(), |segments| segments.label())
    }

    /// "Re-tile": looks at every window again. A desktop that is split up is split up afresh; one
    /// that is not gives up its free space.
    pub fn retile(&mut self, w: &mut World) {
        match self.backend.tree(w.vd.current).and_then(|tree| tree.segments) {
            Some(segments) => self.backend.segment(w.vd.current, Some(segments), self.auto_split_count),
            None => self.backend.fill_free_space(w.vd.current),
        }
        self.refresh(w);
        self.invalidate();
    }

    fn position_changed(&mut self, w: &mut World, hwnd: WindowId, new: Rect, old: Rect) {
        if !self.active || within(self.last_placement_failed, Duration::from_millis(100)) {
            return;
        }
        // A drop preview costs next to nothing and has to be where the cursor is. What moves other
        // windows (a resize, or tiling while the drag goes on) is paced.
        let previewing = self.interaction == Interaction::Moving && self.delay_reposition;
        let frame = Duration::from_secs_f64(0.5 / self.display.refresh_rate as f64);
        if self.interaction != Interaction::None && !previewing && within(self.last_position_changed, frame) {
            return;
        }
        self.last_position_changed = Some(Instant::now());
        if !self.ignore_reposition.contains(&hwnd) {
            // Not a drag: something else moved the window, perhaps the window itself because its
            // limits are no longer what we remember.
            win::invalidate(hwnd);
            self.detect_changes(w, hwnd);
            return;
        }
        if self.interaction == Interaction::Starting {
            self.interaction = if old.size() == new.size() { Interaction::Moving } else { Interaction::Resizing };
        }
        // Held against a screen edge, any window (tiled or not) previews where dropping it there
        // would snap it to.
        let edge = self.edge_area().filter(|_| self.interaction == Interaction::Moving);
        if edge.is_none() && self.backend.has_window(hwnd) {
            self.detect_changes(w, hwnd);
            if new == old {
                return;
            }
        }
        // Decided once per drag: a window pushed along by a resize must not count as moved.
        let moving = match self.interaction {
            Interaction::Moving => true,
            Interaction::Resizing => false,
            _ => new.size() == old.size(),
        };
        let tiled = self.backend.has_window(hwnd);
        if edge.is_some() || !tiled || moving && self.delay_reposition {
            // Nothing is laid out while this goes on: the tiles hold still until the drop.
            let preview = if moving { self.aim(w, hwnd, edge, win::is_shift_down()) } else { None };
            self.aim_at(preview, edge.is_some());
            return;
        }
        let result = if moving { self.do_window_move(hwnd, win::cursor(), true) } else { self.resize_dragged(w, hwnd, new) };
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

    /// Where the window being dragged would land if it were let go now, with Shift held or not.
    fn aim(&mut self, w: &World, hwnd: WindowId, edge: Option<Area>, shift: bool) -> Option<Preview> {
        self.aim_beside = false;
        if let Some(area) = edge {
            let tiled = Some(area).filter(|&a| a != Area::Full).and_then(|a| self.backend.preview_snap(hwnd, a));
            // A window that is not tiled yet: that part of the display, less the gap around a tile.
            let (r, gap) = (area.of(self.display.work_area), if area == Area::Full { 0 } else { self.panel_spacing() });
            return tiled.or(Some(Preview { rect: Rect::new(r.left + gap, r.top + gap, r.right - gap, r.bottom - gap), others: Vec::new() }));
        }
        let cursor = win::cursor();
        if !self.backend.has_window(hwnd) {
            // Not tiled: it goes wherever it is taken, unless Shift asks for a place among the tiles.
            return if shift && self.joinable(w, hwnd) { self.backend.preview_join(hwnd, w.vd.current, cursor) } else { None };
        }
        // Nothing over free space: dropped there, the window is simply let go.
        if !self.delay_reposition || self.backend.over_free_space(hwnd, cursor) {
            return None;
        }
        // At the edge of a window a drop could mean two things. Both are worked out; which is offered
        // depends on how long the cursor has rested at that edge (see `offered`).
        let previews = [true, false].map(|beside| {
            self.backend.edge_drops = beside;
            self.backend.preview_move(hwnd, cursor, !shift)
        });
        self.backend.edge_drops = true;
        let [beside, plain] = previews;
        let (preview, beside) = offered(beside, plain, &mut self.resting, self.split_delay, Instant::now());
        self.aim_beside = beside;
        preview
    }

    /// The cursor has rested at the edge of a window for as long as it takes, and no event says so:
    /// the place beside that window is offered now. True if what is shown changed.
    pub fn offer_split(&mut self, w: &World) -> bool {
        self.awaits_split() && self.resting.is_some_and(|(_, since)| since.elapsed() >= self.split_delay) && self.review_drag(w, win::is_shift_down())
    }

    /// Whether that is still to come: until it has, something has to keep looking (the frame timer).
    pub fn awaits_split(&self) -> bool {
        self.interaction == Interaction::Moving && !self.aimed_beside && self.resting.is_some()
    }

    /// Shift went down or up in the middle of a drag, and a drop means something else now: shows
    /// that at once, without waiting for the mouse to move. True if what is shown changed.
    pub fn review_drag(&mut self, w: &World, shift: bool) -> bool {
        let Some(&hwnd) = self.ignore_reposition.iter().next().filter(|_| self.interaction == Interaction::Moving) else { return false };
        let before = (self.preview, self.affected.clone());
        let edge = self.edge_area();
        let preview = self.aim(w, hwnd, edge, shift);
        self.show(preview);
        // Shift is meant: what it changes is shown at once, and dropped where the cursor is now.
        (self.aimed_at, self.aimed_beside) = (self.preview.filter(|_| edge.is_none()).map(|_| win::cursor()), self.aim_beside);
        before != (self.preview, self.affected.clone())
    }

    /// Whether the user is moving a window about right now.
    pub fn is_dragging(&self) -> bool {
        self.interaction == Interaction::Moving
    }

    /// Whether a window that is not tiled could be, by being dropped among the tiles with Shift held.
    fn joinable(&self, w: &World, hwnd: WindowId) -> bool {
        self.delay_reposition && self.window_set.contains(&hwnd) && w.state(hwnd) == WinState::Restored && self.tileable(w, hwnd)
    }

    /// A window that was not tiled was dropped on a tile with Shift held: it is tiled there, beside
    /// that tile or as a tab of it. Where there is nothing to join it stays as it was.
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

    /// The user is resizing a tiled window: let its neighbour follow, and stop the drag where that ends.
    fn resize_dragged(&mut self, w: &mut World, hwnd: WindowId, new: Rect) -> Result<(), Error> {
        let Some((desktop, node)) = self.backend.find_window(hwnd) else { return Ok(()) };
        let Some(tree) = self.backend.tree(desktop) else { return Ok(()) };
        let (tile, frame) = (tree.computed_content_rect(node), win::frame_margins(hwnd));
        let old = Rect::new(tile.left - frame.left, tile.top - frame.top, tile.right + frame.right, tile.bottom + frame.bottom);
        let past = self.backend.resize_window(hwnd, new, old)?;
        self.update_tree(w, desktop);
        if let Some((cursor, grabbed)) = self.grab.filter(|_| past != Point::default()) {
            let clip = clip_at_limit(self.clip.unwrap_or(EVERYWHERE), cursor, grabbed, new, past);
            win::clip_cursor(Some(clip));
            self.clip = Some(clip);
        }
        Ok(())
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
        result.map_err(|e| reason(e).unwrap_or(TilingError::Failed))
    }

    pub fn swap_focus(&mut self, w: &mut World, direction: Direction) -> Result<(), TilingError> {
        let (focused, adjacent) = self.backend.focus_and_adjacent_window(w.vd.current, direction)?;
        if let Some(tree) = self.backend.tree_mut(w.vd.current) {
            tree.swap(focused, adjacent);
        }
        self.invalidate();
        Ok(())
    }

    /// Wraps the focused node in a new horizontal or vertical panel.
    pub fn split(&mut self, w: &mut World, vertical: bool) -> Result<(), TilingError> {
        let node = self.focused_node(w)?;
        self.backend.wrap_in_split_panel(node, vertical).map_err(|e| reason(e).unwrap_or(TilingError::Failed))?;
        self.backend.set_focus(node);
        self.style_parent(node);
        if self.allocate_new_panel_space {
            // Reserve room for the window that is expected to join the panel.
            if let Some(tree) = self.backend.tree_of(node) {
                if let Some(parent) = tree.parent(node) {
                    let placeholder = tree.new_node(Kind::Placeholder);
                    tree.attach(parent, placeholder);
                }
            }
        }
        self.invalidate();
        Ok(())
    }

    /// Wraps the focused node in a new stack (tabbed) panel.
    pub fn stack(&mut self, w: &mut World) -> Result<(), TilingError> {
        let node = self.focused_node(w)?;
        self.backend.wrap_in_stack_panel(node).map_err(|e| reason(e).unwrap_or(TilingError::Failed))?;
        self.style_parent(node);
        self.backend.set_focus(node);
        self.invalidate();
        Ok(())
    }

    pub fn pull_up(&mut self, w: &mut World) -> Result<(), TilingError> {
        let node = self.focused_node(w)?;
        self.backend.pull_up(node).map_err(|e| reason(e).unwrap_or(TilingError::Failed))?;
        self.style_parent(node);
        self.backend.set_focus(node);
        self.invalidate();
        Ok(())
    }

    /// Toggles floating mode for the focused window.
    pub fn float(&mut self, w: &mut World) -> Result<(), TilingError> {
        let hwnd = w.focused.ok_or(TilingError::MissingTarget)?;
        self.float_window(w, hwnd)
    }

    pub fn float_window(&mut self, w: &mut World, hwnd: WindowId) -> Result<(), TilingError> {
        // Toggling also overrides the ignore lists, until the settings change.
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
        let area = w.displays.iter().find(|d| d.work_area.contains(old.center())).ok_or(TilingError::Failed)?.work_area;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    /// At the edge of a window the two trade places at first; the place beside it is offered once the
    /// cursor has rested at that edge, and the wait starts over at another edge.
    #[test]
    fn a_split_is_offered_once_the_cursor_has_rested_at_the_edge() {
        let preview = |left| Some(Preview { rect: Rect::new(left, 0, left + 100, 100), others: Vec::new() });
        let (beside, other_edge, swap, delay, start) = (preview(0), preview(500), preview(900), Duration::from_millis(500), Instant::now());
        let mut resting = None;
        let mut at = |beside: &Option<Preview>, plain: &Option<Preview>, ms: u64| offered(beside.clone(), plain.clone(), &mut resting, delay, start + Duration::from_millis(ms)).1;
        assert_eq!([false, false, true], [0, 499, 500].map(|ms| at(&beside, &swap, ms)));
        // Another edge: from the beginning. The middle of a window: nothing to wait for, then or after.
        assert_eq!([false, false, true], [600, 1099, 1100].map(|ms| at(&other_edge, &swap, ms)));
        assert_eq!([false, false], [1200, 5000].map(|ms| at(&swap, &swap, ms)));
        // Back at the first edge the wait is a new one; and where they cannot trade places, beside is offered at once.
        assert_eq!([false, true], [5100, 5600].map(|ms| at(&beside, &swap, ms)));
        assert!(at(&other_edge, &None, 5700));
        // No wait at all, for those who set it so.
        assert!(offered(beside.clone(), swap.clone(), &mut None, Duration::ZERO, start).1);
    }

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

    fn create_window(position: Rect) -> WindowId {
        let class = win::wide("TilerTestWindow");
        unsafe {
            let mut wc: WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(DefWindowProcW);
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
    /// Every other window is on the ignore list and stays where it is.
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
        let settings = Settings { process_ignore_list: vec![others.into()], animate_window_movement: false, layout: "Classic".into(), group_similar_windows: false, ..Settings::default() };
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

        // The right column is a nested panel and gets a bar with a tab per window.
        let bars = service.bars(&w);
        assert_eq!(1, bars.len());
        assert_eq!(2, bars[0].tabs.len());
        assert!(bars[0].rect.bottom <= tiles[1].1.top && bars[0].rect.height() == 18);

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

        // A new panel reserves a slot; turning its only child into a stack converts the panel instead of nesting.
        service.split(&mut w, true).unwrap();
        service.update_layout(&mut w);
        let tall = visible_frame(windows[0]).height();
        service.stack(&mut w).unwrap();
        service.update_layout(&mut w);
        check(&service);
        assert!(visible_frame(windows[0]).height() > tall);

        // Floating takes a window out; the others fill the gap.
        w.focused = Some(windows[2]);
        service.floating.clear();
        service.floating.extend(w.windows.keys().filter(|h| !windows.contains(h)));
        service.float(&mut w).unwrap();
        service.update_layout(&mut w);
        assert_eq!(2, tiles_len(&service, desktop));

        // Split up into three columns, the two windows that are tiled have a third of the display
        // each and the last third stays free. The key for the next way there is gives the focused
        // window the wide middle of it.
        service.apply_settings(&mut w, &Settings { segmentation: 1, ..settings.clone() });
        service.update_layout(&mut w);
        let (third, tree) = (display.work_area.width() / 3, service.backend.tree(desktop).unwrap());
        assert!(tree.nodes(tree.root).into_iter().any(|node| tree.is_placeholder(node)), "a segment is free");
        for hwnd in &windows[..2] {
            assert!((visible_frame(*hwnd).width() - third).abs() < 40, "{:?} is not a third of {:?}", visible_frame(*hwnd), display.work_area);
        }
        assert_eq!("3 columns, wide center", service.next_segmentation(&mut w));
        service.update_layout(&mut w);
        let widest = windows[..2].iter().map(|hwnd| visible_frame(*hwnd).width()).max().unwrap();
        assert!((widest - display.work_area.width() / 2).abs() < 40, "{widest} is not half of {:?}", display.work_area);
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

    const RESIZE: f64 = 1.0 / 12.0;

    fn tiles_len(service: &Service, desktop: DesktopId) -> usize {
        let tree = service.backend.tree(desktop).unwrap();
        tree.windows(tree.root).len()
    }
}
