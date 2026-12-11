//! Per-virtual-desktop tiling trees and the operations on them.

use std::collections::HashMap;

use crate::flex::{Grow, Unsatisfiable};
use crate::layout::{self, Area, Hints, Placement, Rules};
use crate::geom::{Point, Rect};
use crate::grid::Grid;
use crate::tree::{Direction, WindowId, Kind, NodeId, Orientation, Tree};

/// A virtual desktop GUID.
pub type DesktopId = u128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TilingError {
    MissingTarget,
    /// A window is focused, but it floats: what works on tiles has nothing to work on.
    NotTiled,
    MissingAdjacentWindow,
    ModifiesTopLevel,
    NoValidPlacementExists,
    TargetCannotFit,
    AlreadyAtTopLevel,
    /// The tree would not take the window where it was to go, for no reason it can tell.
    MoveFailed,
    /// Tiling is off on the display: what works on tiles would change nothing there.
    Paused,
    NoDisplay,
    OffDisplay,
    CannotSwitchDesktops,
    NoSuchDesktop,
    NoDesktopThatWay,
    NoPreviousDesktop,
    AlreadyOnDesktop,
    /// The system was asked and said no, without saying why.
    DesktopSwitchFailed,
    DesktopMoveFailed,
    OnlyOneDisplay,
    NoSuchDisplay,
    NoPreviousDisplay,
    AlreadyOnDisplay,
    NoWindowOnDisplay,
}

impl TilingError {
    pub fn text(self) -> &'static str {
        match self {
            TilingError::MissingTarget => "No window is focused",
            TilingError::NotTiled => "The focused window isn't tiled",
            TilingError::MissingAdjacentWindow => "There's no window in that direction",
            TilingError::ModifiesTopLevel => "That can't be done to the whole display",
            TilingError::NoValidPlacementExists => "The window can't shrink enough to fit, so it's floating now",
            TilingError::TargetCannotFit => "The window doesn't fit there",
            TilingError::AlreadyAtTopLevel => "There's no row or column to take the window out of",
            TilingError::MoveFailed => "Tiler couldn't move the window there",
            TilingError::Paused => "Tiling is paused",
            TilingError::NoDisplay => "Tiler can't find a display to tile",
            TilingError::OffDisplay => "The window isn't on any display",
            TilingError::CannotSwitchDesktops => "Tiler can't switch virtual desktops on this version of the system",
            TilingError::NoSuchDesktop => "There's no desktop with that number",
            TilingError::NoDesktopThatWay => "There's no desktop in that direction",
            TilingError::NoPreviousDesktop => "There's no desktop to go back to",
            TilingError::AlreadyOnDesktop => "The window is already on that desktop",
            TilingError::DesktopSwitchFailed => "The system didn't switch to that desktop",
            TilingError::DesktopMoveFailed => "The system didn't move the window to that desktop",
            TilingError::OnlyOneDisplay => "There's only one display",
            TilingError::NoSuchDisplay => "There's no display with that number",
            TilingError::NoPreviousDisplay => "There's no display to go back to",
            TilingError::AlreadyOnDisplay => "The window is already on that display",
            TilingError::NoWindowOnDisplay => "There's no window on that display to focus",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Tiling(TilingError),
    /// NoValidPlacementExistsException: the window does not fit into the chosen group.
    NoPlacement,
    AlreadyRegistered,
    /// The window is not on any registered desktop.
    InvalidWindow,
    /// A precondition was violated.
    Argument,
    Unsatisfiable,
}

impl From<TilingError> for Error {
    fn from(e: TilingError) -> Self {
        Error::Tiling(e)
    }
}

impl From<Unsatisfiable> for Error {
    fn from(_: Unsatisfiable) -> Self {
        Error::Unsatisfiable
    }
}

pub struct DesktopState {
    pub tree: Tree,
    pub focused: Option<NodeId>,
    /// Where the next window tiled here opens (see `open_next`).
    pub next: Option<(NodeId, Orientation)>,
}

pub struct TilingWorkspace {
    states: Vec<(DesktopId, DesktopState)>,
    original_positions: HashMap<WindowId, Rect>,
    min_size: fn(WindowId) -> Option<Point>,
    /// Where on a window something is dropped decides how the two are tiled (see `drop_on`).
    pub drop_zones: bool,
    /// How new windows are placed: what the display suggests, and the rules of the layout.
    pub layout: Hints,
    pub rules: Rules,
    /// The scaling of the display, which how far the edge of a window reaches depends on.
    pub scale: f64,
    /// The grid a desktop is split up into when its first window comes, if it is.
    pub grid: Option<Grid>,
}

impl TilingWorkspace {
    /// `min_size` reports a window's minimum tracking size, if it declares one.
    pub fn new(min_size: fn(WindowId) -> Option<Point>) -> Self {
        let (layout, rules) = (Hints::for_display(Rect::default(), 1.0), Rules::built_in("Classic"));
        Self { states: Vec::new(), original_positions: HashMap::new(), min_size, drop_zones: false, layout, rules, scale: 1.0, grid: None }
    }

    pub fn trees_mut(&mut self) -> impl Iterator<Item = &mut Tree> {
        self.states.iter_mut().map(|(_, s)| &mut s.tree)
    }

    pub fn desktops(&self) -> Vec<DesktopId> {
        self.states.iter().map(|(d, _)| *d).collect()
    }

    pub fn register_desktop(&mut self, desktop: DesktopId, work_area: Rect, orientation: Orientation) -> Result<(), Error> {
        if self.state(desktop).is_some() {
            return Err(Error::Argument);
        }
        let mut tree = Tree::new(orientation, work_area);
        tree.grid = self.grid;
        self.states.push((desktop, DesktopState { tree, focused: None, next: None }));
        Ok(())
    }

    fn state(&self, desktop: DesktopId) -> Option<&DesktopState> {
        self.states.iter().find(|(d, _)| *d == desktop).map(|(_, s)| s)
    }

    fn state_mut(&mut self, desktop: DesktopId) -> Option<&mut DesktopState> {
        self.states.iter_mut().find(|(d, _)| *d == desktop).map(|(_, s)| s)
    }

    /// The state whose tree owns `node`, attached or not.
    fn state_of(&mut self, node: NodeId) -> Option<&mut DesktopState> {
        self.states.iter_mut().map(|(_, s)| s).find(|s| s.tree.contains(node))
    }

    pub fn tree(&self, desktop: DesktopId) -> Option<&Tree> {
        self.state(desktop).map(|s| &s.tree)
    }

    pub fn tree_mut(&mut self, desktop: DesktopId) -> Option<&mut Tree> {
        self.state_mut(desktop).map(|s| &mut s.tree)
    }

    pub fn tree_of(&mut self, node: NodeId) -> Option<&mut Tree> {
        self.state_of(node).map(|s| &mut s.tree)
    }

    pub fn find_window(&self, hwnd: WindowId) -> Option<(DesktopId, NodeId)> {
        self.states.iter().find_map(|(d, s)| s.tree.find_node(hwnd).map(|n| (*d, n)))
    }

    pub fn has_window(&self, hwnd: WindowId) -> bool {
        self.find_window(hwnd).is_some()
    }

    pub fn original_position(&self, hwnd: WindowId) -> Option<Rect> {
        self.original_positions.get(&hwnd).copied()
    }

    pub fn set_original_position(&mut self, hwnd: WindowId, rect: Rect) {
        self.original_positions.insert(hwnd, rect);
    }

    /// Registers a window next to the focused window of `desktop` (the desktop the window is on).
    pub fn register_window(&mut self, hwnd: WindowId, desktop: Option<DesktopId>, position: Rect, max_tree_width: usize) -> Result<NodeId, Error> {
        let (min_size, hints) = (self.min_size, self.layout);
        let state = desktop.and_then(|d| self.state_mut(d)).ok_or(Error::InvalidWindow)?;
        if state.tree.find_node(hwnd).is_some() {
            return Err(Error::AlreadyRegistered);
        }
        // Where the user asked for it with the window that was focused, once; if it does not fit
        // there, as it would have been otherwise.
        if let Some((anchor, along)) = state.next.take().filter(|&(anchor, _)| state.tree.is_attached(anchor) && state.tree.is_window(anchor)) {
            let mut test = state.tree.clone();
            let (root, node) = (test.root, test.new_node(Kind::Window(hwnd)));
            test.attach(root, node);
            if drop_on(&mut test, node, anchor, Some((along, 1)), min_size).is_ok() {
                state.tree = test;
                self.original_positions.insert(hwnd, position);
                return Ok(node);
            }
        }
        let state = desktop.and_then(|d| self.state(d)).ok_or(Error::InvalidWindow)?;
        // A desktop that is split up has its cells before its first window.
        if let (Some(grid), true) = (state.tree.grid, state.tree.children(state.tree.root).is_empty()) {
            let tree = &mut desktop.and_then(|d| self.state_mut(d)).ok_or(Error::InvalidWindow)?.tree;
            grid.lay_out(tree, &min_size);
        }
        let state = desktop.and_then(|d| self.state(d)).ok_or(Error::InvalidWindow)?;
        let (placement, main_share) = layout::place(&state.tree, state.focused, &hints, &self.rules, max_tree_width);
        let tree = &mut desktop.and_then(|d| self.state_mut(d)).ok_or(Error::InvalidWindow)?.tree;
        let parent = match placement {
            Placement::Fill(cell) => {
                let node = tree.new_node(Kind::Window(hwnd));
                tree.replace(cell, node);
                self.original_positions.insert(hwnd, position);
                return Ok(node);
            }
            Placement::Into(group) => group,
            Placement::Split(to_split, orientation) => {
                wrap_in_split(tree, to_split, orientation == Orientation::Vertical)?;
                let group = tree.parent(to_split).ok_or(Error::Argument)?;
                // Not if the newcomer would not fit into the new row or column.
                if tree.arrange().is_err() || !can_fit_lossy_window(tree, group, hwnd, min_size) {
                    tree.collapse_if_single(group);
                }
                tree.parent(to_split).ok_or(Error::Argument)?
            }
        };
        let node = self.register_window_in(hwnd, parent, position)?;
        // Give the main window its share while the layout is still the policy's own.
        let tree = self.tree_of(node).ok_or(Error::Argument)?;
        if let (Some(share), Some(&first)) = (main_share.filter(|_| parent == tree.root), tree.children(tree.root).first()) {
            tree.measure(&min_size);
            if tree.arrange().is_ok() {
                let length = if hints.orientation == Orientation::Horizontal { tree.computed_rect(tree.root).width() } else { tree.computed_rect(tree.root).height() };
                tree.resize_to(tree.root, first, share * (length - tree.node(tree.root).spacing) as f64, Grow::Both);
            }
        }
        Ok(node)
    }

    /// Registers a window with the window `like`, which is of its kind: beside it, in the row or column
    /// it is in; at the top level a row or column is made for the two, the way that suits the tile.
    /// Changes nothing if the window does not fit, or if the tiles beside it would become cramped.
    pub fn register_window_with(&mut self, hwnd: WindowId, like: NodeId, position: Rect) -> Result<NodeId, Error> {
        let (min_size, hints) = (self.min_size, self.layout);
        let tree = self.tree_of(like).ok_or(Error::Argument)?;
        let saved = tree.clone();
        let group = (|| {
            if tree.parent(like).ok_or(Error::Argument)? == tree.root {
                let tile = Some(tree.computed_rect(like)).filter(|r| r.width() > 0 && r.height() > 0).unwrap_or(tree.work_area);
                wrap_in_split(tree, like, !layout::side_by_side(tile, &hints))?;
            }
            tree.parent(like).ok_or(Error::Argument)
        })();
        let result = group.and_then(|group| Ok((group, self.register_window_in(hwnd, group, position)?))).and_then(|(group, node)| {
            let tree = self.tree_of(node).ok_or(Error::Argument)?;
            // Right after the one it is like.
            let (from, beside) = (tree.index_of(group, node), tree.index_of(group, like));
            tree.move_child(group, from, if from > beside { beside + 1 } else { beside });
            tree.measure(&min_size);
            tree.arrange().map_err(|_| Error::NoPlacement)?;
            let roomy = |child: &NodeId| {
                let size = tree.computed_rect(*child).size();
                if tree.can_resize_in(group, Orientation::Horizontal) { size.x >= hints.min_tile.x } else { size.y >= hints.min_tile.y }
            };
            tree.children(group).iter().all(roomy).then_some(node).ok_or(Error::NoPlacement)
        });
        if result.is_err() {
            self.original_positions.remove(&hwnd);
            if let Some(tree) = self.tree_of(like) {
                *tree = saved;
            }
        }
        result
    }

    /// For when tiling begins with windows already open. Once they are tiled, tiles trade places
    /// until every window is as near as it can be to where it is on screen (`at`): which window
    /// sits where changes, the shape of the layout does not, and nothing is carried across the
    /// display for no reason. Windows for which `together` holds stay in one group, which moves as one.
    pub fn settle_near(&mut self, desktop: DesktopId, at: &dyn Fn(WindowId) -> Rect, together: &dyn Fn(WindowId, WindowId) -> bool) {
        let min_size = self.min_size;
        let Some(tree) = self.tree_mut(desktop) else { return };
        let before = tree.clone();
        let mut units = Vec::new();
        units_of(tree, tree.root, together, &mut units);
        trade_places(tree, &units, at);
        tree.measure(&min_size);
        // Then the windows of each group, which are alike, among themselves.
        let mut fits = tree.arrange().is_ok();
        for &group in units.iter().filter(|_| fits) {
            if tree.is_split(group) {
                let windows = tree.windows(group);
                trade_places(tree, &windows, at);
            }
        }
        tree.measure(&min_size);
        fits = fits && tree.arrange().is_ok();
        if !fits {
            *tree = before; // a window ended up where it is too large for: as the policy had it, then
        }
    }

    pub fn register_window_in(&mut self, hwnd: WindowId, parent: NodeId, position: Rect) -> Result<NodeId, Error> {
        if self.has_window(hwnd) {
            return Err(Error::AlreadyRegistered);
        }
        let min_size = self.min_size;
        let tree = self.tree_of(parent).ok_or(Error::Argument)?;
        let node = tree.new_node(Kind::Window(hwnd));
        tree.measure_node(node, &min_size);
        if !can_fit_lossy(tree, parent, node) {
            return Err(Error::NoPlacement);
        }
        // An empty cell of the grid is what the window is for.
        match tree.children(parent).iter().copied().find(|&c| tree.is_empty_cell(c)) {
            Some(cell) => tree.replace(cell, node),
            None => tree.attach(parent, node),
        }
        self.original_positions.insert(hwnd, position);
        Ok(node)
    }

    /// Takes a window out of its tree. Not `for_good` when it was only minimised or maximised: what
    /// was made of a grid then stays, for it to come back to.
    pub fn unregister_window(&mut self, hwnd: WindowId, for_good: bool) -> Result<(), Error> {
        let (desktop, node) = self.find_window(hwnd).ok_or(Error::Argument)?;
        let state = self.state_mut(desktop).ok_or(Error::Argument)?;
        if state.focused == Some(node) {
            state.focused = None;
        }
        if state.next.is_some_and(|(anchor, _)| anchor == node) {
            state.next = None;
        }
        state.tree.remove(node);
        // The last window of a desktop that is split up is gone: whatever was made of its cells
        // meanwhile, the next window finds them as they are meant to be.
        let tree = &mut state.tree;
        if for_good && tree.grid.is_some() && tree.windows(tree.root).is_empty() {
            tree.children(tree.root).to_vec().into_iter().for_each(|child| tree.detach(tree.root, child));
        }
        Ok(())
    }

    /// Splits a desktop up this way (none: not at all, and tiles are made as windows come) and puts
    /// its windows into the cells afresh, the focused one first.
    pub fn set_grid(&mut self, desktop: DesktopId, grid: Option<Grid>, max_tree_width: usize) {
        let Some(state) = self.state_mut(desktop) else { return };
        let tree = &mut state.tree;
        let focused = state.focused.filter(|&node| tree.contains(node)).and_then(|node| tree.hwnd(node));
        let mut windows: Vec<WindowId> = tree.windows(tree.root).into_iter().filter_map(|node| tree.hwnd(node)).collect();
        windows.sort_by_key(|&hwnd| Some(hwnd) != focused);
        tree.children(tree.root).to_vec().into_iter().for_each(|child| tree.detach(tree.root, child));
        tree.gc();
        (tree.grid, state.focused) = (grid, None);
        for (i, hwnd) in windows.into_iter().enumerate() {
            let position = self.original_positions.get(&hwnd).copied().unwrap_or_default();
            // One that no longer fits is left out: whoever tiles the windows sees that it is not tiled.
            if let (Ok(node), 0) = (self.register_window(hwnd, Some(desktop), position, max_tree_width), i) {
                self.set_focus(node);
            }
        }
    }

    /// The window is gone; `unregister_window` alone keeps where it was before it was tiled.
    pub fn forget_window(&mut self, hwnd: WindowId) {
        self.original_positions.remove(&hwnd);
    }

    /// Forgets desktops that no longer exist (`live` lists those that do) and hold no windows.
    pub fn drop_empty_desktops(&mut self, live: &[DesktopId]) {
        self.states.retain(|(desktop, state)| live.contains(desktop) || !state.tree.windows(state.tree.root).is_empty());
    }

    /// Drops `node` at `pt`: beside what is there or in its place, alone or with the rest of its row or
    /// column (`whole`, see `move_node`).
    pub fn move_node(&mut self, node: NodeId, pt: Point, whole: bool) -> Result<(), Error> {
        let (zones, min_size) = (self.drop_zones.then_some(self.scale), self.min_size);
        let tree = self.tree_of(node).ok_or(Error::Argument)?;
        move_node(tree, node, pt, whole, zones, min_size)
    }

    /// What would happen if the window were dropped at `pt`.
    pub fn preview_move(&self, hwnd: WindowId, pt: Point, whole: bool) -> Option<Preview> {
        self.preview_move_node(self.find_window(hwnd)?.1, pt, whole)
    }

    pub fn preview_move_node(&self, node: NodeId, pt: Point, whole: bool) -> Option<Preview> {
        let before = self.states.iter().map(|(_, s)| &s.tree).find(|t| t.contains(node))?;
        let mut tree = before.clone();
        move_node(&mut tree, node, pt, whole, self.drop_zones.then_some(self.scale), self.min_size).ok()?;
        tree.measure(&self.min_size);
        tree.arrange().ok()?;
        Some(preview(before, &tree, node, if whole { group_of(before, node) } else { node }))
    }

    /// Tiles a window that was not, where it is dropped (see `preview_join`).
    pub fn join_window(&mut self, hwnd: WindowId, desktop: DesktopId, position: Rect, pt: Point) -> Result<NodeId, Error> {
        if self.has_window(hwnd) {
            return Err(Error::AlreadyRegistered);
        }
        let (scale, min_size) = (self.scale, self.min_size);
        let tree = self.tree_mut(desktop).ok_or(Error::InvalidWindow)?;
        let node = join(tree, hwnd, pt, scale, min_size)?;
        self.original_positions.insert(hwnd, position);
        Ok(node)
    }

    /// What dropping a window that is not tiled at `pt` would do, if it were to be tiled there: none
    /// where there is nothing to join, or no room.
    pub fn preview_join(&self, hwnd: WindowId, desktop: DesktopId, pt: Point) -> Option<Preview> {
        let before = self.tree(desktop).filter(|_| self.drop_zones)?;
        let mut tree = before.clone();
        let node = join(&mut tree, hwnd, pt, self.scale, self.min_size).ok()?;
        Some(preview(before, &tree, node, node))
    }

    pub fn move_window(&mut self, hwnd: WindowId, pt: Point, whole: bool) -> Result<(), Error> {
        let (_, node) = self.find_window(hwnd).ok_or(Error::Argument)?;
        self.move_node(node, pt, whole)
    }

    /// The tree as it would be with the window, or the `whole` row or column it is in, snapped to
    /// `area`, arranged; and what was snapped.
    fn snapped(&self, hwnd: WindowId, area: Area, whole: bool) -> Result<(Tree, NodeId), Error> {
        let (tree, node) = self.states.iter().find_map(|(_, s)| s.tree.find_node(hwnd).map(|node| (&s.tree, node))).ok_or(Error::Argument)?;
        let node = if whole { group_of(tree, node) } else { node };
        let mut tree = tree.clone();
        let (node, half) = snap_node(&mut tree, node, area).map_err(|_| TilingError::TargetCannotFit)?;
        tree.measure(&self.min_size);
        tree.arrange().map_err(|_| TilingError::TargetCannotFit)?;
        if let Some((group, tile)) = half {
            tree.set_share(group, tile, 0.5);
            tree.arrange().map_err(|_| TilingError::TargetCannotFit)?;
        }
        Ok((tree, node))
    }

    /// Tiles the window, or the `whole` row or column it is in, at a side of the whole area, the way
    /// windows are snapped to screen edges.
    pub fn snap_window(&mut self, hwnd: WindowId, area: Area, whole: bool) -> Result<(), Error> {
        let (snapped, _) = self.snapped(hwnd, area, whole)?;
        let (_, node) = self.find_window(hwnd).ok_or(Error::Argument)?;
        *self.tree_of(node).ok_or(Error::Argument)? = snapped;
        Ok(())
    }

    /// What snapping the (tiled) window, or the `whole` row or column it is in, to `area` would do.
    pub fn preview_snap(&self, hwnd: WindowId, area: Area, whole: bool) -> Option<Preview> {
        let (tree, carried) = self.snapped(hwnd, area, whole).ok()?;
        let before = self.states.iter().map(|(_, s)| &s.tree).find(|t| t.find_node(hwnd).is_some())?;
        Some(preview(before, &tree, tree.find_node(hwnd)?, carried))
    }

    /// Where the next window tiled on the desktop of the window `node` opens: beside it, after it
    /// `along` that way. Nothing moves until then; asked again, the last wish counts, and it is
    /// forgotten when `node` goes.
    pub fn open_next(&mut self, node: NodeId, along: Orientation) {
        if let Some(state) = self.state_of(node) {
            state.next = Some((node, along));
        }
    }

    /// Whether a wish waits for the next window on `desktop` (see `open_next`).
    pub fn wishes(&self, desktop: DesktopId) -> bool {
        self.state(desktop).is_some_and(|state| state.next.is_some())
    }

    pub fn move_before(&mut self, node: NodeId, anchor: NodeId) -> Result<(), Error> {
        self.move_to(node, anchor, true)
    }

    pub fn move_after(&mut self, node: NodeId, anchor: NodeId) -> Result<(), Error> {
        self.move_to(node, anchor, false)
    }

    fn move_to(&mut self, node: NodeId, anchor: NodeId, before: bool) -> Result<(), Error> {
        let tree = self.tree_of(node).ok_or(Error::Argument)?;
        if !tree.contains(anchor) {
            return Err(Error::Argument);
        }
        let (Some(old_parent), Some(anchor_parent)) = (tree.parent(node), tree.parent(anchor)) else {
            return Err(Error::Argument);
        };
        // Nor beside what it is in, or what is in it: the one would be gone once it has left, the
        // other would take it out of the tree.
        if old_parent == anchor_parent || tree.path_to_root(node).contains(&anchor) || tree.path_to_root(anchor).contains(&node) {
            return Err(Error::Argument);
        }
        tree.vacate(node);
        tree.cleanup(old_parent);
        // Cleanup may have collapsed the anchor's group or removed a sibling before the anchor.
        let anchor_parent = tree.parent(anchor).ok_or(Error::Argument)?;
        let index = tree.index_of(anchor_parent, anchor);
        tree.insert(anchor_parent, if before { index } else { index + 1 }, node);
        Ok(())
    }

    /// Returns how far the resized edges are beyond what the layout allows (see `resize_node`).
    pub fn resize_window(&mut self, hwnd: WindowId, new: Rect, old: Rect) -> Result<Point, Error> {
        let (_, node) = self.find_window(hwnd).ok_or(Error::Argument)?;
        let tree = self.tree_of(node).ok_or(Error::Argument)?;
        Ok(resize_node(tree, node, new, old))
    }

    /// Which edges of a tiled window (left, top, right, bottom) are seams: `resize_window` has something
    /// on the other side of each to trade space with.
    pub fn seams(&self, hwnd: WindowId) -> [bool; 4] {
        let Some((tree, node)) = self.find_window(hwnd).and_then(|(desktop, node)| Some((self.tree(desktop)?, node))) else { return [false; 4] };
        [Direction::Left, Direction::Up, Direction::Right, Direction::Down].map(|side| has_neighbour(tree, node, side))
    }

    /// The focused node of a desktop, if it still exists.
    pub fn focus(&self, desktop: DesktopId) -> Option<NodeId> {
        let state = self.state(desktop)?;
        state.focused.filter(|&f| state.tree.contains(f))
    }

    pub fn focus_and_adjacent_window(&self, desktop: DesktopId, direction: Direction) -> Result<(NodeId, NodeId), TilingError> {
        let focused = self.focus(desktop).ok_or(TilingError::MissingTarget)?;
        let tree = self.tree(desktop).ok_or(TilingError::MissingTarget)?;
        let adjacent = tree.adjacent_window(focused, direction).ok_or(TilingError::MissingAdjacentWindow)?;
        Ok((focused, adjacent))
    }

    pub fn set_focus(&mut self, node: NodeId) {
        if let Some(state) = self.state_of(node) {
            state.focused = Some(node);
        }
    }

    pub fn set_focus_window(&mut self, hwnd: WindowId) {
        if let Some((_, node)) = self.find_window(hwnd) {
            self.set_focus(node);
        }
    }

    /// Moves `node` out of its group into the nearest enclosing row or column that can hold it.
    pub fn move_out_of_group(&mut self, node: NodeId) -> Result<(), Error> {
        let min_size = self.min_size;
        let tree = self.tree_of(node).ok_or(TilingError::MissingTarget)?;
        // Without a parent it is in no row or column at all.
        let parent = tree.parent(node).ok_or(TilingError::AlreadyAtTopLevel)?;
        if tree.parent(parent).is_none() {
            return Err(TilingError::AlreadyAtTopLevel.into());
        }
        let target = tree
            .ancestors(parent)
            .into_iter()
            .find(|&x| move_node_test(tree, node, x, Point::default(), min_size).is_ok())
            .ok_or(TilingError::TargetCannotFit)?;
        let index = tree.index_of(target, parent);
        tree.vacate(node);
        tree.insert(target, index, node);
        tree.cleanup(parent);
        Ok(())
    }
}

/// What a drop would do: where the window that is dragged lands, where the rest of its row or column
/// lands if that is carried along, and where the windows it displaces end up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Preview {
    pub rect: Rect,
    pub window: Option<WindowId>,
    /// Each with its window.
    pub carried: Vec<(Rect, WindowId)>,
    pub others: Vec<(Rect, WindowId)>,
    /// All it displaces goes where it came from: the two trade places.
    pub swap: bool,
}

/// `dragged` was dropped, and `carried` with it: itself, or the row or column it is in.
fn preview(before: &Tree, after: &Tree, dragged: NodeId, carried: NodeId) -> Preview {
    let (own, landed) = (after.nodes(carried), |n: NodeId| Some((after.computed_rect(n), after.hwnd(n)?)));
    let mates = after.windows(carried).into_iter().filter(|n| !after.nodes(dragged).contains(n)).filter_map(landed).collect();
    let displaced = |n: &NodeId| !own.contains(n) && before.contains(*n) && before.computed_rect(*n) != after.computed_rect(*n);
    let others: Vec<(Rect, WindowId)> = after.windows(after.root).into_iter().filter(displaced).filter_map(landed).collect();
    let inside = |r: &Rect, of: Rect| of.left <= r.left && r.right <= of.right && of.top <= r.top && r.bottom <= of.bottom;
    let swap = !others.is_empty() && before.contains(carried) && others.iter().all(|(r, _)| inside(r, outer_rect(before, carried)));
    let window = after.windows(dragged).first().and_then(|&w| after.hwnd(w));
    Preview { rect: outer_rect(after, dragged), window, carried: mates, others, swap }
}

/// What a node takes up on screen: a row or column lines up with the windows in it, which keep half
/// the spacing to themselves.
fn outer_rect(tree: &Tree, node: NodeId) -> Rect {
    let r = tree.computed_rect(node);
    let inset = if node == tree.root || tree.is_window(node) { 0 } else { tree.node(node).spacing / 2 };
    Rect::new(r.left + inset, r.top + inset, r.right - inset, r.bottom - inset)
}

/// The parts of a layout that trade places as wholes when it settles near where the windows are:
/// every window, except that a group whose windows belong `together` is one.
fn units_of(tree: &Tree, node: NodeId, together: &dyn Fn(WindowId, WindowId) -> bool, units: &mut Vec<NodeId>) {
    let windows: Vec<WindowId> = tree.windows(node).into_iter().filter_map(|n| tree.hwnd(n)).collect();
    if tree.is_window(node) || windows.len() > 1 && windows.windows(2).all(|pair| together(pair[0], pair[1])) {
        units.push(node);
    } else {
        tree.children(node).iter().for_each(|&child| units_of(tree, child, together, units));
    }
}

/// Two of `nodes` trade places (each takes the other's place, and its size) whenever that brings
/// what they hold nearer to where it is on screen, until no trade does.
fn trade_places(tree: &mut Tree, nodes: &[NodeId], at: &dyn Fn(WindowId) -> Rect) {
    let around = |a: Rect, b: Rect| Rect::new(a.left.min(b.left), a.top.min(b.top), a.right.max(b.right), a.bottom.max(b.bottom));
    // A group is where its windows are, taken together.
    let now: Vec<Rect> = nodes.iter().map(|&n| tree.windows(n).into_iter().filter_map(|w| tree.hwnd(w)).map(at).reduce(around).unwrap_or_default()).collect();
    let mut places: Vec<Rect> = nodes.iter().map(|&n| outer_rect(tree, n)).collect();
    // How far a rectangle is from another: every edge counts, so that size matters as well as place.
    let far = |a: Rect, b: Rect| ((a.left - b.left).abs() + (a.top - b.top).abs() + (a.right - b.right).abs() + (a.bottom - b.bottom).abs()) as i64;
    // shortcut: pairwise trades stop at an arrangement no single trade improves, which is not always
    // the best one; solve the assignment properly if layouts of many windows ever settle visibly wrong.
    let mut improved = true;
    while improved {
        improved = false;
        for i in 0..nodes.len() {
            for j in i + 1..nodes.len() {
                if far(now[i], places[j]) + far(now[j], places[i]) < far(now[i], places[i]) + far(now[j], places[j]) {
                    tree.swap(nodes[i], nodes[j]);
                    places.swap(i, j);
                    improved = true;
                }
            }
        }
    }
}

/// What Shift carries of `node`, or aims at: the row or column it is in, below the top level (a
/// column of a grid is one); at the top level it is one by itself.
fn group_of(tree: &Tree, node: NodeId) -> NodeId {
    tree.parent(node).filter(|&parent| parent != tree.root).unwrap_or(node)
}

/// `zones`: where on its target something is dropped decides how the two are tiled; with it comes
/// the scaling of the display, which the reach of an edge depends on. `whole` (Shift): what moves is
/// the row or column `node` is in, and what it is dropped on is the one under `pt` (see `group_of`);
/// without zones the two trade places.
fn move_node(tree: &mut Tree, node: NodeId, pt: Point, whole: bool, zones: Option<f64>, min_size: fn(WindowId) -> Option<Point>) -> Result<(), Error> {
    if !tree.is_attached(node) {
        return Err(Error::Argument);
    }
    let node = if whole { group_of(tree, node) } else { node };
    let parent = tree.parent(node).ok_or(Error::Argument)?;
    let Some(window) = drop_target(tree, node, pt) else { return Ok(()) };
    // The row or column there, unless that holds what is carried: then the window alone.
    let target = Some(group_of(tree, window)).filter(|&group| whole && !tree.path_to_root(node).contains(&group)).unwrap_or(window);
    let Some(target_parent) = tree.parent(target) else { return Ok(()) };
    if let Some(scale) = zones {
        // The tile it is carried from, if it has one: a window that is being tiled has none.
        let (r, from) = (outer_rect(tree, target), Some(outer_rect(tree, node)).filter(|from| from.height() > 0));
        let edge = edge_at(r, pt, scale, from.is_some_and(|from| (r.top - from.top).abs() <= 1));
        let mut test = tree.clone();
        drop_on(&mut test, node, target, edge, min_size)?;
        // A drop that would leave every window where it is would show nothing: the two trade places instead.
        if edge.is_some() && from.is_some() && same_places(tree, &test, min_size) {
            return drop_on(tree, node, target, None, min_size);
        }
        *tree = test;
        return Ok(());
    }
    if whole {
        return trade_places_of(tree, node, target, min_size);
    } else if parent != target_parent {
        // Moved over a node that is NOT a sibling
        match move_node_test(tree, node, target_parent, pt, min_size) {
            Ok(true) => {}
            Ok(false) => return Ok(()),
            Err(Unsatisfiable) => return Err(TilingError::TargetCannotFit.into()),
        }
        tree.vacate(node);
        let mut index = tree.index_of(target_parent, target);
        let r = tree.computed_rect(target);
        if tree.can_resize_in(target_parent, Orientation::Horizontal) {
            if r.left + r.width() / 2 < pt.x {
                index += 1; // right half of the target in a row
            }
        } else if r.top + r.height() / 2 < pt.y {
            index += 1; // lower half of the target in a column
        }
        tree.insert(target_parent, index, node);
        tree.cleanup(parent);
    } else {
        // Moved over a sibling: reorder once the node's centre would land on the cursor.
        let (a, c) = (tree.computed_rect(node), tree.computed_rect(target).center());
        let landed = Rect::new(c.x - a.width() / 2, c.y - a.height() / 2, c.x + a.width() / 2, c.y + a.height() / 2);
        if landed.contains(pt) {
            tree.move_child(parent, tree.index_of(parent, node), tree.index_of(parent, target));
        }
    }
    Ok(())
}

/// Whether every window of `a` is where it is in `b`, once both are laid out.
fn same_places(a: &Tree, b: &Tree, min_size: fn(WindowId) -> Option<Point>) -> bool {
    let laid_out = |tree: &Tree| {
        let mut tree = tree.clone();
        tree.measure(&min_size);
        tree.arrange().is_ok().then_some(tree)
    };
    let (Some(a), Some(b)) = (laid_out(a), laid_out(b)) else { return false };
    a.windows(a.root).into_iter().all(|w| b.contains(w) && a.computed_rect(w) == b.computed_rect(w))
}

/// The two trade places, unless one of them does not fit where the other was: then nothing changes.
fn trade_places_of(tree: &mut Tree, a: NodeId, b: NodeId, min_size: fn(WindowId) -> Option<Point>) -> Result<(), Error> {
    let mut test = tree.clone();
    test.swap(a, b);
    test.measure(&min_size);
    test.arrange().map_err(|_| TilingError::TargetCannotFit)?;
    *tree = test;
    Ok(())
}

/// Tiles a window that was not tiled at `pt`: beside the window there or, in its middle, in the half of
/// it nearer `pt`, along its longer side. On a copy, so that nothing changes if there is nothing at
/// `pt` to join or no room for it.
fn join(tree: &mut Tree, hwnd: WindowId, pt: Point, scale: f64, min_size: fn(WindowId) -> Option<Point>) -> Result<NodeId, Error> {
    use Orientation::{Horizontal, Vertical};
    let mut test = tree.clone();
    let (root, node) = (test.root, test.new_node(Kind::Window(hwnd)));
    test.measure_node(node, &min_size);
    test.attach(root, node);
    let target = drop_target(&test, node, pt).ok_or(Error::NoPlacement)?;
    let (r, parent) = (test.computed_rect(target), tree.parent(target).ok_or(Error::NoPlacement)?);
    let edge = edge_at(r, pt, scale, false);
    let half = if r.width() >= r.height() { (Horizontal, (pt.x > r.center().x) as usize) } else { (Vertical, (pt.y > r.center().y) as usize) };
    drop_on(&mut test, node, target, Some(edge.unwrap_or(half)), min_size)?;
    test.measure(&min_size);
    test.arrange().map_err(|_| TilingError::TargetCannotFit)?;
    // A tile split in two is halved as it is; in a row or column that runs that way, the others keep their lengths.
    if let (None, Kind::Split { flex, .. }, true) = (edge, &tree.node(parent).kind, tree.can_resize_in(parent, half.0)) {
        let widths: Vec<f64> = flex.items().iter().map(|item| item.width).collect();
        let width = |n: NodeId| widths.get(tree.index_of(parent, if n == node { target } else { n })).map_or(0.0, |&w| if n == node || n == target { w / 2.0 } else { w });
        let lengths: Vec<f64> = test.children(parent).iter().map(|&n| width(n)).collect();
        let total: f64 = lengths.iter().sum();
        test.set_shares(parent, &lengths.iter().map(|length| length / total).collect::<Vec<f64>>());
        test.arrange().map_err(|_| TilingError::TargetCannotFit)?;
    }
    *tree = test;
    Ok(node)
}

fn can_fit_lossy(tree: &Tree, parent: NodeId, node: NodeId) -> bool {
    if tree.computed_rect(parent) == Rect::default() {
        return true; // never arranged
    }
    let (min, max) = (tree.min_size(node), tree.max_size_for_insert(parent, node));
    min.x <= max.x && min.y <= max.y
}

fn can_fit_lossy_window(tree: &mut Tree, parent: NodeId, hwnd: WindowId, min_size: fn(WindowId) -> Option<Point>) -> bool {
    let probe = tree.new_node(Kind::Window(hwnd));
    tree.measure_node(probe, &min_size);
    can_fit_lossy(tree, parent, probe)
}

/// Puts `node` into a new row or column, where it was, for something to join it there.
fn wrap_in_split(tree: &mut Tree, node: NodeId, vertical: bool) -> Result<(), TilingError> {
    tree.parent(node).ok_or(TilingError::ModifiesTopLevel)?;
    let group = tree.new_node(Kind::split(if vertical { Orientation::Vertical } else { Orientation::Horizontal }));
    tree.embed(node, group);
    Ok(())
}

/// Tries the move on a copy of the tree: does everything still fit, and does the new parent end up under `pt`?
fn move_node_test(tree: &Tree, node: NodeId, new_parent: NodeId, pt: Point, min_size: fn(WindowId) -> Option<Point>) -> Result<bool, Unsatisfiable> {
    let mut test = tree.clone();
    let Some(parent) = test.parent(node) else { return Ok(false) };
    let new_parent_is_ancestor = test.ancestors(parent).contains(&new_parent);
    test.vacate(node);
    test.cleanup(parent);
    if !test.is_attached(new_parent) {
        // The new parent was an ancestor that gave way to its last child.
        return Ok(new_parent_is_ancestor);
    }
    test.attach(new_parent, node);
    test.measure(&min_size);
    test.arrange()?;
    Ok(test.computed_rect(new_parent).contains(pt))
}

/// Translates a window resize from `old` to `new` into changes of the weights in rows and columns.
/// Returns how far the dragged edges are beyond what the layout allows, in screen direction (x > 0:
/// too far to the right).
fn resize_node(tree: &mut Tree, node: NodeId, new: Rect, old: Rect) -> Point {
    Point::new(resize_axis(tree, node, new, old, Orientation::Horizontal), resize_axis(tree, node, new, old, Orientation::Vertical))
}

fn resize_axis(tree: &mut Tree, node: NodeId, new: Rect, old: Rect, orientation: Orientation) -> i32 {
    let horizontal = orientation == Orientation::Horizontal;
    let delta = if horizontal { new.width() - old.width() } else { new.height() - old.height() };
    if delta == 0 {
        return 0;
    }
    let (start, end) = if horizontal {
        ((new.left - old.left).abs(), (new.right - old.right).abs())
    } else {
        ((new.top - old.top).abs(), (new.bottom - old.bottom).abs())
    };
    // Which way the moved edge travels per pixel of growth.
    let (direction, sign) = match start.cmp(&end) {
        std::cmp::Ordering::Less => (Grow::TowardsEnd, 1),
        std::cmp::Ordering::Greater => (Grow::TowardsStart, -1),
        std::cmp::Ordering::Equal => (Grow::Both, 0),
    };
    let Some(group) = tree.ancestors(node).into_iter().find(|&x| tree.can_resize_in(x, orientation)) else { return sign * delta };
    let Some(&child) = tree.children(group).iter().find(|&&c| tree.nodes(c).contains(&node)) else { return sign * delta };
    let index = tree.index_of(group, child);
    let outside = match direction {
        Grow::TowardsStart if index == 0 => Some(if horizontal { Direction::Left } else { Direction::Up }),
        Grow::TowardsEnd if index == tree.children(group).len() - 1 => Some(if horizontal { Direction::Right } else { Direction::Down }),
        _ => None,
    };
    if let Some(side) = outside {
        // At the edge of the group the neighbour outside of it has to give way.
        let Some(neighbour) = tree.adjacent_node(child, side) else { return sign * delta };
        let r = tree.computed_rect(neighbour);
        let shrunk = match (horizontal, direction == Grow::TowardsStart) {
            (true, true) => Rect::new(r.left, r.top, r.right - delta, r.bottom),
            (true, false) => Rect::new(r.left + delta, r.top, r.right, r.bottom),
            (false, true) => Rect::new(r.left, r.top, r.right, r.bottom - delta),
            (false, false) => Rect::new(r.left, r.top + delta, r.right, r.bottom),
        };
        return resize_axis(tree, neighbour, shrunk, r, orientation);
    }
    sign * (delta - tree.resize_by(group, child, delta as f64, direction).round() as i32)
}

/// Whether `resize_axis` finds something on that side of `node` to trade space with: a sibling that
/// takes room in the group it resizes, or else the neighbour outside of that group.
fn has_neighbour(tree: &Tree, node: NodeId, side: Direction) -> bool {
    let (orientation, after) = match side {
        Direction::Left => (Orientation::Horizontal, false),
        Direction::Right => (Orientation::Horizontal, true),
        Direction::Up => (Orientation::Vertical, false),
        Direction::Down => (Orientation::Vertical, true),
    };
    let Some(group) = tree.ancestors(node).into_iter().find(|&x| tree.can_resize_in(x, orientation)) else { return false };
    let Some(&child) = tree.children(group).iter().find(|&&c| tree.nodes(c).contains(&node)) else { return false };
    let (children, index) = (tree.children(group), tree.index_of(group, child));
    let beyond = if after { &children[index + 1..] } else { &children[..index] };
    if beyond.is_empty() { tree.adjacent_node(child, side).is_some() } else { beyond.iter().any(|&c| tree.takes_room(c)) }
}

/// How close to an edge of a window a drop still means "beside it": a quarter of the way across,
/// and no further than `DROP_EDGE_MOST` pixels (before scaling). The middle of a large tile is then
/// most of it: the two trade places unless the drop is plainly at an edge.
const DROP_EDGE: f64 = 0.25;
const DROP_EDGE_MOST: f64 = 120.0;

/// The edge of `r` that `pt` is at, if it is at one: the split a drop there asks for, and whether
/// that is after (1) or before (0) what is there. `level`: `r` is as high as the tile the window is
/// carried from, and its top is its middle: a window carried by its title bar along a row is at the
/// top of the tiles all the way, and is not asking to go above each of them.
fn edge_at(r: Rect, pt: Point, scale: f64, level: bool) -> Option<(Orientation, usize)> {
    use Orientation::{Horizontal, Vertical};
    let (x, y, width, height) = ((pt.x - r.left) as f64, (pt.y - r.top) as f64, r.width().max(1) as f64, r.height().max(1) as f64);
    let reach = |length: f64| (length * DROP_EDGE).min(DROP_EDGE_MOST * scale);
    // How far into the reach of each edge the point is: 1 where that ends.
    let top = if level { f64::INFINITY } else { y / reach(height) };
    let edges = [(x / reach(width), Horizontal, 0), ((width - x) / reach(width), Horizontal, 1), (top, Vertical, 0), ((height - y) / reach(height), Vertical, 1)];
    edges.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).filter(|edge| edge.0 <= 1.0).map(|(_, orientation, after)| (orientation, after))
}

/// Drops `node` on `target`, a window or a row or column. At an `edge` of it (see `edge_at`) it becomes
/// the neighbour on that side (splitting the tile when its row or column runs the other way); in the
/// middle the two trade places.
fn drop_on(tree: &mut Tree, node: NodeId, target: NodeId, edge: Option<(Orientation, usize)>, min_size: fn(WindowId) -> Option<Point>) -> Result<(), Error> {
    use Orientation::Vertical;

    // On a copy, so that a drop that does not fit changes nothing.
    let mut test = tree.clone();
    let parent = test.parent(node).ok_or(Error::Argument)?;
    if let Some((orientation, after)) = edge {
        let beside = test.parent(target).ok_or(Error::Argument)?;
        if parent == beside && test.can_resize_in(beside, orientation) && test.index_of(beside, node) + 1 == test.index_of(beside, target) + 2 * after {
            return Ok(()); // already there
        }
        let made = !test.can_resize_in(beside, orientation);
        // (Within its own row or column it only changes places; in a grid column it changes rows, which keep their shares.)
        if parent == beside && !made && !test.node(beside).grid_column { test.detach(parent, node) } else { test.vacate(node) }
        if made {
            wrap_in_split(&mut test, target, orientation == Vertical)?;
        }
        let beside = test.parent(target).ok_or(Error::Argument)?;
        test.insert(beside, test.index_of(beside, target) + after, node);
    } else {
        test.swap(node, target);
    }
    if test.is_attached(parent) {
        test.cleanup(parent);
    }
    test.measure(&min_size);
    test.arrange().map_err(|_| TilingError::TargetCannotFit)?;
    *tree = test;
    Ok(())
}

/// What a node dropped at `pt` lands on: a window that is not in it.
fn drop_target(tree: &Tree, node: NodeId, pt: Point) -> Option<NodeId> {
    // Over its own tile it goes nowhere, not even to a neighbour across the gap.
    let own = tree.computed_rect(node);
    if own.width() > 0 && own.contains(pt) {
        return None;
    }
    let (all, carried) = (tree.nodes(tree.root), tree.nodes(node));
    let windows = || all.iter().copied().filter(|&x| tree.is_window(x) && !carried.contains(&x));
    // How far outside a node's rectangle the point is.
    let far = |x: NodeId| {
        let r = tree.computed_rect(x);
        (r.left - pt.x).max(pt.x - r.right).max(r.top - pt.y).max(pt.y - r.bottom)
    };
    windows()
        .find(|&x| tree.computed_rect(x).contains(pt))
        // In the gap between tiles, the nearer of them: there is no dead ground to cross on the way
        // from one to the next, and nothing is let go by being dropped a few pixels off.
        .or_else(|| windows().filter(|&x| tree.parent(x).is_some_and(|p| far(x) <= tree.node(p).spacing)).min_by_key(|&x| far(x)))
}

/// Tiles `node` at a side of the whole area, the way windows are snapped to screen edges: at the left
/// or right a column of its own (an empty one of the grid if it is there), in a corner the upper or
/// lower half of the column at that side; the others share the rest, and alone it fills the area.
/// Returns what stands for `node` now, and the column and the tile in it to give half of it to, once
/// the tree has been arranged.
fn snap_node(tree: &mut Tree, mut node: NodeId, area: Area) -> Result<(NodeId, Option<(NodeId, NodeId)>), TilingError> {
    use Area::*;
    if let Some(parent) = tree.parent(node) {
        tree.vacate(node);
        tree.cleanup(parent);
    }
    tree.reorient_root(Orientation::Horizontal);
    // What is carried gives up its empty cells as the rest did, if that ended the grid.
    if tree.grid.is_none() {
        tree.give_up_empty_cells(node);
        if let &[only] = tree.children(node) {
            tree.detach(node, only);
            node = only;
        }
    }
    let (root, left, upper) = (tree.root, matches!(area, Left | TopLeft | BottomLeft), matches!(area, TopLeft | TopRight));
    let columns = tree.children(root).to_vec();
    let edge = if left { columns.first() } else { columns.last() }.copied();
    // A corner is half of a column when there are others beside it; otherwise it is the whole side.
    let corner = matches!(area, TopLeft | TopRight | BottomLeft | BottomRight) && columns.iter().filter(|&&c| tree.takes_room(c)).count() > 1;
    if let Some(cell) = edge.filter(|&e| tree.is_empty_cell(e) && !matches!(area, Middle | Full)) {
        tree.replace(cell, node);
        return Ok((node, None));
    }
    if let Some(mut column) = edge.filter(|_| corner) {
        if !tree.can_resize_in(column, Orientation::Vertical) {
            wrap_in_split(tree, column, true)?;
            column = tree.parent(column).unwrap_or(column);
        }
        // An empty row of a grid column at that corner is taken as it is.
        let took = tree.insert(column, if upper { 0 } else { tree.children(column).len() }, node);
        return Ok((node, (!took).then_some((column, node))));
    }
    let index = match area {
        Middle => columns.len() / 2,
        _ if left => 0,
        _ => columns.len(),
    };
    tree.attach_at(root, index, node);
    Ok((node, Some((root, node))))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESKTOP: DesktopId = 1;
    const WORK_AREA: Rect = Rect::new(0, 0, 1920, 1080);
    const POSITION: Rect = Rect::new(10, 20, 300, 400);

    // Every mock window is an Explorer window.
    fn min_size(_: WindowId) -> Option<Point> {
        Some(Point::new(161, 243))
    }

    fn workspace() -> TilingWorkspace {
        let mut ws = TilingWorkspace::new(min_size);
        ws.register_desktop(DESKTOP, WORK_AREA, Orientation::Horizontal).unwrap();
        ws
    }

    /// Registers `count` windows side by side at the top level.
    fn with_windows(count: isize) -> (TilingWorkspace, Vec<NodeId>) {
        let mut ws = workspace();
        let nodes = (1..=count).map(|h| ws.register_window(h, Some(DESKTOP), POSITION, 100).unwrap()).collect();
        (ws, nodes)
    }

    fn layout(ws: &mut TilingWorkspace) {
        let tree = ws.tree_mut(DESKTOP).unwrap();
        tree.work_area = Rect::new(0, 0, 2000, 2000);
        tree.measure(&min_size);
        tree.arrange().unwrap();
    }

    fn order(ws: &TilingWorkspace) -> Vec<NodeId> {
        let tree = ws.tree(DESKTOP).unwrap();
        tree.children(tree.root).to_vec()
    }

    fn center(ws: &TilingWorkspace, node: NodeId) -> Point {
        ws.tree(DESKTOP).unwrap().computed_rect(node).center()
    }

    /// Minimum sizes for the property test: none, small, medium or large, by the window's number.
    fn sized(hwnd: WindowId) -> Option<Point> {
        [None, Some(Point::new(161, 243)), Some(Point::new(400, 300)), Some(Point::new(940, 500))][(hwnd % 4) as usize]
    }

    /// The tree as text: what is in what, in which order. An operation that "changes nothing" leaves this alone.
    fn shape(tree: &Tree, node: NodeId) -> String {
        let inner = tree.children(node).iter().map(|&c| shape(tree, c)).collect::<Vec<_>>().join(" ");
        match &tree.node(node).kind {
            Kind::Window(hwnd) => hwnd.to_string(),
            Kind::EmptyCell => "_".into(),
            Kind::Split { orientation, .. } => format!("{}[{inner}]", if *orientation == Orientation::Horizontal { 'H' } else { 'V' }),
        }
    }

    /// Half of the time a grid to split the display up into, of whatever kind.
    fn any_grid(rng: &mut crate::prop::Rng) -> Option<Grid> {
        rng.flip().then(|| {
            let mut grid = Grid::regular(rng.range(1, 6), rng.range(1, 4), crate::grid::WIDE[rng.below(4)].0, rng.range(20, 80));
            // And shaped by hand from there, some of the time.
            for _ in 0..rng.below(4) {
                let (column, row) = (rng.below(6), rng.below(4));
                match rng.below(4) {
                    0 => grid.divide(column, rng.flip().then_some(row), rng.range(0, 1000) as f64 / 1000.0),
                    1 => _ = grid.add_column(column, rng.flip()),
                    2 => _ = grid.add_row(column, row, rng.flip()),
                    _ => _ = grid.remove(column, row),
                }
            }
            grid
        })
    }

    /// Whatever the user does, in whatever order, on whatever display, dragging windows alone or whole
    /// rows and columns with them: the tree stays a tree, every window in it once and no group of one
    /// (`Tree::check_structure`), and once it is laid out the way the service lays it out, the tiles
    /// fill the work area without overlapping and no window is smaller than it can be
    /// (`Tree::check_geometry`). Operations that promise to change nothing when they fail do not, a
    /// resize never makes a layout impossible, `move_before` puts the node before its anchor, and what
    /// is dropped lands where its preview showed it.
    #[test]
    fn any_sequence_of_operations_leaves_a_sound_layout() {
        crate::prop::check(1000, |rng| {
            let mut area = Rect::offset_and_size(rng.range(-3000, 3000), rng.range(-2000, 2000), rng.range(1000, 5120), rng.range(700, 2880));
            let mut ws = TilingWorkspace::new(sized);
            ws.rules = Rules::built_in(layout::LAYOUTS[rng.below(layout::LAYOUTS.len())].0);
            let scale = [1.0, 1.25, 1.5, 2.0][rng.below(4)];
            ws.layout = Hints::for_display(area, scale);
            ws.grid = any_grid(rng);
            (ws.drop_zones, ws.scale) = (rng.flip(), scale);
            ws.register_desktop(DESKTOP, area, ws.layout.orientation).unwrap();
            let spacing = rng.range(0, 24);
            for step in 0..40 {
                let tree = ws.tree(DESKTOP).unwrap();
                // What can be picked up: windows and nested groups, never the empty cells, nor a column
                // that is nothing but empty cells.
                let nodes: Vec<NodeId> = tree.nodes(tree.root).into_iter().skip(1).filter(|&n| !tree.windows(n).is_empty()).collect();
                let windows: Vec<WindowId> = nodes.iter().filter_map(|&n| tree.hwnd(n)).collect();
                let (node, other, hwnd) = (rng.pick(&nodes), rng.pick(&nodes), rng.pick(&windows));
                let pt = Point::new(rng.range(area.left - 40, area.right + 40), rng.range(area.top - 40, area.bottom + 40));
                let (before, operation) = (shape(tree, tree.root), rng.below(22));
                let fresh = step as WindowId + 1;
                // What a preview said a drop would do, to be held against what the drop then did.
                let mut shown: Option<(NodeId, Preview)> = None;
                let result: Result<(), Error> = match (operation, node, hwnd) {
                    (0..=3, ..) => ws.register_window(fresh, Some(DESKTOP), POSITION, rng.range(1, 4) as usize).map(|n| ws.set_focus(n)),
                    (4, _, Some(hwnd)) => ws.unregister_window(hwnd, rng.flip()),
                    (5, Some(node), _) => {
                        ws.set_focus(node);
                        Ok(())
                    }
                    (6 | 7, Some(node), _) => {
                        let whole = rng.flip();
                        shown = ws.preview_move_node(node, pt, whole).map(|preview| (node, preview));
                        ws.move_node(node, pt, whole)
                    }
                    (8, ..) => ws.join_window(fresh, DESKTOP, POSITION, pt).map(|_| ()),
                    (9, _, Some(hwnd)) => {
                        ws.open_next(ws.find_window(hwnd).unwrap().1, [Orientation::Horizontal, Orientation::Vertical][rng.below(2)]);
                        Ok(())
                    }
                    (10, _, Some(hwnd)) => {
                        // A window dragged with Shift: its row or column goes with it.
                        shown = ws.preview_move(hwnd, pt, true).map(|preview| (ws.find_window(hwnd).unwrap().1, preview));
                        ws.move_window(hwnd, pt, true)
                    }
                    (11, Some(node), _) => {
                        let anchor = other.unwrap_or(node);
                        let result = ws.move_before(node, anchor);
                        let tree = ws.tree(DESKTOP).unwrap();
                        if result.is_ok() {
                            let group = tree.parent(node).unwrap();
                            assert_eq!((Some(group), tree.index_of(group, node) + 1), (tree.parent(anchor), tree.index_of(group, anchor)), "step {step}: not before its anchor");
                        }
                        result
                    }
                    (12, Some(node), _) => ws.move_after(node, other.unwrap_or(node)),
                    (13, Some(node), _) => ws.move_out_of_group(node),
                    (14 | 16, _, Some(hwnd)) => {
                        let (area, whole) = ([Area::Full, Area::Left, Area::Right, Area::Middle, Area::TopLeft, Area::TopRight, Area::BottomLeft, Area::BottomRight][rng.below(8)], operation == 16);
                        shown = ws.preview_snap(hwnd, area, whole).map(|preview| (ws.find_window(hwnd).unwrap().1, preview));
                        ws.snap_window(hwnd, area, whole)
                    }
                    (17, _, Some(hwnd)) => {
                        let old = ws.tree(DESKTOP).unwrap().computed_rect(ws.find_window(hwnd).unwrap().1);
                        let new = Rect::new(old.left + rng.range(-300, 300) * rng.below(2) as i32, old.top + rng.range(-300, 300) * rng.below(2) as i32, old.right + rng.range(-300, 300) * rng.below(2) as i32, old.bottom + rng.range(-300, 300) * rng.below(2) as i32);
                        ws.resize_window(hwnd, new, old).map(|_| ())
                    }
                    (18, _, Some(hwnd)) => ws.register_window_with(fresh, ws.find_window(hwnd).unwrap().1, POSITION).map(|_| ()),
                    (19, ..) => {
                        // The taskbar moved, or the resolution changed.
                        area = Rect::offset_and_size(area.left, area.top, rng.range(1000, 5120), rng.range(700, 2880));
                        ws.tree_mut(DESKTOP).unwrap().work_area = area;
                        Ok(())
                    }
                    (21, ..) => {
                        let split = any_grid(rng);
                        ws.set_grid(DESKTOP, split, rng.range(1, 4) as usize);
                        Ok(())
                    }
                    (20, ..) => {
                        ws.settle_near(DESKTOP, &|hwnd| Rect::offset_and_size(hwnd as i32 * 211 % 1500, hwnd as i32 * 97 % 800, 600, 400), &|a, b| a % 3 == b % 3);
                        Ok(())
                    }
                    _ => Ok(()),
                };
                let fitted = |ws: &mut TilingWorkspace| {
                    let tree = ws.tree_mut(DESKTOP).unwrap();
                    tree.measure(&sized);
                    tree.arrange().is_ok()
                };
                if matches!(operation, 8 | 14 | 16 | 18) && result.is_err() || operation == 9 {
                    let tree = ws.tree(DESKTOP).unwrap();
                    assert_eq!(before, shape(tree, tree.root), "step {step}: operation {operation} changed the tree, and was not to");
                }
                // What the service does after every change: style the groups, lay them out, and take the
                // newest window out of the tiling until the rest fits.
                let tree = ws.tree_mut(DESKTOP).unwrap();
                for n in tree.nodes(tree.root) {
                    if tree.is_split(n) {
                        tree.node_mut(n).spacing = spacing;
                    }
                }
                tree.check_structure();
                let mut fits = fitted(&mut ws);
                assert!(fits || operation != 17, "step {step}: a resize left a layout that cannot be");
                if let (Some((node, preview)), true, true) = (shown, fits, result.is_ok()) {
                    let tree = ws.tree(DESKTOP).unwrap();
                    let carried: Vec<(Rect, WindowId)> = preview.carried.iter().map(|&(_, hwnd)| (tree.computed_rect(tree.find_node(hwnd).unwrap()), hwnd)).collect();
                    assert_eq!((preview.rect, &preview.carried), (outer_rect(tree, node), &carried), "step {step}: what was dropped is not where its preview was");
                }
                while !fits {
                    let tree = ws.tree(DESKTOP).unwrap();
                    let newest = tree.windows(tree.root).into_iter().max().and_then(|n| tree.hwnd(n)).expect("an empty tree fits");
                    ws.unregister_window(newest, true).unwrap();
                    fits = fitted(&mut ws);
                }
                let tree = ws.tree_mut(DESKTOP).unwrap();
                tree.gc();
                tree.check_structure();
                tree.check_geometry(&sized);
            }
        });
    }

    #[test]
    fn desktops() {
        let mut ws = workspace();
        assert_eq!(Err(Error::Argument), ws.register_desktop(DESKTOP, WORK_AREA, Orientation::Horizontal));
        assert!(ws.tree(DESKTOP).is_some());
        assert!(ws.tree(2).is_none());
    }

    #[test]
    fn register_and_find_windows() {
        let mut ws = workspace();
        assert!(!ws.has_window(1));
        assert!(ws.find_window(1).is_none());
        assert!(ws.original_position(1).is_none());
        assert_eq!(Err(Error::Argument), ws.unregister_window(1, true));

        let node = ws.register_window(1, Some(DESKTOP), POSITION, 100).unwrap();
        assert_eq!(Some((DESKTOP, node)), ws.find_window(1));
        assert_eq!(Some(POSITION), ws.original_position(1));
        assert_eq!(Err(Error::AlreadyRegistered), ws.register_window(1, Some(DESKTOP), POSITION, 100).map(|_| ()));
        assert_eq!(Err(Error::InvalidWindow), ws.register_window(2, None, POSITION, 100).map(|_| ()));
    }

    #[test]
    fn focus_and_adjacent_windows() {
        let (mut ws, n) = with_windows(5);
        assert_eq!(None, ws.focus(DESKTOP));
        for d in [Direction::Left, Direction::Up, Direction::Right, Direction::Down] {
            assert_eq!(Err(TilingError::MissingTarget), ws.focus_and_adjacent_window(DESKTOP, d));
        }
        ws.set_focus(n[2]);
        assert_eq!(Some(n[2]), ws.focus(DESKTOP));
        assert_eq!(Ok((n[2], n[1])), ws.focus_and_adjacent_window(DESKTOP, Direction::Left));
        assert_eq!(Ok((n[2], n[3])), ws.focus_and_adjacent_window(DESKTOP, Direction::Right));
        assert_eq!(Err(TilingError::MissingAdjacentWindow), ws.focus_and_adjacent_window(DESKTOP, Direction::Up));
        assert_eq!(Err(TilingError::MissingAdjacentWindow), ws.focus_and_adjacent_window(DESKTOP, Direction::Down));
        ws.set_focus(n[0]);
        assert_eq!(Err(TilingError::MissingAdjacentWindow), ws.focus_and_adjacent_window(DESKTOP, Direction::Left));
    }

    #[test]
    fn move_node_flat() {
        let (mut ws, n) = with_windows(2);
        layout(&mut ws);
        ws.move_node(n[0], center(&ws, n[1]), false).unwrap();
        assert_eq!(vec![n[1], n[0]], order(&ws));
    }

    #[test]
    fn move_node_flat_long() {
        let (mut ws, n) = with_windows(5);
        layout(&mut ws);
        let step = |ws: &mut TilingWorkspace, node: usize, onto: usize, expected: [usize; 5]| {
            ws.move_node(n[node], center(ws, n[onto]), false).unwrap();
            layout(ws);
            assert_eq!(expected.map(|i| n[i]).to_vec(), order(ws));
        };
        step(&mut ws, 0, 1, [1, 0, 2, 3, 4]);
        step(&mut ws, 2, 1, [2, 1, 0, 3, 4]);
        step(&mut ws, 4, 2, [4, 2, 1, 0, 3]);
        step(&mut ws, 1, 0, [4, 2, 0, 1, 3]);
    }

    #[test]
    fn resize_stops_at_the_neighbours_minimum() {
        let (mut ws, n) = with_windows(3);
        layout(&mut ws);
        let rect = |ws: &TilingWorkspace, node| ws.tree(DESKTOP).unwrap().computed_rect(node);
        let (old, third) = (rect(&ws, n[0]), rect(&ws, n[2]));
        // The right edge is dragged 1000px: the neighbour gives what it can, nobody else moves.
        let past = ws.resize_window(1, Rect::new(old.left, old.top, old.right + 1000, old.bottom), old).unwrap();
        layout(&mut ws);
        assert!((rect(&ws, n[1]).width() - 161).abs() <= 1);
        assert_eq!(third, rect(&ws, n[2]));
        assert!((old.right + 1000 - rect(&ws, n[0]).right - past.x).abs() <= 1 && past.y == 0, "{past:?}");
        // An edge without a neighbour cannot move at all.
        assert_eq!(Point::new(-50, 0), ws.resize_window(1, Rect::new(old.left - 50, old.top, old.right, old.bottom), old).unwrap());
    }

    #[test]
    fn drop_position_decides_the_tiling() {
        let (mut ws, n) = with_windows(3);
        ws.drop_zones = true;
        layout(&mut ws);
        let at = |ws: &TilingWorkspace, node, fx: f64, fy: f64| {
            let r = ws.tree(DESKTOP).unwrap().computed_rect(node);
            Point::new(r.left + (r.width() as f64 * fx) as i32, r.top + (r.height() as f64 * fy) as i32)
        };
        // An edge reaches a quarter of the way across and no further than 120px: beyond that is the
        // middle, where the two trade places. So is the top of a tile as high as the one the window comes from.
        let r = ws.tree(DESKTOP).unwrap().computed_rect(n[2]);
        let (middle, mid_y) = (ws.preview_move(1, r.center(), false), r.center().y);
        assert_ne!(middle, ws.preview_move(1, Point::new(r.right - 119, mid_y), false));
        assert_eq!(middle, ws.preview_move(1, Point::new(r.right - 121, mid_y), false));
        assert_eq!(middle, ws.preview_move(1, Point::new(r.center().x, r.top + 15), false));
        assert_eq!(middle, ws.preview_move(1, Point::new(r.center().x, r.top + 60), false));
        // On a display scaled to 150% an edge reaches half as far again.
        let near = Point::new(r.right - 150, mid_y);
        assert_eq!((None, Some((Orientation::Horizontal, 1))), (edge_at(r, near, 1.0, true), edge_at(r, near, 1.5, true)));
        // Right edge of the last window: goes there.
        ws.move_window(1, at(&ws, n[2], 0.9, 0.5), false).unwrap();
        assert_eq!(vec![n[1], n[2], n[0]], order(&ws));
        // Bottom centre: tiled vertically, below.
        ws.move_window(1, at(&ws, n[1], 0.5, 0.97), false).unwrap();
        let tree = ws.tree(DESKTOP).unwrap();
        let split = tree.parent(n[0]).unwrap();
        assert!(tree.can_resize_in(split, Orientation::Vertical));
        assert_eq!(&[n[1], n[0]], tree.children(split));
        assert_eq!(&[split, n[2]], tree.children(tree.root));
        assert_eq!(tree.computed_rect(n[1]).bottom, tree.computed_rect(n[0]).top);
        // Dropped there again it would change nothing: there the two trade places instead.
        ws.move_window(1, at(&ws, n[1], 0.5, 0.97), false).unwrap();
        assert_eq!(&[n[0], n[1]], ws.tree(DESKTOP).unwrap().children(split));
        // Middle: the two trade places.
        ws.move_window(1, at(&ws, n[2], 0.5, 0.5), false).unwrap();
        let tree = ws.tree(DESKTOP).unwrap();
        assert_eq!((&[n[2], n[1]][..], &[split, n[0]][..]), (tree.children(split), tree.children(tree.root)));
    }

    #[test]
    fn a_window_that_is_not_tiled_joins_where_it_is_dropped() {
        let (mut ws, n) = with_windows(2);
        ws.drop_zones = true;
        layout(&mut ws);
        let r = ws.tree(DESKTOP).unwrap().computed_rect(n[1]);
        // At the right edge of the last window: a tile of its own there, and the others make room.
        let preview = ws.preview_join(9, DESKTOP, Point::new(r.right - 5, r.center().y)).unwrap();
        assert!(preview.rect.left > r.left && preview.rect.right == r.right && preview.others.len() == 2);
        // In the middle of it: the half of it nearer the cursor, across its longer side.
        let (upper, lower) = (Rect { bottom: r.center().y, ..r }, Rect { top: r.center().y, ..r });
        let preview = Preview { rect: lower, window: Some(9), others: vec![(upper, 2)], ..Preview::default() };
        assert_eq!(Some(preview), ws.preview_join(9, DESKTOP, Point::new(r.center().x, r.center().y + 10)));
        // Nothing of this has happened yet.
        assert!(!ws.has_window(9) && ws.tree(DESKTOP).unwrap().windows(ws.tree(DESKTOP).unwrap().root).len() == 2);
        // A wide tile in a row gives the half of it, and the other tiles of the row keep theirs.
        let tree = ws.tree_mut(DESKTOP).unwrap();
        tree.work_area = Rect::new(0, 0, 4000, 1000);
        tree.arrange().unwrap();
        let r = ws.tree(DESKTOP).unwrap().computed_rect(n[1]);
        let (left, right) = (Rect { right: r.center().x, ..r }, Rect { left: r.center().x, ..r });
        let preview = Preview { rect: left, window: Some(9), others: vec![(right, 2)], ..Preview::default() };
        assert_eq!(Some(preview), ws.preview_join(9, DESKTOP, Point::new(r.center().x - 10, r.center().y)));
    }

    #[test]
    fn the_gap_between_tiles_belongs_to_the_nearer_one() {
        let (mut ws, n) = with_windows(3);
        ws.drop_zones = true;
        let tree = ws.tree_mut(DESKTOP).unwrap();
        let root = tree.root;
        tree.node_mut(root).spacing = 20;
        layout(&mut ws);
        // Between the second window and the third: on neither, and yet somewhere to drop a window.
        let r = ws.tree(DESKTOP).unwrap().computed_rect(n[1]);
        let gap = Point::new(r.right + 10, r.center().y);
        assert!(ws.tree(DESKTOP).unwrap().windows(root).iter().all(|&x| !ws.tree(DESKTOP).unwrap().computed_rect(x).contains(gap)));
        // The first window dropped there goes between the two.
        ws.move_window(1, gap, false).unwrap();
        assert_eq!(vec![n[1], n[0], n[2]], order(&ws));
    }

    /// With Shift what moves is the row or column the window is in, and what it is aimed at is the one
    /// under the cursor: a browser beside a column of three terminals trades places with all three,
    /// from either side; at an edge of the browser the column goes beside it; over its own column it
    /// goes nowhere. Without Shift, one window trades places with one.
    #[test]
    fn shift_carries_the_whole_row_or_column() {
        let (mut ws, n) = with_windows(2);
        for hwnd in [3, 4] {
            ws.open_next(ws.find_window(hwnd - 1).unwrap().1, Orientation::Vertical);
            ws.register_window(hwnd, Some(DESKTOP), POSITION, 100).unwrap();
        }
        ws.drop_zones = true;
        layout(&mut ws);
        let tree = ws.tree(DESKTOP).unwrap();
        let (column, rect) = (tree.parent(n[1]).unwrap(), |hwnd| tree.computed_rect(tree.find_node(hwnd).unwrap()));
        assert_eq!("H[1 V[2 3 4]]", shape(tree, tree.root));
        let (firefox, terminals) = (rect(1), [2, 3, 4].map(rect));
        let after = |ws: &TilingWorkspace| shape(ws.tree(DESKTOP).unwrap(), ws.tree(DESKTOP).unwrap().root);
        // The browser on a terminal: the terminals go where it was, it goes where they were.
        let moved = |r: Rect| Rect { left: r.left - firefox.width(), right: r.right - firefox.width(), ..r };
        let swap = ws.preview_move(1, terminals[1].center(), true).unwrap();
        assert_eq!((outer_rect(tree, column), true), (swap.rect, swap.swap));
        assert_eq!(vec![(moved(terminals[0]), 2), (moved(terminals[1]), 3), (moved(terminals[2]), 4)], swap.others);
        // A terminal on the browser: the same, the terminal with its column.
        let back = ws.preview_move(3, firefox.center(), true).unwrap();
        assert_eq!((moved(terminals[1]), vec![(moved(terminals[0]), 2), (moved(terminals[2]), 4)]), (back.rect, back.carried));
        // Over its own column: it stays as it is.
        let own = Preview { rect: terminals[1], window: Some(3), carried: vec![(terminals[0], 2), (terminals[2], 4)], ..Preview::default() };
        assert_eq!(Some(own), ws.preview_move(3, terminals[0].center(), true));
        ws.move_window(3, terminals[0].center(), true).unwrap();
        assert_eq!("H[1 V[2 3 4]]", after(&ws));
        // Without Shift, the browser and one terminal.
        let mut single = ws.preview_move(1, terminals[1].center(), false).unwrap();
        assert_eq!((terminals[1], vec![(Rect { right: firefox.right, ..firefox }, 3)]), (single.rect, std::mem::take(&mut single.others)));
        ws.move_window(3, firefox.center(), true).unwrap();
        assert_eq!("H[V[2 3 4] 1]", after(&ws));
        // At the bottom edge of the browser, the column goes below it.
        layout(&mut ws);
        let firefox = ws.tree(DESKTOP).unwrap().computed_rect(n[0]);
        ws.move_window(2, Point::new(firefox.center().x, firefox.bottom - 10), true).unwrap();
        assert_eq!("H[V[1 V[2 3 4]]]", after(&ws));
    }

    /// `count` windows one above the other.
    fn column(count: isize) -> (TilingWorkspace, Vec<NodeId>) {
        let mut ws = TilingWorkspace::new(min_size);
        ws.register_desktop(DESKTOP, WORK_AREA, Orientation::Vertical).unwrap();
        let nodes = (1..=count).map(|h| ws.register_window(h, Some(DESKTOP), POSITION, 100).unwrap()).collect();
        ws.drop_zones = true;
        layout(&mut ws);
        (ws, nodes)
    }

    /// What carrying the window shows along a straight line, pixel by pixel from `from` up to `to`:
    /// each preview with the point it begins at.
    fn along(ws: &TilingWorkspace, hwnd: WindowId, from: Point, to: Point, whole: bool) -> Vec<(Point, Option<Preview>)> {
        along_every(1, ws, hwnd, from, to, whole)
    }

    fn along_every(pixels: i32, ws: &TilingWorkspace, hwnd: WindowId, from: Point, to: Point, whole: bool) -> Vec<(Point, Option<Preview>)> {
        let steps = (to.x - from.x).abs().max((to.y - from.y).abs()) / pixels;
        let mut runs: Vec<(Point, Option<Preview>)> = Vec::new();
        for i in 0..steps {
            let pt = Point::new(from.x + (to.x - from.x) * i / steps, from.y + (to.y - from.y) * i / steps);
            let preview = ws.preview_move(hwnd, pt, whole);
            if runs.last().is_none_or(|(_, last)| *last != preview) {
                runs.push((pt, preview));
            }
        }
        runs
    }

    /// The user's case: a window carried down over the one below it is offered the swap all the
    /// way, from its top until its bottom edge, where it would go below it. Never nothing.
    #[test]
    fn a_window_carried_down_over_the_one_below_is_offered_the_swap() {
        let (ws, n) = column(3);
        let b = ws.tree(DESKTOP).unwrap().computed_rect(n[1]);
        let x = b.center().x;
        let (swap, below) = (ws.preview_move(1, b.center(), false), ws.preview_move(1, Point::new(x, b.bottom - 1), false));
        assert!(swap.as_ref().is_some_and(|swap| swap.swap) && below != swap);
        assert_eq!(vec![(Point::new(x, b.top + 1), swap), (Point::new(x, b.bottom - 120), below)], along(&ws, 1, Point::new(x, b.top + 1), Point::new(x, b.bottom), false));
    }

    /// The same from below, and sideways along a row, at the middle of it and on the title bars.
    #[test]
    fn a_window_carried_over_its_neighbour_is_offered_the_swap() {
        let (ws, n) = column(3);
        let b = ws.tree(DESKTOP).unwrap().computed_rect(n[1]);
        let x = b.center().x;
        let (swap, above) = (ws.preview_move(3, b.center(), false), ws.preview_move(3, Point::new(x, b.top), false));
        assert!(swap.as_ref().is_some_and(|swap| swap.swap) && above != swap);
        assert_eq!(vec![(Point::new(x, b.bottom - 1), swap), (Point::new(x, b.top + 120), above)], along(&ws, 3, Point::new(x, b.bottom - 1), Point::new(x, b.top - 1), false));
        let (mut ws, n) = with_windows(3);
        ws.drop_zones = true;
        layout(&mut ws);
        let b = ws.tree(DESKTOP).unwrap().computed_rect(n[1]);
        for y in [b.center().y, b.top + 15] {
            let (swap, beside) = (ws.preview_move(1, b.center(), false), ws.preview_move(1, Point::new(b.right - 1, b.center().y), false));
            assert!(swap.as_ref().is_some_and(|swap| swap.swap) && beside != swap);
            assert_eq!(vec![(Point::new(b.left + 1, y), swap), (Point::new(b.right - b.width() / 4, y), beside)], along(&ws, 1, Point::new(b.left + 1, y), Point::new(b.right, y), false));
        }
    }

    /// Over any layout, along a line across or down through the middle of a tile, carrying a window
    /// shows at most an edge, the middle and the other edge: never the middle again after an edge.
    /// It shows nothing over the tile the window comes from, and only there.
    #[test]
    fn a_tile_is_crossed_edge_middle_edge() {
        crate::prop::check(30, |rng| {
            let area = Rect::offset_and_size(rng.range(-3000, 3000), rng.range(-2000, 2000), rng.range(1000, 5120), rng.range(700, 2880));
            let mut ws = TilingWorkspace::new(|_| None);
            ws.rules = Rules::built_in(layout::LAYOUTS[rng.below(layout::LAYOUTS.len())].0);
            let scale = [1.0, 1.25, 1.5, 2.0][rng.below(4)];
            (ws.layout, ws.grid, ws.drop_zones, ws.scale) = (Hints::for_display(area, scale), any_grid(rng), true, scale);
            ws.register_desktop(DESKTOP, area, ws.layout.orientation).unwrap();
            let tree = ws.tree_mut(DESKTOP).unwrap();
            let root = tree.root;
            tree.node_mut(root).spacing = rng.range(0, 24);
            for hwnd in 1..=rng.range(2, 8) as WindowId {
                let node = ws.register_window(hwnd, Some(DESKTOP), POSITION, rng.range(1, 4) as usize).unwrap();
                if rng.flip() {
                    ws.set_focus(node);
                }
            }
            let tree = ws.tree_mut(DESKTOP).unwrap();
            tree.measure(&|_| None);
            tree.arrange().unwrap();
            let tree = ws.tree(DESKTOP).unwrap();
            let windows = tree.windows(tree.root);
            let carried = rng.pick(&windows).unwrap();
            let (hwnd, own) = (tree.hwnd(carried).unwrap(), tree.computed_rect(carried));
            let nothing = |preview: &Option<Preview>| preview.as_ref().is_none_or(|p| p.rect == own && p.others.is_empty());
            for &tile in &windows {
                let (r, c) = (tree.computed_rect(tile), tree.computed_rect(tile).center());
                for (from, to) in [(Point::new(r.left + 1, c.y), Point::new(r.right, c.y)), (Point::new(c.x, r.top + 1), Point::new(c.x, r.bottom))] {
                    let runs = along_every(5, &ws, hwnd, from, to, false);
                    let shown: Vec<&Option<Preview>> = runs.iter().map(|(_, preview)| preview).collect();
                    let shape = shape(tree, tree.root);
                    if tile == carried {
                        assert!(shown.iter().all(|p| nothing(p)), "{shape}: over its own tile {hwnd} shows {runs:?}");
                        continue;
                    }
                    assert!(shown.iter().all(|p| !nothing(p)), "{shape}: {hwnd} over {r:?} shows nothing somewhere: {runs:?}");
                    let again = (2..shown.len()).any(|i| shown[..i - 1].contains(&shown[i]));
                    assert!(shown.len() <= 3 && !again, "{shape}: {hwnd} across {r:?} from {from:?} shows {runs:?}");
                }
            }
        });
    }

    fn arranged(ws: &mut TilingWorkspace, node: NodeId) -> Rect {
        let tree = ws.tree_mut(DESKTOP).unwrap();
        tree.measure(&min_size);
        tree.arrange().unwrap();
        tree.computed_rect(node)
    }

    #[test]
    fn a_display_split_up_into_a_grid_keeps_its_cells() {
        use crate::grid::Wide;
        let mut ws = TilingWorkspace::new(min_size);
        ws.grid = Some(Grid::regular(3, 1, Wide::None, 50));
        ws.register_desktop(DESKTOP, WORK_AREA, Orientation::Horizontal).unwrap();
        let thirds = [Rect::new(0, 0, 640, 1080), Rect::new(640, 0, 1280, 1080), Rect::new(1280, 0, 1920, 1080)];
        // The first window goes into the middle third, and alone it fills the display: an empty
        // third takes no room.
        let a = ws.register_window(1, Some(DESKTOP), POSITION, 100).unwrap();
        assert_eq!(WORK_AREA, arranged(&mut ws, a));
        let b = ws.register_window(2, Some(DESKTOP), POSITION, 100).unwrap();
        let c = ws.register_window(3, Some(DESKTOP), POSITION, 100).unwrap();
        assert_eq!([thirds[0], thirds[1], thirds[2]], [b, a, c].map(|node| arranged(&mut ws, node)));
        // Every cell is taken: the layout decides about the fourth. What it adds gives way again.
        ws.set_focus(c);
        let d = ws.register_window(4, Some(DESKTOP), POSITION, 100).unwrap();
        assert!(arranged(&mut ws, d).width() > 0 && ws.tree(DESKTOP).unwrap().windows(ws.tree(DESKTOP).unwrap().root).len() == 4);
        ws.unregister_window(4, true).unwrap();
        assert_eq!([thirds[1], thirds[0], thirds[2]], [a, b, c].map(|node| arranged(&mut ws, node)));
        // A window that goes leaves its cell empty, and the others share the display as their
        // cells do.
        ws.unregister_window(2, true).unwrap();
        assert_eq!([Rect::new(0, 0, 960, 1080), Rect::new(960, 0, 1920, 1080)], [a, c].map(|node| arranged(&mut ws, node)));
        // That is where the next window goes, and where a window that was minimised comes back to.
        let e = ws.register_window(5, Some(DESKTOP), POSITION, 100).unwrap();
        assert_eq!(thirds[0], arranged(&mut ws, e));
        ws.unregister_window(5, false).unwrap();
        let root = ws.tree(DESKTOP).unwrap().root;
        let e = ws.register_window_in(5, root, POSITION).unwrap();
        assert_eq!([thirds[0], thirds[1], thirds[2]], [e, a, c].map(|node| arranged(&mut ws, node)));
        // Split up another way, the windows are put in afresh: the focused one first, into the wide cell.
        ws.set_focus(c);
        ws.set_grid(DESKTOP, Some(Grid::regular(2, 2, Wide::Left, 60)), 100);
        let rects: Vec<Rect> = [3, 5, 1].iter().map(|&hwnd| ws.find_window(hwnd).unwrap().1).collect::<Vec<_>>().into_iter().map(|node| arranged(&mut ws, node)).collect();
        assert_eq!(vec![Rect::new(0, 0, 1152, 1080), Rect::new(1152, 0, 1920, 540), Rect::new(1152, 540, 1920, 1080)], rects);
        // Not split up at all, they share the display as the layout has it.
        ws.set_grid(DESKTOP, None, 100);
        let tree = ws.tree(DESKTOP).unwrap();
        assert!(tree.nodes(tree.root).into_iter().all(|node| !tree.is_empty_cell(node)) && tree.windows(tree.root).len() == 3);
        // The last window of a display that is split up closed: nothing is left of what was made of it.
        ws.set_grid(DESKTOP, Some(Grid::regular(3, 2, Wide::Center, 50)), 100);
        [1, 3, 5].into_iter().for_each(|hwnd| ws.unregister_window(hwnd, true).unwrap());
        let tree = ws.tree(DESKTOP).unwrap();
        assert!(tree.children(tree.root).is_empty());
    }

    /// The display of the user who reported a lone window not filling its column: 3440x1440 split into
    /// a wide column and a narrow one of two rows, the layout the display suggests and drop zones, and
    /// `spacing` between tiles (none with native snapping).
    fn users_display(spacing: i32) -> TilingWorkspace {
        let area = Rect::new(0, 0, 3440, 1440);
        let mut ws = TilingWorkspace::new(|_| None);
        (ws.rules, ws.drop_zones) = (Rules::built_in("Auto"), true);
        ws.layout = ws.rules.hints(area, 1.0);
        ws.grid = Some(Grid::of(&[(750, vec![1000]), (250, vec![500, 500])]));
        ws.register_desktop(DESKTOP, area, ws.layout.orientation).unwrap();
        let tree = ws.tree_mut(DESKTOP).unwrap();
        tree.node_mut(tree.root).spacing = spacing;
        ws
    }

    /// As the service tiles a window: into an empty cell if there is any, else beside a window of the same
    /// `program`, else where the layout puts it; then it is focused, and the tree laid out.
    fn tile_as_the_service_does(ws: &mut TilingWorkspace, hwnd: WindowId, program: fn(WindowId) -> &'static str) -> NodeId {
        let tree = ws.tree(DESKTOP).unwrap();
        let empty_cell = tree.nodes(tree.root).into_iter().any(|n| tree.is_empty_cell(n));
        let alike: Vec<NodeId> = tree.windows(tree.root).into_iter().filter(|&n| !empty_cell && tree.hwnd(n).is_some_and(|other| program(other) == program(hwnd))).collect();
        let node = alike.into_iter().find_map(|like| ws.register_window_with(hwnd, like, POSITION).ok()).unwrap_or_else(|| ws.register_window(hwnd, Some(DESKTOP), POSITION, 2).unwrap());
        ws.set_focus(node);
        laid_out(ws);
        node
    }

    fn laid_out(ws: &mut TilingWorkspace) -> &Tree {
        let tree = ws.tree_mut(DESKTOP).unwrap();
        tree.measure(&|_| None);
        tree.arrange().unwrap();
        tree.check_geometry(&|_| None);
        tree
    }

    /// Three terminals and a browser, tiled in the order the user's log has them: the browser shares
    /// the narrow column with a terminal. The terminal goes, and its row is empty: it takes no room, and
    /// the browser has all of the column, gaps or none. A window that comes takes the row back, at its
    /// share, whether the layout opens it there or it is dropped at the bottom edge of the browser; when it
    /// goes, the browser has all of the column again. Its edge cannot be dragged into the empty row.
    #[test]
    fn a_lone_window_fills_its_grid_column() {
        let program: fn(WindowId) -> &'static str = |hwnd| if hwnd == 2 { "firefox" } else { "terminal" };
        for spacing in [0, 4] {
            let mut ws = users_display(spacing);
            let [_, firefox, _, _] = [1, 2, 3, 4].map(|hwnd| tile_as_the_service_does(&mut ws, hwnd, program));
            let tree = ws.tree(DESKTOP).unwrap();
            assert_eq!("H[H[1 4] V[2 3]]", shape(tree, tree.root));
            let column = tree.parent(firefox).unwrap();
            let (upper, lower) = (tree.computed_rect(firefox), tree.computed_rect(tree.find_node(3).unwrap()));
            ws.unregister_window(3, true).unwrap();
            let tree = laid_out(&mut ws);
            assert_eq!("H[H[1 4] V[2 _]]", shape(tree, tree.root));
            let whole = Rect { bottom: lower.bottom, ..upper };
            assert_eq!(whole, tree.computed_rect(firefox), "spacing {spacing}");
            let beyond = ws.resize_window(2, Rect { bottom: whole.bottom - 100, ..whole }, whole).unwrap();
            assert_eq!((Point::new(0, -100), whole), (beyond, laid_out(&mut ws).computed_rect(firefox)));
            let opened = tile_as_the_service_does(&mut ws, 5, program);
            let tree = laid_out(&mut ws);
            assert_eq!((upper, lower), (tree.computed_rect(firefox), tree.computed_rect(opened)), "spacing {spacing}");
            ws.unregister_window(5, true).unwrap();
            assert_eq!(whole, laid_out(&mut ws).computed_rect(firefox));
            let terminal = ws.find_window(1).unwrap().1;
            ws.move_node(terminal, Point::new(whole.center().x, whole.bottom - 80), false).unwrap();
            let tree = laid_out(&mut ws);
            assert_eq!(("H[4 V[2 1]]".to_string(), Some(column)), (shape(tree, tree.root), tree.parent(terminal)));
            assert_eq!((upper, lower), (tree.computed_rect(firefox), tree.computed_rect(terminal)));
            ws.unregister_window(1, true).unwrap();
            assert_eq!(whole, laid_out(&mut ws).computed_rect(firefox));
        }
    }

    /// Rows of unequal shares: the windows left in a column share it as their own rows have it, a drag
    /// passes over the empty row between them, and the row is as large as it was when a window takes it.
    #[test]
    fn the_rows_of_a_grid_column_keep_their_shares() {
        let mut ws = TilingWorkspace::new(|_| None);
        ws.grid = Some(Grid::of(&[(1, vec![200, 300, 500])]));
        ws.register_desktop(DESKTOP, WORK_AREA, Orientation::Horizontal).unwrap();
        for hwnd in 1..=3 {
            ws.register_window(hwnd, Some(DESKTOP), POSITION, 2).unwrap();
        }
        let heights = |ws: &mut TilingWorkspace| {
            let tree = laid_out(ws);
            tree.children(tree.children(tree.root)[0]).iter().map(|&row| tree.computed_rect(row).height()).collect::<Vec<_>>()
        };
        assert_eq!(vec![216, 324, 540], heights(&mut ws));
        let tree = ws.tree(DESKTOP).unwrap();
        let rows = tree.children(tree.children(tree.root)[0]).to_vec();
        let (top, middle, r) = (tree.hwnd(rows[0]).unwrap(), tree.hwnd(rows[1]).unwrap(), tree.computed_rect(rows[0]));
        ws.unregister_window(middle, true).unwrap();
        assert_eq!(vec![308, 0, 772], heights(&mut ws));
        let r = Rect { bottom: 308, ..r };
        assert_eq!(Point::default(), ws.resize_window(top, Rect { bottom: r.bottom + 100, ..r }, r).unwrap());
        assert_eq!(vec![408, 0, 672], heights(&mut ws));
        ws.register_window(middle, Some(DESKTOP), POSITION, 2).unwrap();
        assert_eq!(324, heights(&mut ws)[1]);
    }

    /// No room is ever left free: alone, a window fills the display whatever the grid, wherever it is
    /// snapped to; an empty cell, or a column of nothing else, takes no room.
    #[test]
    fn a_lone_window_fills_the_display_whatever_the_grid() {
        let program: fn(WindowId) -> &'static str = |_| "terminal";
        let whole = Rect::new(0, 0, 3440, 1440);
        let mut ws = users_display(0);
        ws.set_grid(DESKTOP, Some(Grid::regular(3, 2, crate::grid::Wide::None, 50)), 2);
        let a = tile_as_the_service_does(&mut ws, 1, program);
        assert_eq!(whole, laid_out(&mut ws).computed_rect(a));
        for area in [Area::TopLeft, Area::BottomRight, Area::Left, Area::Middle, Area::Right] {
            ws.snap_window(1, area, false).unwrap();
            assert_eq!(whole, laid_out(&mut ws).computed_rect(a), "{area:?}");
        }
    }

    /// Thrown at a side, a window takes that side and the others share the rest; at a corner, with
    /// only one other, the whole side, and with more, half of the column at that side. Nothing is
    /// left free, and a window alone fills the display wherever it is thrown.
    #[test]
    fn snapping_leaves_no_room_free() {
        let mut ws = workspace();
        let a = ws.register_window(1, Some(DESKTOP), POSITION, 100).unwrap();
        for area in [Area::Right, Area::TopLeft, Area::BottomRight, Area::Middle] {
            ws.snap_window(1, area, false).unwrap();
            assert_eq!(WORK_AREA, arranged(&mut ws, a), "{area:?}");
        }
        let b = ws.register_window(2, Some(DESKTOP), POSITION, 100).unwrap();
        assert_eq!(Some(Rect::new(960, 0, 1920, 1080)), ws.preview_snap(1, Area::Right, false).map(|p| p.rect));
        ws.snap_window(1, Area::Right, false).unwrap();
        assert_eq!((Rect::new(0, 0, 960, 1080), Rect::new(960, 0, 1920, 1080)), (arranged(&mut ws, b), arranged(&mut ws, a)));
        // Two windows and a corner: no free quarter, the window has the side.
        ws.snap_window(2, Area::TopRight, false).unwrap();
        assert_eq!((Rect::new(0, 0, 960, 1080), Rect::new(960, 0, 1920, 1080)), (arranged(&mut ws, a), arranged(&mut ws, b)));
        // A third thrown at the top left corner: the upper half of the left column, the window there the lower.
        let c = ws.register_window(3, Some(DESKTOP), POSITION, 100).unwrap();
        ws.snap_window(3, Area::TopLeft, false).unwrap();
        assert_eq!([Rect::new(0, 0, 960, 540), Rect::new(0, 540, 960, 1080), Rect::new(960, 0, 1920, 1080)], [c, a, b].map(|node| arranged(&mut ws, node)));
        ws.tree(DESKTOP).unwrap().check_structure();
    }

    #[test]
    fn a_window_is_tiled_beside_one_like_it() {
        let (mut ws, n) = with_windows(2);
        layout(&mut ws);
        // The tile is tall (1000x2000): the two share it one above the other, in a column of their own.
        let third = ws.register_window_with(3, n[1], Rect::default()).unwrap();
        let tree = ws.tree(DESKTOP).unwrap();
        let group = tree.parent(third).unwrap();
        assert!(tree.can_resize_in(group, Orientation::Vertical));
        assert!(tree.children(group) == [n[1], third] && order(&ws) == [n[0], group]);
        // More of them join that column, each right after the one it is like, while the tiles stay roomy
        // (300px high at least): a seventh tile would not be, and nothing changes.
        let fourth = ws.register_window_with(4, n[1], Rect::default()).unwrap();
        assert_eq!([n[1], fourth, third], ws.tree(DESKTOP).unwrap().children(group));
        for hwnd in 5..=7 {
            ws.register_window_with(hwnd, third, Rect::default()).unwrap();
        }
        assert_eq!(Err(Error::NoPlacement), ws.register_window_with(8, third, Rect::default()));
        assert!(ws.tree(DESKTOP).unwrap().children(group).len() == 6 && !ws.has_window(8));
    }

    /// A group of one is never kept: whether the other window was closed or only minimised, the window
    /// that is left takes the group's place at once.
    #[test]
    fn a_group_gives_way_to_its_last_window() {
        let (mut ws, n) = with_windows(2);
        let third = ws.register_window_with(3, n[1], Rect::default()).unwrap();
        let group = ws.tree(DESKTOP).unwrap().parent(third).unwrap();
        ws.unregister_window(3, false).unwrap();
        assert!(order(&ws) == [n[0], n[1]] && !ws.tree(DESKTOP).unwrap().is_attached(group));
    }

    #[test]
    fn tiles_trade_places_to_be_near_their_windows() {
        let (mut ws, n) = with_windows(3);
        layout(&mut ws);
        // On screen the first window is at the right and the third at the left: the tiles follow.
        let third = |column: i32| Rect::offset_and_size(column * 666, 0, 666, 2000);
        let on_screen = |hwnd: WindowId| third(3 - hwnd as i32);
        ws.settle_near(DESKTOP, &on_screen, &|_, _| false);
        assert_eq!(vec![n[2], n[1], n[0]], order(&ws));

        // Two windows that belong together move as one, and settle among themselves.
        let (mut ws, n) = with_windows(2);
        layout(&mut ws);
        let third = ws.register_window_with(3, n[1], Rect::default()).unwrap();
        layout(&mut ws);
        let group = ws.tree(DESKTOP).unwrap().parent(third).unwrap();
        // The pair is on the left of the screen, the newer of the two on top; the single window on the right.
        let on_screen = |hwnd: WindowId| match hwnd {
            1 => Rect::new(1000, 0, 2000, 2000),
            2 => Rect::new(0, 1000, 1000, 2000),
            _ => Rect::new(0, 0, 1000, 1000),
        };
        ws.settle_near(DESKTOP, &on_screen, &|a, b| a != 1 && b != 1);
        assert_eq!(vec![group, n[0]], order(&ws));
        assert_eq!([third, n[1]], ws.tree(DESKTOP).unwrap().children(group));
    }

    /// `cargo test --release -- --ignored perf --nocapture`: what a drag asks of the layout, per mouse move.
    #[test]
    #[ignore = "measures"]
    fn perf_layout() {
        let (mut ws, n) = with_windows(4);
        for (hwnd, beside) in (5..=12).zip(n.iter().cycle()) {
            ws.open_next(*beside, Orientation::Vertical);
            ws.register_window(hwnd, Some(DESKTOP), POSITION, 100).unwrap();
        }
        ws.tree_mut(DESKTOP).unwrap().work_area = Rect::new(0, 0, 3440, 1440);
        let time = |name: &str, step: &mut dyn FnMut(i32)| {
            let start = std::time::Instant::now();
            (0..10_000).for_each(&mut *step);
            println!("{:>7.2} us  {name}", start.elapsed().as_secs_f64() * 100.0);
        };
        time("measure and arrange, 12 windows", &mut |_| {
            let tree = ws.tree_mut(DESKTOP).unwrap();
            tree.measure(&min_size);
            tree.arrange().unwrap();
        });
        time("preview of a drop on a window", &mut |i| _ = ws.preview_move_node(n[0], Point::new(1200 + i % 900, 300 + i % 500), false));
        time("preview of a snap", &mut |_| _ = ws.preview_snap(1, Area::Right, false));
        time("find a window", &mut |i| _ = ws.find_window(1 + (i % 12) as isize));
        // The rules of a layout: read once, then only asked.
        let (rules, hints, tree) = (Rules::built_in("Auto"), Hints::for_display(Rect::new(0, 0, 3440, 1440), 1.0), ws.tree(DESKTOP).unwrap());
        time("place a window by the rules", &mut |_| _ = layout::place(tree, Some(n[0]), &hints, &rules, 2));
        time("read the rules of a layout", &mut |_| _ = Rules::built_in("Auto"));
    }

    #[test]
    fn move_window_swaps_without_nesting() {
        let (mut ws, n) = with_windows(2);
        layout(&mut ws);
        ws.move_window(1, center(&ws, n[1]), false).unwrap();
        assert_eq!(vec![n[1], n[0]], order(&ws));
    }

    #[test]
    fn move_before_lands_before_even_when_a_group_disappears() {
        let (mut ws, n) = with_windows(2);
        ws.open_next(n[0], Orientation::Vertical);
        let below = ws.register_window(3, Some(DESKTOP), POSITION, 100).unwrap();
        // The column around the first window goes away when it leaves, which shifts the second one's index.
        ws.move_before(n[0], n[1]).unwrap();
        assert_eq!(vec![below, n[0], n[1]], order(&ws));
    }

    #[test]
    fn move_before_and_after_reject_siblings() {
        let (mut ws, n) = with_windows(3);
        assert_eq!(Err(Error::Argument), ws.move_after(n[0], n[1]));
        assert_eq!(Err(Error::Argument), ws.move_before(n[0], n[1]));
    }

    /// Taken out of a column of two, a window is a tile of its own beside it; the column, down to
    /// one, gives way to the other.
    #[test]
    fn move_out_of_group_takes_a_window_out_of_its_column() {
        let (mut ws, n) = with_windows(2);
        let below = ws.register_window_with(3, n[0], Rect::default()).unwrap();
        let column = ws.tree(DESKTOP).unwrap().parent(n[0]).unwrap();
        ws.move_out_of_group(n[0]).unwrap();
        assert!(order(&ws) == [n[0], below, n[1]] && !ws.tree(DESKTOP).unwrap().is_attached(column));
        assert_eq!(Err(Error::Tiling(TilingError::AlreadyAtTopLevel)), ws.move_out_of_group(n[0]));
    }

    #[test]
    fn a_full_row_splits_the_focused_window() {
        let mut ws = workspace();
        let a = ws.register_window(1, Some(DESKTOP), POSITION, 2).unwrap();
        let b = ws.register_window(2, Some(DESKTOP), POSITION, 2).unwrap();
        ws.set_focus(a);
        let c = ws.register_window(3, Some(DESKTOP), POSITION, 2).unwrap();
        let tree = ws.tree_mut(DESKTOP).unwrap();
        let split = tree.parent(a).unwrap();
        assert_eq!(&[split, b], tree.children(tree.root));
        assert_eq!(&[a, c], tree.children(split));
        assert!(tree.can_resize_in(split, Orientation::Vertical));

        tree.measure(&min_size);
        tree.arrange().unwrap();
        assert_eq!(Rect::new(0, 0, 960, 540), tree.computed_rect(a));
        assert_eq!(Rect::new(0, 540, 960, 1080), tree.computed_rect(c));
        assert_eq!(Rect::new(960, 0, 1920, 1080), tree.computed_rect(b));

        // Dragging the right edge of `a` 96px to the right grows its column.
        ws.resize_window(1, Rect::new(0, 0, 1056, 540), Rect::new(0, 0, 960, 540)).unwrap();
        let tree = ws.tree_mut(DESKTOP).unwrap();
        tree.arrange().unwrap();
        assert_eq!(Rect::new(1056, 0, 1920, 1080), tree.computed_rect(b));
        tree.gc();
        assert!(tree.is_attached(c));
    }
}
