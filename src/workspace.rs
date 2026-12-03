//! Per-virtual-desktop tiling trees and the operations on them.

use std::collections::HashMap;

use crate::flex::{Grow, Unsatisfiable};
use crate::layout::{self, Area, Hints, Placement, Rules};
use crate::geom::{Point, Rect};
use crate::segments::Segments;
use crate::tree::{Direction, WindowId, Kind, NodeId, Orientation, Tree};

/// A virtual desktop GUID.
pub type DesktopId = u128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TilingError {
    Failed,
    MissingTarget,
    InvalidTarget,
    MissingAdjacentWindow,
    CausesRecursiveNesting,
    ModifiesTopLevelPanel,
    NoValidPlacementExists,
    TargetCannotFit,
    PullsBeyondTopLevelPanel,
    NestingInStackPanel,
}

impl TilingError {
    pub fn text(self) -> &'static str {
        match self {
            TilingError::Failed => "That didn't work",
            TilingError::MissingTarget => "No window is focused",
            TilingError::InvalidTarget => "That can't be done here",
            TilingError::MissingAdjacentWindow => "There's no window in that direction",
            TilingError::CausesRecursiveNesting => "A panel can't be moved into itself",
            TilingError::ModifiesTopLevelPanel => "The top-level panel can't be changed",
            TilingError::NoValidPlacementExists => "The window can't shrink enough to fit, so it's floating now",
            TilingError::TargetCannotFit => "The window doesn't fit there",
            TilingError::PullsBeyondTopLevelPanel => "The window is already at the top level",
            TilingError::NestingInStackPanel => "A panel can't go inside a tab stack",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Tiling(TilingError),
    /// NoValidPlacementExistsException: the window does not fit into the chosen panel.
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
}

pub struct TilingWorkspace {
    states: Vec<(DesktopId, DesktopState)>,
    original_positions: HashMap<WindowId, Rect>,
    min_size: fn(WindowId) -> Option<Point>,
    pub auto_collapse: bool,
    /// Where on a window something is dropped decides how the two are tiled (see `drop_on_window`).
    pub drop_zones: bool,
    /// How new windows are placed: what the display suggests, and the rules of the layout.
    pub layout: Hints,
    pub rules: Rules,
    /// The scaling of the display, which how far the edge of a window reaches depends on.
    pub scale: f64,
    /// How a desktop is split up into fixed places when its first window comes, if it is.
    pub segments: Option<Segments>,
}

impl TilingWorkspace {
    /// `min_size` reports a window's minimum tracking size, if it declares one.
    pub fn new(min_size: fn(WindowId) -> Option<Point>) -> Self {
        let (layout, rules) = (Hints::for_display(Rect::default(), 1.0), Rules::built_in("Classic"));
        Self { states: Vec::new(), original_positions: HashMap::new(), min_size, auto_collapse: false, drop_zones: false, layout, rules, scale: 1.0, segments: None }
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
        tree.segments = self.segments;
        self.states.push((desktop, DesktopState { tree, focused: None }));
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

    /// Whether any tree knows `node`.
    pub fn contains(&self, node: NodeId) -> bool {
        self.states.iter().any(|(_, s)| s.tree.contains(node))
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

    /// Registers a window next to the focused window of `desktop` (the desktop the window is on).
    pub fn register_window(&mut self, hwnd: WindowId, desktop: Option<DesktopId>, position: Rect, max_tree_width: usize) -> Result<NodeId, Error> {
        let (auto_collapse, min_size, hints) = (self.auto_collapse, self.min_size, self.layout);
        let state = desktop.and_then(|d| self.state(d)).ok_or(Error::InvalidWindow)?;
        if state.tree.find_node(hwnd).is_some() {
            return Err(Error::AlreadyRegistered);
        }
        // A desktop that is split up has its segments before its first window.
        if let (Some(segments), true) = (state.tree.segments, state.tree.children(state.tree.root).is_empty()) {
            let tree = &mut desktop.and_then(|d| self.state_mut(d)).ok_or(Error::InvalidWindow)?.tree;
            segments.lay_out(tree, &min_size);
        }
        let state = desktop.and_then(|d| self.state(d)).ok_or(Error::InvalidWindow)?;
        let (placement, main_share) = layout::place(&state.tree, state.focused, &hints, &self.rules, max_tree_width);
        let tree = &mut desktop.and_then(|d| self.state_mut(d)).ok_or(Error::InvalidWindow)?.tree;
        let parent = match placement {
            Placement::Fill(slot) => {
                let node = tree.new_node(Kind::Window(hwnd));
                tree.replace(slot, node);
                self.original_positions.insert(hwnd, position);
                return Ok(node);
            }
            Placement::Into(panel) => panel,
            Placement::Split(to_split, orientation) => {
                wrap_in_split_panel(tree, to_split, orientation == Orientation::Vertical, auto_collapse)?;
                let panel = tree.parent(to_split).ok_or(Error::Argument)?;
                tree.node_mut(panel).transient = true;
                // Not if the newcomer would not fit into the new panel.
                if tree.arrange().is_err() || !can_fit_lossy_window(tree, panel, hwnd, min_size) {
                    tree.collapse_if_single(panel);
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

    /// Registers a window with the window `like`, which is of its kind. `stacked`: as a tab of the
    /// same tile, in a stack made for the two if need be. Otherwise beside it, in the panel it is in;
    /// at the top level a panel is made for the two, split the way that suits the tile. A stack that
    /// `like` is already in is joined either way. Changes nothing if the window does not fit, or if
    /// the tiles beside it would become cramped.
    pub fn register_window_with(&mut self, hwnd: WindowId, like: NodeId, stacked: bool, position: Rect) -> Result<NodeId, Error> {
        let (auto_collapse, min_size, hints) = (self.auto_collapse, self.min_size, self.layout);
        let tree = self.tree_of(like).ok_or(Error::Argument)?;
        let saved = tree.clone();
        let panel = (|| {
            let parent = tree.parent(like).ok_or(Error::Argument)?;
            let made = if stacked && !tree.is_stack(parent) {
                let is_only_child = prepare_wrap(tree, like)?;
                wrap(tree, like, Kind::Stack, is_only_child, auto_collapse)?;
                true
            } else if !stacked && parent == tree.root {
                let tile = Some(tree.computed_rect(like)).filter(|r| r.width() > 0 && r.height() > 0).unwrap_or(tree.work_area);
                wrap_in_split_panel(tree, like, !layout::side_by_side(tile, &hints), auto_collapse)?;
                true
            } else {
                false
            };
            let panel = tree.parent(like).ok_or(Error::Argument)?;
            tree.node_mut(panel).transient |= made;
            Ok(panel)
        })();
        let result = panel.and_then(|panel| Ok((panel, self.register_window_in(hwnd, panel, position)?))).and_then(|(panel, node)| {
            let tree = self.tree_of(node).ok_or(Error::Argument)?;
            // Right after the one it is like.
            let (from, beside) = (tree.index_of(panel, node), tree.index_of(panel, like));
            tree.move_child(panel, from, if from > beside { beside + 1 } else { beside });
            tree.measure(&min_size);
            tree.arrange().map_err(|_| Error::NoPlacement)?;
            let roomy = |child: &NodeId| {
                let size = tree.computed_rect(*child).size();
                tree.is_stack(panel) || if tree.can_resize_in(panel, Orientation::Horizontal) { size.x >= hints.min_tile.x } else { size.y >= hints.min_tile.y }
            };
            tree.children(panel).iter().all(roomy).then_some(node).ok_or(Error::NoPlacement)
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
    /// display for no reason. Windows for which `together` holds stay in one panel, which moves as one.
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
            if tree.is_panel(group) {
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
        if !tree.is_stack(parent) && !can_fit_lossy(tree, parent, node) {
            return Err(Error::NoPlacement);
        }
        // A slot kept free in the panel is what the window is for.
        match tree.children(parent).iter().copied().find(|&c| tree.is_placeholder(c)) {
            Some(slot) => tree.replace(slot, node),
            None => tree.attach(parent, node),
        }
        self.original_positions.insert(hwnd, position);
        Ok(node)
    }

    /// Takes a window out of its tree. Not `for_good` when it was only minimised or maximised: a
    /// panel that was made for it and one other window then waits for it.
    pub fn unregister_window(&mut self, hwnd: WindowId, for_good: bool) -> Result<(), Error> {
        let auto_collapse = self.auto_collapse;
        let (desktop, node) = self.find_window(hwnd).ok_or(Error::Argument)?;
        let state = self.state_mut(desktop).ok_or(Error::Argument)?;
        if state.focused == Some(node) {
            state.focused = None;
        }
        if for_good {
            state.tree.remove(node, true, auto_collapse);
        } else {
            state.tree.set_aside(node, auto_collapse);
        }
        // The last window of a desktop that is split up is gone: whatever was made of its segments
        // meanwhile, the next window finds them as they are meant to be.
        let tree = &mut state.tree;
        if for_good && tree.segments.is_some() && tree.windows(tree.root).is_empty() {
            tree.children(tree.root).to_vec().into_iter().for_each(|child| tree.detach(tree.root, child));
        }
        Ok(())
    }

    /// Splits a desktop up this way (none: not at all, and tiles are made as windows come) and puts
    /// its windows into the segments afresh, the focused one first.
    pub fn segment(&mut self, desktop: DesktopId, segments: Option<Segments>, max_tree_width: usize) {
        let Some(state) = self.state_mut(desktop) else { return };
        let tree = &mut state.tree;
        let focused = state.focused.filter(|&node| tree.contains(node)).and_then(|node| tree.hwnd(node));
        let mut windows: Vec<WindowId> = tree.windows(tree.root).into_iter().filter_map(|node| tree.hwnd(node)).collect();
        windows.sort_by_key(|&hwnd| Some(hwnd) != focused);
        tree.children(tree.root).to_vec().into_iter().for_each(|child| tree.detach(tree.root, child));
        tree.gc();
        (tree.segments, state.focused) = (segments, None);
        for (i, hwnd) in windows.into_iter().enumerate() {
            let position = self.original_positions.get(&hwnd).copied().unwrap_or_default();
            // One that no longer fits is left out: whoever tiles the windows sees that it is not tiled.
            if let (Ok(node), 0) = (self.register_window(hwnd, Some(desktop), position, max_tree_width), i) {
                self.set_focus(node);
            }
        }
    }

    /// The window a panel was kept for is not coming back.
    pub fn tidy(&mut self, panel: NodeId) {
        let auto_collapse = self.auto_collapse;
        if let Some(tree) = self.tree_of(panel).filter(|tree| tree.is_attached(panel)) {
            tree.cleanup(panel, auto_collapse);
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

    /// Drops `node` at `pt`: beside what is there, in its place, or as a tab of it (see `move_node`).
    pub fn move_node(&mut self, node: NodeId, pt: Point, plain: bool) -> Result<(), Error> {
        let (auto_collapse, zones, min_size) = (self.auto_collapse, self.drop_zones.then_some(self.scale), self.min_size);
        let tree = self.tree_of(node).ok_or(Error::Argument)?;
        move_node(tree, node, pt, plain, zones, auto_collapse, min_size)
    }

    /// What would happen if the window were dropped at `pt`.
    pub fn preview_move(&self, hwnd: WindowId, pt: Point, plain: bool) -> Option<Preview> {
        self.preview_move_node(self.find_window(hwnd)?.1, pt, plain)
    }

    pub fn preview_move_node(&self, node: NodeId, pt: Point, plain: bool) -> Option<Preview> {
        let before = self.states.iter().map(|(_, s)| &s.tree).find(|t| t.contains(node))?;
        let mut tree = before.clone();
        match move_node(&mut tree, node, pt, plain, self.drop_zones.then_some(self.scale), self.auto_collapse, self.min_size) {
            // A panel held over its own windows goes nowhere, and that is what there is to show.
            Ok(()) | Err(Error::Tiling(TilingError::CausesRecursiveNesting)) => {}
            Err(_) => return None,
        }
        tree.measure(&self.min_size);
        tree.arrange().ok()?;
        Some(preview(before, &tree, node))
    }

    /// Tiles a window that was not, where it is dropped (see `preview_join`).
    pub fn join_window(&mut self, hwnd: WindowId, desktop: DesktopId, position: Rect, pt: Point) -> Result<NodeId, Error> {
        if self.has_window(hwnd) {
            return Err(Error::AlreadyRegistered);
        }
        let (scale, auto_collapse, min_size) = (self.scale, self.auto_collapse, self.min_size);
        let tree = self.tree_mut(desktop).ok_or(Error::InvalidWindow)?;
        let node = join(tree, hwnd, pt, scale, auto_collapse, min_size)?;
        self.original_positions.insert(hwnd, position);
        Ok(node)
    }

    /// What dropping a window that is not tiled at `pt` would do, if it were to be tiled there: none
    /// where there is nothing to join, or no room.
    pub fn preview_join(&self, hwnd: WindowId, desktop: DesktopId, pt: Point) -> Option<Preview> {
        let before = self.tree(desktop).filter(|_| self.drop_zones)?;
        let mut tree = before.clone();
        let node = join(&mut tree, hwnd, pt, self.scale, self.auto_collapse, self.min_size).ok()?;
        Some(preview(before, &tree, node))
    }

    pub fn move_window(&mut self, hwnd: WindowId, pt: Point, plain: bool) -> Result<(), Error> {
        let (_, node) = self.find_window(hwnd).ok_or(Error::Argument)?;
        self.move_node(node, pt, plain)
    }

    /// Gives `node` the place of the tab at `index` of its panel's bar (which has a tab for every child
    /// that is not a free slot); the tabs in between move up.
    pub fn reorder(&mut self, node: NodeId, index: usize) -> Result<(), Error> {
        let tree = self.tree_of(node).ok_or(Error::Argument)?;
        reorder(tree, node, index).ok_or(Error::Argument)
    }

    /// What `reorder` would do.
    pub fn preview_reorder(&self, node: NodeId, index: usize) -> Option<Preview> {
        let before = self.states.iter().map(|(_, s)| &s.tree).find(|t| t.contains(node))?;
        let mut tree = before.clone();
        reorder(&mut tree, node, index)?;
        tree.measure(&self.min_size);
        tree.arrange().ok()?;
        Some(preview(before, &tree, node))
    }

    /// Whether a window dropped at `pt` lands on nothing: not on a tile, and not back on its own.
    pub fn over_free_space(&self, hwnd: WindowId, pt: Point) -> bool {
        let found = self.states.iter().find_map(|(_, s)| s.tree.find_node(hwnd).map(|node| (&s.tree, node)));
        found.is_some_and(|(tree, node)| drop_target(tree, node, pt).is_none() && !tree.computed_rect(node).contains(pt))
    }

    /// The tree as it would be with the window snapped to `area`, arranged.
    fn snapped(&self, hwnd: WindowId, area: Area) -> Result<Tree, Error> {
        let (tree, node) = self.states.iter().find_map(|(_, s)| s.tree.find_node(hwnd).map(|node| (&s.tree, node))).ok_or(Error::Argument)?;
        let mut tree = tree.clone();
        let half = snap_node(&mut tree, node, area, self.auto_collapse);
        tree.measure(&self.min_size);
        tree.arrange().map_err(|_| TilingError::TargetCannotFit)?;
        if let Some(tile) = half {
            let root = tree.root;
            match tree.children(root) {
                // Alone in the middle: the same free space on both sides.
                &[before, _, after] if area == Area::Middle && tree.is_placeholder(before) && tree.is_placeholder(after) => tree.set_shares(root, &[0.25, 0.5, 0.25]),
                _ => tree.set_share(root, tile, 0.5),
            }
            tree.arrange().map_err(|_| TilingError::TargetCannotFit)?;
        }
        Ok(tree)
    }

    /// Tiles the window at a side of the whole area, the way windows are snapped to screen edges.
    pub fn snap_window(&mut self, hwnd: WindowId, area: Area) -> Result<(), Error> {
        let snapped = self.snapped(hwnd, area)?;
        let (_, node) = self.find_window(hwnd).ok_or(Error::Argument)?;
        *self.tree_of(node).ok_or(Error::Argument)? = snapped;
        Ok(())
    }

    /// What snapping the (tiled) window to `area` would do.
    pub fn preview_snap(&self, hwnd: WindowId, area: Area) -> Option<Preview> {
        let tree = self.snapped(hwnd, area).ok()?;
        let before = self.states.iter().map(|(_, s)| &s.tree).find(|t| t.find_node(hwnd).is_some())?;
        Some(preview(before, &tree, tree.find_node(hwnd)?))
    }

    /// Gives up all free space on a desktop: the tiles fill the area again.
    pub fn fill_free_space(&mut self, desktop: DesktopId) {
        let auto_collapse = self.auto_collapse;
        if let Some(tree) = self.tree_mut(desktop) {
            tree.give_up_free_space(auto_collapse);
        }
    }

    pub fn wrap_in_split_panel(&mut self, node: NodeId, vertical: bool) -> Result<(), Error> {
        let auto_collapse = self.auto_collapse;
        let tree = self.tree_of(node).ok_or(Error::Argument)?;
        Ok(wrap_in_split_panel(tree, node, vertical, auto_collapse)?)
    }

    pub fn wrap_in_stack_panel(&mut self, node: NodeId) -> Result<(), Error> {
        let auto_collapse = self.auto_collapse;
        let tree = self.tree_of(node).ok_or(Error::Argument)?;
        let is_only_child = prepare_wrap(tree, node)?;
        // Also as the only child of its panel: that panel would become the stack, with a panel in it.
        if tree.nodes(node).iter().any(|&x| !tree.is_window(x)) {
            return Err(TilingError::NestingInStackPanel.into());
        }
        Ok(wrap(tree, node, Kind::Stack, is_only_child, auto_collapse)?)
    }

    pub fn move_before(&mut self, node: NodeId, anchor: NodeId) -> Result<(), Error> {
        self.move_to(node, anchor, true)
    }

    pub fn move_after(&mut self, node: NodeId, anchor: NodeId) -> Result<(), Error> {
        self.move_to(node, anchor, false)
    }

    fn move_to(&mut self, node: NodeId, anchor: NodeId, before: bool) -> Result<(), Error> {
        let auto_collapse = self.auto_collapse;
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
        if tree.is_stack(anchor_parent) && !tree.is_window(node) {
            return Err(TilingError::NestingInStackPanel.into());
        }
        tree.vacate(node);
        tree.cleanup(old_parent, auto_collapse);
        // Cleanup may have collapsed the anchor's panel or removed a sibling before the anchor.
        let anchor_parent = tree.parent(anchor).ok_or(Error::Argument)?;
        let index = tree.index_of(anchor_parent, anchor);
        tree.attach_at(anchor_parent, if before { index } else { index + 1 }, node);
        tree.consume_slots(anchor_parent);
        Ok(())
    }

    /// Returns how far the resized edges are beyond what the layout allows (see `resize_node`).
    pub fn resize_window(&mut self, hwnd: WindowId, new: Rect, old: Rect) -> Result<Point, Error> {
        let (_, node) = self.find_window(hwnd).ok_or(Error::Argument)?;
        let tree = self.tree_of(node).ok_or(Error::Argument)?;
        Ok(resize_node(tree, node, new, old))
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

    /// Moves `node` out of its panel into the nearest enclosing panel that can hold it.
    pub fn pull_up(&mut self, node: NodeId) -> Result<(), Error> {
        let (auto_collapse, min_size) = (self.auto_collapse, self.min_size);
        let tree = self.tree_of(node).ok_or(TilingError::InvalidTarget)?;
        let parent = tree.parent(node).ok_or(TilingError::InvalidTarget)?;
        if tree.parent(parent).is_none() {
            return Err(TilingError::PullsBeyondTopLevelPanel.into());
        }
        let target = tree
            .ancestors(parent)
            .into_iter()
            .find(|&x| move_node_test(tree, node, x, Point::default(), auto_collapse, min_size).is_ok())
            .ok_or(TilingError::TargetCannotFit)?;
        let index = tree.index_of(target, parent);
        tree.vacate(node);
        tree.attach_at(target, index, node);
        tree.cleanup(parent, auto_collapse);
        Ok(())
    }
}

/// What a drop would do: where what is dropped lands, and where the windows it displaces end up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Preview {
    pub rect: Rect,
    pub others: Vec<Rect>,
}

fn preview(before: &Tree, after: &Tree, node: NodeId) -> Preview {
    let own = after.nodes(node);
    let displaced = |n: &NodeId| after.is_window(*n) && !own.contains(n) && before.contains(*n) && before.computed_rect(*n) != after.computed_rect(*n);
    let mut others: Vec<Rect> = after.nodes(after.root).into_iter().filter(displaced).map(|n| after.computed_rect(n)).collect();
    others.dedup(); // the windows of a stack share one rectangle
    Preview { rect: outer_rect(after, node), others }
}

/// What a node takes up on screen: for a nested panel that includes the strip its bar is on.
fn outer_rect(tree: &Tree, node: NodeId) -> Rect {
    let (r, n) = (tree.computed_rect(node), tree.node(node));
    if node == tree.root || !tree.is_panel(node) {
        return r;
    }
    // Windows keep half the spacing to themselves; so does this, to line up with them.
    let (p, inset) = (n.padding, n.spacing / 2);
    Rect::new(r.left - p.left + inset, r.top - p.top + inset, r.right + p.right - inset, r.bottom + p.bottom - inset)
}

/// The parts of a layout that trade places as wholes when it settles near where the windows are:
/// every window, except that a panel whose windows belong `together` is one.
fn units_of(tree: &Tree, node: NodeId, together: &dyn Fn(WindowId, WindowId) -> bool, units: &mut Vec<NodeId>) {
    let windows: Vec<WindowId> = tree.windows(node).into_iter().filter_map(|n| tree.hwnd(n)).collect();
    if tree.is_window(node) || windows.len() > 1 && windows.windows(2).all(|pair| together(pair[0], pair[1])) {
        units.push(node);
    } else {
        tree.children(node).iter().for_each(|&child| units_of(tree, child, together, units));
    }
}

/// Two of `nodes` trade places (each takes the other's slot, and its size) whenever that brings
/// what they hold nearer to where it is on screen, until no trade does.
fn trade_places(tree: &mut Tree, nodes: &[NodeId], at: &dyn Fn(WindowId) -> Rect) {
    let around = |a: Rect, b: Rect| Rect::new(a.left.min(b.left), a.top.min(b.top), a.right.max(b.right), a.bottom.max(b.bottom));
    // A panel is where its windows are, taken together.
    let now: Vec<Rect> = nodes.iter().map(|&n| tree.windows(n).into_iter().filter_map(|w| tree.hwnd(w)).map(at).reduce(around).unwrap_or_default()).collect();
    let mut slots: Vec<Rect> = nodes.iter().map(|&n| outer_rect(tree, n)).collect();
    // How far a rectangle is from another: every edge counts, so that size matters as well as place.
    let far = |a: Rect, b: Rect| ((a.left - b.left).abs() + (a.top - b.top).abs() + (a.right - b.right).abs() + (a.bottom - b.bottom).abs()) as i64;
    // shortcut: pairwise trades stop at an arrangement no single trade improves, which is not always
    // the best one; solve the assignment properly if layouts of many windows ever settle visibly wrong.
    let mut improved = true;
    while improved {
        improved = false;
        for i in 0..nodes.len() {
            for j in i + 1..nodes.len() {
                if far(now[i], slots[j]) + far(now[j], slots[i]) < far(now[i], slots[i]) + far(now[j], slots[j]) {
                    tree.swap(nodes[i], nodes[j]);
                    slots.swap(i, j);
                    improved = true;
                }
            }
        }
    }
}

/// `zones`: where on its target something is dropped decides how the two are tiled; with it comes
/// the scaling of the display, which the reach of an edge depends on. `plain`: no modifier key is
/// held. Shift makes tabs of what is dropped and what it is dropped on; without zones, it swaps the two.
fn move_node(tree: &mut Tree, node: NodeId, pt: Point, plain: bool, zones: Option<f64>, auto_collapse: bool, min_size: fn(WindowId) -> Option<Point>) -> Result<(), Error> {
    let parent = tree.parent(node).ok_or(Error::Argument)?;
    if !tree.is_attached(node) {
        return Err(Error::Argument);
    }
    let Some(target) = drop_target(tree, node, pt) else { return Ok(()) };
    let Some(target_parent) = tree.parent(target) else { return Ok(()) };
    let target_path = tree.path_to_root(target);
    if target_path.contains(&node) {
        return Err(TilingError::CausesRecursiveNesting.into());
    }
    if let Some(scale) = zones.filter(|_| tree.is_window(target)) {
        let edge = edge_at(tree.computed_rect(target), pt, scale);
        return drop_on_window(tree, node, target, edge, !plain, auto_collapse, min_size);
    }
    // A stack holds windows only, and is one tile: a panel that cannot go into it trades places with it.
    if let Some(stack) = target_path.iter().copied().find(|&x| tree.is_stack(x)).filter(|_| !tree.is_window(node)) {
        return trade_places_of(tree, node, stack, min_size);
    }

    if tree.is_placeholder(target) && (parent == tree.root && target_parent == tree.root || tree.keeps_slots(parent)) {
        // A tile of the top level and free space there, which is the user's doing: the two trade
        // places. So does what leaves a segment for a free one, and its own is then the free one.
        tree.swap(node, target);
    } else if tree.is_placeholder(target) {
        tree.detach(parent, node);
        tree.replace(target, node);
        tree.cleanup(parent, auto_collapse);
    } else if zones.is_some() && tree.is_panel(target) || !plain {
        // The bar of a panel stands for all of it, dropped on as well as dragged: the two trade places.
        // (What is in that panel stays put, and so does a tab, whose place no panel can take: see `Tree::swap`.)
        return trade_places_of(tree, node, target, min_size);
    } else if parent != target_parent {
        // Moved over a node that is NOT a sibling
        match move_node_test(tree, node, target_parent, pt, auto_collapse, min_size) {
            Ok(true) => {}
            Ok(false) => return Ok(()),
            Err(Unsatisfiable) => return Err(TilingError::TargetCannotFit.into()),
        }
        tree.vacate(node);
        let mut index = tree.index_of(target_parent, target);
        let (r, count) = (tree.computed_rect(target), tree.children(target_parent).len());
        if tree.is_stack(target_parent) {
            index = count;
        } else if tree.can_resize_in(target_parent, Orientation::Horizontal) {
            if r.left + r.width() / 2 < pt.x {
                index += 1; // right half of the target in a horizontal panel
            }
        } else if r.top + r.height() / 2 < pt.y {
            index += 1; // lower half of the target in a vertical panel
        }
        tree.attach_at(target_parent, index, node);
        tree.cleanup(parent, auto_collapse);
        if let Some(p) = tree.parent(node) {
            tree.consume_slots(p);
        }
    } else if !tree.is_stack(parent) {
        // Moved over a sibling: reorder once the node's centre would land on the cursor.
        let (a, c) = (tree.computed_rect(node), tree.computed_rect(target).center());
        let landed = Rect::new(c.x - a.width() / 2, c.y - a.height() / 2, c.x + a.width() / 2, c.y + a.height() / 2);
        if landed.contains(pt) {
            tree.move_child(parent, tree.index_of(parent, node), tree.index_of(parent, target));
        }
    }
    Ok(())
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

/// Tiles a window that was not tiled at `pt`: beside the window there or, in its middle, as a tab of
/// it. On a copy, so that nothing changes if there is nothing at `pt` to join or no room for it.
fn join(tree: &mut Tree, hwnd: WindowId, pt: Point, scale: f64, auto_collapse: bool, min_size: fn(WindowId) -> Option<Point>) -> Result<NodeId, Error> {
    let mut test = tree.clone();
    let (root, node) = (test.root, test.new_node(Kind::Window(hwnd)));
    test.measure_node(node, &min_size);
    test.attach(root, node);
    drop_target(&test, node, pt).ok_or(Error::NoPlacement)?;
    move_node(&mut test, node, pt, false, Some(scale), auto_collapse, min_size)?;
    test.measure(&min_size);
    test.arrange().map_err(|_| TilingError::TargetCannotFit)?;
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

/// Shared preconditions of the wrap operations; returns whether `node` is its panel's only child.
fn prepare_wrap(tree: &mut Tree, node: NodeId) -> Result<bool, TilingError> {
    let parent = tree.parent(node).ok_or(TilingError::ModifiesTopLevelPanel)?;
    tree.consume_slots(parent);
    let is_only_child = tree.parent(parent).is_some() && tree.children(parent).len() == 1;
    if !is_only_child && tree.ancestors(node).iter().any(|&x| tree.is_stack(x)) {
        return Err(TilingError::NestingInStackPanel);
    }
    Ok(is_only_child)
}

fn wrap(tree: &mut Tree, node: NodeId, kind: Kind, is_only_child: bool, auto_collapse: bool) -> Result<(), TilingError> {
    let panel = tree.new_node(kind);
    match tree.parent(node) {
        // The only child of a nested panel: change the kind of that panel instead of nesting deeper.
        Some(parent) if is_only_child => swap_panels(tree, parent, panel, auto_collapse),
        _ => {
            tree.embed(node, panel);
            Ok(())
        }
    }
}

fn wrap_in_split_panel(tree: &mut Tree, node: NodeId, vertical: bool, auto_collapse: bool) -> Result<(), TilingError> {
    let is_only_child = prepare_wrap(tree, node)?;
    let orientation = if vertical { Orientation::Vertical } else { Orientation::Horizontal };
    wrap(tree, node, Kind::split(orientation), is_only_child, auto_collapse)
}

/// Replaces `panel` with the empty, detached `new_panel`, moving the children over.
fn swap_panels(tree: &mut Tree, panel: NodeId, new_panel: NodeId, auto_collapse: bool) -> Result<(), TilingError> {
    let grandparent = tree.parent(panel).ok_or(TilingError::ModifiesTopLevelPanel)?;
    tree.attach(grandparent, new_panel);
    tree.swap(panel, new_panel);
    for child in tree.children(panel).to_vec() {
        tree.detach(panel, child);
        tree.attach(new_panel, child);
    }
    tree.cleanup(panel, auto_collapse);
    Ok(())
}

/// Tries the move on a copy of the tree: does everything still fit, and does the new parent end up under `pt`?
fn move_node_test(tree: &Tree, node: NodeId, new_parent: NodeId, pt: Point, auto_collapse: bool, min_size: fn(WindowId) -> Option<Point>) -> Result<bool, Unsatisfiable> {
    let mut test = tree.clone();
    let Some(parent) = test.parent(node) else { return Ok(false) };
    let new_parent_is_ancestor = test.ancestors(parent).contains(&new_parent);
    test.vacate(node);
    test.cleanup(parent, auto_collapse);
    if !test.is_attached(new_parent) {
        // The new parent was an ancestor in a chain of single-child panels and got cleaned up.
        return Ok(new_parent_is_ancestor);
    }
    test.attach(new_parent, node);
    test.consume_slots(new_parent);
    test.measure(&min_size);
    test.arrange()?;
    Ok(test.computed_rect(new_parent).contains(pt))
}

/// Translates a window resize from `old` to `new` into panel weight changes. Returns how far the dragged
/// edges are beyond what the layout allows, in screen direction (x > 0: too far to the right).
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
    let Some(panel) = tree.ancestors(node).into_iter().find(|&x| tree.can_resize_in(x, orientation)) else { return sign * delta };
    let Some(&child) = tree.children(panel).iter().find(|&&c| tree.nodes(c).contains(&node)) else { return sign * delta };
    let index = tree.index_of(panel, child);
    let outside = match direction {
        Grow::TowardsStart if index == 0 => Some(if horizontal { Direction::Left } else { Direction::Up }),
        Grow::TowardsEnd if index == tree.children(panel).len() - 1 => Some(if horizontal { Direction::Right } else { Direction::Down }),
        _ => None,
    };
    if let Some(side) = outside {
        // At the edge of the panel the neighbour outside of it has to give way.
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
    sign * (delta - tree.resize_by(panel, child, delta as f64, direction).round() as i32)
}

/// How close to an edge of a window a drop still means "beside it": a quarter of the way across,
/// and no further than `DROP_EDGE_MOST` pixels (before scaling). The middle of a large tile is then
/// most of it: the two trade places unless the drop is plainly at an edge.
const DROP_EDGE: f64 = 0.25;
const DROP_EDGE_MOST: f64 = 120.0;
/// The top of a window, this high (pixels, before scaling), is its title bar and counts as its
/// middle, not as its top edge: a window carried by its own title bar along a row of tiles is on
/// their title bars all the way, and is not asking to go above each of them.
const TITLE_BAR: f64 = 40.0;

/// The edge of `r` that `pt` is at, if it is at one: the split a drop there asks for, and whether
/// that is after (1) or before (0) what is there.
fn edge_at(r: Rect, pt: Point, scale: f64) -> Option<(Orientation, usize)> {
    use Orientation::{Horizontal, Vertical};
    let (x, y, width, height) = ((pt.x - r.left) as f64, (pt.y - r.top) as f64, r.width().max(1) as f64, r.height().max(1) as f64);
    let reach = |length: f64| (length * DROP_EDGE).min(DROP_EDGE_MOST * scale);
    // How far into the reach of each edge the point is: 1 where that ends.
    let top = if (0.0..(TITLE_BAR * scale).min(reach(height) / 2.0)).contains(&y) { f64::INFINITY } else { y / reach(height) };
    let edges = [(x / reach(width), Horizontal, 0), ((width - x) / reach(width), Horizontal, 1), (top, Vertical, 0), ((height - y) / reach(height), Vertical, 1)];
    edges.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).filter(|edge| edge.0 <= 1.0).map(|(_, orientation, after)| (orientation, after))
}

/// Drops `node` on the window `target`. At an `edge` of it (see `edge_at`) it becomes the neighbour on that side
/// (splitting the tile when its panel runs the other way). In the middle the two trade places, unless they
/// are to be tabs: a window dropped on a stack joins it, and with `tabs` (Shift) a stack is made for the two.
fn drop_on_window(tree: &mut Tree, node: NodeId, target: NodeId, edge: Option<(Orientation, usize)>, tabs: bool, auto_collapse: bool, min_size: fn(WindowId) -> Option<Point>) -> Result<(), Error> {
    use Orientation::Vertical;

    // On a copy, so that a drop that does not fit changes nothing.
    let mut test = tree.clone();
    let parent = test.parent(node).ok_or(Error::Argument)?;
    let stack = test.ancestors(target).into_iter().rfind(|&x| test.is_stack(x));
    // A stack is one tile: what is dropped on one of its windows is dropped on the stack.
    let anchor = stack.unwrap_or(target);
    // Whether the panel that takes `node` in gains something: the slots it kept free are then used up.
    let mut added = true;
    if let Some((orientation, after)) = edge {
        let beside = test.parent(anchor).ok_or(Error::Argument)?;
        if parent == beside && test.can_resize_in(beside, orientation) && test.index_of(beside, node) + 1 == test.index_of(beside, anchor) + 2 * after {
            return Ok(()); // already there
        }
        let made = !test.can_resize_in(beside, orientation);
        // (Within its own panel it only changes places.)
        if parent == beside && !made { test.detach(parent, node) } else { test.vacate(node) }
        if made {
            wrap_in_split_panel(&mut test, anchor, orientation == Vertical, auto_collapse)?;
        }
        let beside = test.parent(anchor).ok_or(Error::Argument)?;
        test.node_mut(beside).transient |= made;
        test.attach_at(beside, test.index_of(beside, anchor) + after, node);
    } else if test.is_window(node) && (tabs || stack.is_some()) {
        if stack == Some(parent) {
            return Ok(()); // already stacked with it
        }
        test.vacate(node);
        if stack.is_none() {
            let is_only_child = prepare_wrap(&mut test, target)?;
            wrap(&mut test, target, Kind::Stack, is_only_child, auto_collapse)?;
        }
        let made = stack.is_none();
        let stack = test.parent(target).ok_or(Error::Argument)?;
        test.node_mut(stack).transient |= made;
        test.attach(stack, node);
    } else {
        test.swap(node, anchor);
        added = false;
    }
    if test.is_attached(parent) {
        test.cleanup(parent, auto_collapse);
    }
    if let Some(p) = test.parent(node).filter(|_| added) {
        test.consume_slots(p);
    }
    test.measure(&min_size);
    test.arrange().map_err(|_| TilingError::TargetCannotFit)?;
    *tree = test;
    Ok(())
}

fn reorder(tree: &mut Tree, node: NodeId, index: usize) -> Option<()> {
    let parent = tree.parent(node)?;
    let target = tree.children(parent).iter().copied().filter(|&c| !tree.is_placeholder(c)).nth(index)?;
    tree.move_child(parent, tree.index_of(parent, node), tree.index_of(parent, target));
    Some(())
}

/// What a node dropped at `pt` lands on: another window, free space, or the strip a panel has its bar on.
/// Free space is somewhere to put a window, at the top level too: what is dropped there is tiled
/// there, not let go.
fn drop_target(tree: &Tree, node: NodeId, pt: Point) -> Option<NodeId> {
    let all = tree.nodes(tree.root);
    let slot = |x: NodeId| tree.is_placeholder(x);
    let windows = || all.iter().copied().filter(|&x| tree.is_window(x) && x != node);
    // How far outside a node's rectangle the point is.
    let far = |x: NodeId| {
        let r = tree.computed_rect(x);
        (r.left - pt.x).max(pt.x - r.right).max(r.top - pt.y).max(pt.y - r.bottom)
    };
    windows()
        .chain(all.iter().copied().filter(|&x| slot(x)))
        .find(|&x| tree.computed_rect(x).contains(pt))
        .or_else(|| {
            all.iter().copied().filter(|&x| tree.is_panel(x) && x != node).find(|&x| {
                let (r, p) = (tree.computed_rect(x), tree.node(x).padding);
                Rect::offset_and_size(r.left - p.left, r.top - p.top, r.width() + p.left + p.right, p.top).contains(pt)
            })
        })
        // In the gap between tiles, the nearer of them: there is no dead ground to cross on the way
        // from one to the next, and nothing is let go by being dropped a few pixels off.
        .or_else(|| windows().filter(|&x| tree.parent(x).is_some_and(|p| far(x) <= tree.node(p).spacing)).min_by_key(|&x| far(x)))
}

/// Tiles `node` at a side of the whole area, the way windows are snapped to screen edges: a free
/// column or corner there is taken as it is, otherwise the window gets half the width and the rest
/// moves over. Returns the top-level tile to give that half to, once the tree has been arranged.
fn snap_node(tree: &mut Tree, node: NodeId, area: Area, auto_collapse: bool) -> Option<NodeId> {
    use Area::*;
    let root = tree.root;
    if let Some(parent) = tree.parent(node) {
        tree.vacate(node);
        tree.cleanup(parent, auto_collapse);
    }
    tree.reorient_root(Orientation::Horizontal);
    let (left, upper) = (matches!(area, Left | TopLeft | BottomLeft), matches!(area, TopLeft | TopRight));
    let columns = tree.children(root).to_vec();
    let edge = if left { columns.first() } else { columns.last() }.copied();
    // A column of its own at that edge, or in the middle; alone, it shares the area with free space.
    let column_at_edge = |tree: &mut Tree, column: NodeId| {
        let index = match area {
            Middle => columns.len() / 2,
            _ if left => 0,
            _ => usize::MAX,
        };
        tree.attach_at(root, index, column);
        if columns.is_empty() {
            for index in if area == Middle { vec![0, 2] } else { vec![if left { 1 } else { 0 }] } {
                let free = tree.new_node(Kind::Placeholder);
                tree.attach_at(root, index, free);
            }
        }
        Some(column)
    };
    match area {
        Left | Right => match edge.filter(|&e| tree.is_placeholder(e)) {
            Some(free) => {
                tree.replace(free, node);
                None
            }
            None => column_at_edge(tree, node),
        },
        Full | Middle => column_at_edge(tree, node),
        _ => {
            // A corner: the upper or lower half of the column at that edge.
            let corner_of = |tree: &Tree, column: NodeId| if upper { tree.children(column).first() } else { tree.children(column).last() }.copied();
            let free_corner = edge.filter(|&e| tree.can_resize_in(e, Orientation::Vertical)).and_then(|e| corner_of(tree, e)).filter(|&c| tree.is_placeholder(c));
            if let Some(free) = free_corner {
                tree.replace(free, node);
                return None;
            }
            let (column, free) = (tree.new_node(Kind::split(Orientation::Vertical)), tree.new_node(Kind::Placeholder));
            let (top, bottom) = if upper { (node, free) } else { (free, node) };
            tree.attach(column, top);
            tree.attach(column, bottom);
            match edge.filter(|&e| tree.is_placeholder(e)) {
                Some(free_column) => {
                    tree.replace(free_column, column);
                    None
                }
                None => column_at_edge(tree, column),
            }
        }
    }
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

    /// Registers `count` windows side by side in the root panel.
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
            Kind::Placeholder => "_".into(),
            Kind::Stack => format!("S[{inner}]"),
            Kind::Split { orientation, .. } => format!("{}[{inner}]", if *orientation == Orientation::Horizontal { 'H' } else { 'V' }),
        }
    }

    /// Whatever the user does, in whatever order, on whatever display: the tree stays a tree
    /// (`Tree::check_structure`), and once it is laid out the way the service lays it out, the tiles
    /// fill the work area without overlapping and no window is smaller than it can be
    /// (`Tree::check_geometry`). Operations that promise to change nothing when they fail do not, a
    /// resize never makes a layout impossible, and `move_before` puts the node before its anchor.
    #[test]
    fn any_sequence_of_operations_leaves_a_sound_layout() {
        crate::prop::check(1000, |rng| {
            let mut area = Rect::offset_and_size(rng.range(-3000, 3000), rng.range(-2000, 2000), rng.range(1000, 5120), rng.range(700, 2880));
            let mut ws = TilingWorkspace::new(sized);
            ws.rules = Rules::built_in(layout::LAYOUTS[rng.below(layout::LAYOUTS.len())].0);
            let scale = [1.0, 1.25, 1.5, 2.0][rng.below(4)];
            ws.layout = Hints::for_display(area, scale);
            // Half of the time the display is split up into segments, of whatever kind.
            let segments = |rng: &mut crate::prop::Rng| {
                rng.flip().then(|| {
                    let mut segments = Segments::grid(rng.range(1, 6), rng.range(1, 4), crate::segments::WIDE[rng.below(4)].0, rng.range(20, 80));
                    // And shaped by hand from there, some of the time.
                    for _ in 0..rng.below(4) {
                        let (column, row) = (rng.below(6), rng.below(4));
                        match rng.below(4) {
                            0 => segments.divide(column, rng.flip().then_some(row), rng.range(0, 1000) as f64 / 1000.0),
                            1 => _ = segments.add_column(column),
                            2 => _ = segments.add_row(column, row),
                            _ => _ = segments.remove(column, row),
                        }
                    }
                    segments
                })
            };
            ws.segments = segments(rng);
            (ws.auto_collapse, ws.drop_zones, ws.scale) = (rng.flip(), rng.flip(), scale);
            ws.register_desktop(DESKTOP, area, ws.layout.orientation).unwrap();
            let (spacing, padding) = (rng.range(0, 24), Rect::new(0, rng.range(0, 40), 0, 0));
            for step in 0..40 {
                let tree = ws.tree(DESKTOP).unwrap();
                // What can be picked up: windows and nested panels, never the free slots, nor a segment
                // that is nothing but free slots.
                let nodes: Vec<NodeId> = tree.nodes(tree.root).into_iter().skip(1).filter(|&n| !tree.windows(n).is_empty()).collect();
                let windows: Vec<WindowId> = nodes.iter().filter_map(|&n| tree.hwnd(n)).collect();
                let (node, other, hwnd) = (rng.pick(&nodes), rng.pick(&nodes), rng.pick(&windows));
                let pt = Point::new(rng.range(area.left - 40, area.right + 40), rng.range(area.top - 40, area.bottom + 40));
                let (before, operation) = (shape(tree, tree.root), rng.below(22));
                let fresh = step as WindowId + 1;
                // What a preview said a drop would do, to be held against what the drop then did.
                let mut shown: Option<(NodeId, Rect)> = None;
                let result: Result<(), Error> = match (operation, node, hwnd) {
                    (0..=3, ..) => ws.register_window(fresh, Some(DESKTOP), POSITION, rng.range(1, 4) as usize).map(|n| ws.set_focus(n)),
                    (4, _, Some(hwnd)) => ws.unregister_window(hwnd, rng.flip()),
                    (5, Some(node), _) => {
                        ws.set_focus(node);
                        Ok(())
                    }
                    (6 | 7, Some(node), _) => {
                        let plain = rng.flip();
                        shown = ws.preview_move_node(node, pt, plain).map(|preview| (node, preview.rect));
                        ws.move_node(node, pt, plain)
                    }
                    (8, ..) => ws.join_window(fresh, DESKTOP, POSITION, pt).map(|_| ()),
                    (9, Some(node), _) => ws.wrap_in_split_panel(node, rng.flip()),
                    (10, Some(node), _) => ws.wrap_in_stack_panel(node),
                    (11, Some(node), _) => {
                        let anchor = other.unwrap_or(node);
                        let result = ws.move_before(node, anchor);
                        let tree = ws.tree(DESKTOP).unwrap();
                        if result.is_ok() {
                            let panel = tree.parent(node).unwrap();
                            assert_eq!((Some(panel), tree.index_of(panel, node) + 1), (tree.parent(anchor), tree.index_of(panel, anchor)), "step {step}: not before its anchor");
                        }
                        result
                    }
                    (12, Some(node), _) => ws.move_after(node, other.unwrap_or(node)),
                    (13, Some(node), _) => ws.pull_up(node),
                    (14, _, Some(hwnd)) => ws.snap_window(hwnd, [Area::Full, Area::Left, Area::Right, Area::Middle, Area::TopLeft, Area::TopRight, Area::BottomLeft, Area::BottomRight][rng.below(8)]),
                    (15, ..) => {
                        ws.fill_free_space(DESKTOP);
                        Ok(())
                    }
                    (16, Some(node), _) => ws.reorder(node, rng.below(4)),
                    (17, _, Some(hwnd)) => {
                        let old = ws.tree(DESKTOP).unwrap().computed_rect(ws.find_window(hwnd).unwrap().1);
                        let new = Rect::new(old.left + rng.range(-300, 300) * rng.below(2) as i32, old.top + rng.range(-300, 300) * rng.below(2) as i32, old.right + rng.range(-300, 300) * rng.below(2) as i32, old.bottom + rng.range(-300, 300) * rng.below(2) as i32);
                        ws.resize_window(hwnd, new, old).map(|_| ())
                    }
                    (18, _, Some(hwnd)) => ws.register_window_with(fresh, ws.find_window(hwnd).unwrap().1, rng.flip(), POSITION).map(|_| ()),
                    (19, ..) => {
                        // The taskbar moved, or the resolution changed.
                        area = Rect::offset_and_size(area.left, area.top, rng.range(1000, 5120), rng.range(700, 2880));
                        ws.tree_mut(DESKTOP).unwrap().work_area = area;
                        Ok(())
                    }
                    (21, ..) => {
                        let split = segments(rng);
                        ws.segment(DESKTOP, split, rng.range(1, 4) as usize);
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
                if matches!(operation, 8 | 14 | 18) && result.is_err() {
                    let tree = ws.tree(DESKTOP).unwrap();
                    assert_eq!(before, shape(tree, tree.root), "step {step}: operation {operation} failed, and changed the tree");
                }
                // What the service does after every change: style the panels, lay them out, and take the
                // newest window out of the tiling until the rest fits.
                let tree = ws.tree_mut(DESKTOP).unwrap();
                for n in tree.nodes(tree.root) {
                    if tree.is_panel(n) {
                        let panel = tree.node_mut(n);
                        (panel.spacing, panel.padding) = (spacing, padding);
                    }
                }
                tree.check_structure();
                let mut fits = fitted(&mut ws);
                assert!(fits || operation != 17, "step {step}: a resize left a layout that cannot be");
                if let (Some((node, rect)), true, true) = (shown, fits, result.is_ok()) {
                    let tree = ws.tree(DESKTOP).unwrap();
                    assert_eq!(rect, outer_rect(tree, node), "step {step}: what was dropped is not where its preview was");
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
        ws.move_node(n[0], center(&ws, n[1]), true).unwrap();
        assert_eq!(vec![n[1], n[0]], order(&ws));
    }

    #[test]
    fn move_node_flat_long() {
        let (mut ws, n) = with_windows(5);
        layout(&mut ws);
        let step = |ws: &mut TilingWorkspace, node: usize, onto: usize, expected: [usize; 5]| {
            ws.move_node(n[node], center(ws, n[onto]), true).unwrap();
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
        // middle, where the two trade places. So is the title bar, for all that it is at the top.
        let r = ws.tree(DESKTOP).unwrap().computed_rect(n[2]);
        let (middle, mid_y) = (ws.preview_move(1, r.center(), true), r.center().y);
        assert_ne!(middle, ws.preview_move(1, Point::new(r.right - 119, mid_y), true));
        assert_eq!(middle, ws.preview_move(1, Point::new(r.right - 121, mid_y), true));
        assert_eq!(middle, ws.preview_move(1, Point::new(r.center().x, r.top + 15), true));
        assert_ne!(middle, ws.preview_move(1, Point::new(r.center().x, r.top + 60), true));
        // On a display scaled to 150% an edge reaches half as far again.
        let near = Point::new(r.right - 150, mid_y);
        assert_eq!((None, Some((Orientation::Horizontal, 1))), (edge_at(r, near, 1.0), edge_at(r, near, 1.5)));
        // Right edge of the last window: goes there.
        ws.move_window(1, at(&ws, n[2], 0.9, 0.5), true).unwrap();
        assert_eq!(vec![n[1], n[2], n[0]], order(&ws));
        // Bottom centre: tiled vertically, below.
        ws.move_window(1, at(&ws, n[1], 0.5, 0.97), true).unwrap();
        let tree = ws.tree(DESKTOP).unwrap();
        let split = tree.parent(n[0]).unwrap();
        assert!(tree.can_resize_in(split, Orientation::Vertical));
        assert_eq!(&[n[1], n[0]], tree.children(split));
        assert_eq!(&[split, n[2]], tree.children(tree.root));
        assert_eq!(tree.computed_rect(n[1]).bottom, tree.computed_rect(n[0]).top);
        // Dropping it there again changes nothing.
        let before = tree.computed_rect(n[0]);
        ws.move_window(1, at(&ws, n[1], 0.5, 0.97), true).unwrap();
        assert_eq!(before, ws.tree(DESKTOP).unwrap().computed_rect(n[0]));
        // Middle: the two trade places.
        ws.move_window(1, at(&ws, n[2], 0.5, 0.5), true).unwrap();
        let tree = ws.tree(DESKTOP).unwrap();
        assert_eq!((&[n[1], n[2]][..], &[split, n[0]][..]), (tree.children(split), tree.children(tree.root)));
        // And back. With Shift they become tabs of one tile instead.
        ws.move_window(1, at(&ws, n[2], 0.5, 0.5), true).unwrap();
        ws.move_window(1, at(&ws, n[2], 0.5, 0.5), false).unwrap();
        let tree = ws.tree(DESKTOP).unwrap();
        let stack = tree.parent(n[0]).unwrap();
        assert!(tree.is_stack(stack));
        assert_eq!(&[n[2], n[0]], tree.children(stack));
        // An edge of the stack: out of it again, beside it. The stack was only there for the two: with
        // one window left it is gone as well.
        ws.move_window(1, at(&ws, n[2], 0.05, 0.5), true).unwrap();
        let tree = ws.tree(DESKTOP).unwrap();
        assert_eq!(Some(tree.root), tree.parent(n[0]));
        assert_eq!(tree.index_of(tree.root, n[0]) + 1, tree.index_of(tree.root, n[2]));
        assert!(!tree.is_attached(stack));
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
        // In the middle of it: a tab of that tile, which moves nothing.
        assert_eq!(Some(Preview { rect: r, others: Vec::new() }), ws.preview_join(9, DESKTOP, r.center()));
        // Nothing of this has happened yet.
        assert!(!ws.has_window(9) && ws.tree(DESKTOP).unwrap().windows(ws.tree(DESKTOP).unwrap().root).len() == 2);
    }

    #[test]
    fn the_gap_between_tiles_belongs_to_the_nearer_one() {
        let (mut ws, n) = with_windows(3);
        ws.drop_zones = true;
        let tree = ws.tree_mut(DESKTOP).unwrap();
        let root = tree.root;
        tree.node_mut(root).spacing = 20;
        layout(&mut ws);
        // Between the second window and the third: not free space, where a window would be let go.
        let r = ws.tree(DESKTOP).unwrap().computed_rect(n[1]);
        let gap = Point::new(r.right + 10, r.center().y);
        assert!(ws.tree(DESKTOP).unwrap().windows(root).iter().all(|&x| !ws.tree(DESKTOP).unwrap().computed_rect(x).contains(gap)));
        assert!(!ws.over_free_space(1, gap));
        // The first window dropped there goes between the two.
        ws.move_window(1, gap, true).unwrap();
        assert_eq!(vec![n[1], n[0], n[2]], order(&ws));
    }

    #[test]
    fn a_panel_dropped_on_a_stack_trades_places_or_goes_beside() {
        let (mut ws, n) = with_windows(4);
        ws.drop_zones = true;
        layout(&mut ws);
        // Two stacks of two, side by side.
        ws.move_window(2, center(&ws, n[0]), false).unwrap();
        layout(&mut ws);
        ws.move_window(4, center(&ws, n[2]), false).unwrap();
        layout(&mut ws);
        let tree = ws.tree(DESKTOP).unwrap();
        let (a, b) = (tree.parent(n[0]).unwrap(), tree.parent(n[2]).unwrap());
        assert!(tree.is_stack(a) && tree.is_stack(b));
        assert_eq!(vec![a, b], order(&ws));
        // The outline shows the drop, where there used to be nothing to show.
        assert!(ws.preview_move_node(a, center(&ws, n[2]), true).is_some());
        // In the middle of the other stack, where a window would join it, they trade places.
        ws.move_node(a, center(&ws, n[2]), true).unwrap();
        assert_eq!(vec![b, a], order(&ws));
        layout(&mut ws);
        // At an edge of it: beside it on that side, like a window.
        let r = ws.tree(DESKTOP).unwrap().computed_rect(n[2]);
        ws.move_node(a, Point::new(r.left + 5, r.center().y), true).unwrap();
        assert_eq!(vec![a, b], order(&ws));
        // Both are still stacks of two.
        let tree = ws.tree(DESKTOP).unwrap();
        assert_eq!((&[n[0], n[1]][..], &[n[2], n[3]][..]), (tree.children(a), tree.children(b)));
    }

    fn arranged(ws: &mut TilingWorkspace, node: NodeId) -> Rect {
        let tree = ws.tree_mut(DESKTOP).unwrap();
        tree.measure(&min_size);
        tree.arrange().unwrap();
        tree.computed_rect(node)
    }

    #[test]
    fn a_display_split_up_into_segments_keeps_them() {
        use crate::segments::Wide;
        let mut ws = TilingWorkspace::new(min_size);
        ws.segments = Some(Segments::grid(3, 1, Wide::None, 50));
        ws.register_desktop(DESKTOP, WORK_AREA, Orientation::Horizontal).unwrap();
        let thirds = [Rect::new(0, 0, 640, 1080), Rect::new(640, 0, 1280, 1080), Rect::new(1280, 0, 1920, 1080)];
        // The first window has the middle third and no more: the rest of the display stays free.
        let a = ws.register_window(1, Some(DESKTOP), POSITION, 100).unwrap();
        assert_eq!(thirds[1], arranged(&mut ws, a));
        let b = ws.register_window(2, Some(DESKTOP), POSITION, 100).unwrap();
        let c = ws.register_window(3, Some(DESKTOP), POSITION, 100).unwrap();
        assert_eq!((thirds[0], thirds[2]), (arranged(&mut ws, b), arranged(&mut ws, c)));
        // Every segment is taken: the layout decides about the fourth. What it adds gives way again.
        ws.set_focus(c);
        let d = ws.register_window(4, Some(DESKTOP), POSITION, 100).unwrap();
        assert!(arranged(&mut ws, d).width() > 0 && ws.tree(DESKTOP).unwrap().windows(ws.tree(DESKTOP).unwrap().root).len() == 4);
        ws.unregister_window(4, true).unwrap();
        assert_eq!([thirds[1], thirds[0], thirds[2]], [a, b, c].map(|node| arranged(&mut ws, node)));
        // A window that goes leaves its segment free, and the others stay where they are.
        ws.unregister_window(2, true).unwrap();
        assert_eq!([thirds[1], thirds[2]], [a, c].map(|node| arranged(&mut ws, node)));
        // Dropped on the free segment a window moves there, and the one it left is the free one:
        // that is where the next window goes, and where a window that was minimised comes back to.
        ws.move_node(a, Point::new(100, 500), true).unwrap();
        assert_eq!(thirds[0], arranged(&mut ws, a));
        let e = ws.register_window(5, Some(DESKTOP), POSITION, 100).unwrap();
        assert_eq!(thirds[1], arranged(&mut ws, e));
        ws.unregister_window(5, false).unwrap();
        let root = ws.tree(DESKTOP).unwrap().root;
        let e = ws.register_window_in(5, root, POSITION).unwrap();
        assert_eq!([thirds[0], thirds[1], thirds[2]], [a, e, c].map(|node| arranged(&mut ws, node)));
        // Split up another way, the windows are put in afresh: the focused one first, into the wide segment.
        ws.set_focus(c);
        ws.segment(DESKTOP, Some(Segments::grid(2, 2, Wide::Left, 60)), 100);
        let rects: Vec<Rect> = [3, 1, 5].iter().map(|&hwnd| ws.find_window(hwnd).unwrap().1).collect::<Vec<_>>().into_iter().map(|node| arranged(&mut ws, node)).collect();
        assert_eq!(vec![Rect::new(0, 0, 1152, 1080), Rect::new(1152, 0, 1920, 540), Rect::new(1152, 540, 1920, 1080)], rects);
        // Not split up at all, they share the display as the layout has it.
        ws.segment(DESKTOP, None, 100);
        let tree = ws.tree(DESKTOP).unwrap();
        assert!(tree.nodes(tree.root).into_iter().all(|node| !tree.is_placeholder(node)) && tree.windows(tree.root).len() == 3);
        // The last window of a display that is split up closed: nothing is left of what was made of it.
        ws.segment(DESKTOP, Some(Segments::grid(3, 2, Wide::Center, 50)), 100);
        [1, 3, 5].into_iter().for_each(|hwnd| ws.unregister_window(hwnd, true).unwrap());
        let tree = ws.tree(DESKTOP).unwrap();
        assert!(tree.children(tree.root).is_empty());
    }

    #[test]
    fn snapping_tiles_one_window_and_free_space_is_filled_next() {
        let mut ws = workspace();
        let a = ws.register_window(1, Some(DESKTOP), POSITION, 100).unwrap();
        assert_eq!(WORK_AREA, arranged(&mut ws, a));
        // Alone and snapped to the right: the right half. The left half is free.
        assert_eq!(Some(Rect::new(960, 0, 1920, 1080)), ws.preview_snap(1, Area::Right).map(|p| p.rect));
        ws.snap_window(1, Area::Right).unwrap();
        assert_eq!(Rect::new(960, 0, 1920, 1080), arranged(&mut ws, a));
        // Free space is somewhere to drop a window, not somewhere to lose it: dropped on the free half, the window moves there.
        assert!(!ws.over_free_space(1, Point::new(100, 100)) && !ws.over_free_space(1, Point::new(1500, 500)));
        assert_eq!(Some(Rect::new(0, 0, 960, 1080)), ws.preview_move(1, Point::new(100, 100), true).map(|p| p.rect));
        // The next window takes the free half instead of squeezing in beside it.
        let b = ws.register_window(2, Some(DESKTOP), POSITION, 100).unwrap();
        assert_eq!(Rect::new(0, 0, 960, 1080), arranged(&mut ws, b));
        assert!(!ws.over_free_space(1, Point::new(100, 100)));
        // A third is thrown at the top left corner: a quarter there, and the others move over.
        let c = ws.register_window(3, Some(DESKTOP), POSITION, 100).unwrap();
        ws.snap_window(3, Area::TopLeft).unwrap();
        assert_eq!(Rect::new(0, 0, 960, 540), arranged(&mut ws, c));
        assert_eq!((Rect::new(960, 0, 1440, 1080), Rect::new(1440, 0, 1920, 1080)), (arranged(&mut ws, b), arranged(&mut ws, a)));
        // The corner below it is free, so that is where the fourth goes; and the bottom left snap
        // of a fifth has to make room of its own.
        let d = ws.register_window(4, Some(DESKTOP), POSITION, 100).unwrap();
        assert_eq!(Rect::new(0, 540, 960, 1080), arranged(&mut ws, d));
        // Closing the last window next to free space gives the space up.
        let mut alone = workspace();
        let only = alone.register_window(1, Some(DESKTOP), POSITION, 100).unwrap();
        alone.snap_window(1, Area::Middle).unwrap();
        assert_eq!(Rect::new(480, 0, 1440, 1080), arranged(&mut alone, only));
        alone.snap_window(1, Area::BottomRight).unwrap();
        assert_eq!(Rect::new(960, 540, 1920, 1080), arranged(&mut alone, only));
        alone.fill_free_space(DESKTOP);
        assert_eq!(WORK_AREA, arranged(&mut alone, only));
        alone.snap_window(1, Area::Left).unwrap();
        alone.unregister_window(1, true).unwrap();
        let tree = alone.tree(DESKTOP).unwrap();
        assert!(tree.children(tree.root).is_empty());
    }

    #[test]
    fn tabs_are_reordered_by_place() {
        let (mut ws, n) = with_windows(3);
        layout(&mut ws);
        let width = ws.tree(DESKTOP).unwrap().computed_rect(n[2]).width();
        // The last tab dragged to the first place: the preview shows its tile at the front, as wide as it
        // was (give or take the pixel that rounding moves).
        let at_front = |r: Rect| r.left == 0 && (r.width() - width).abs() <= 1;
        // The two tabs it passes each move one place along.
        let preview = ws.preview_reorder(n[2], 0).unwrap();
        assert!(at_front(preview.rect) && preview.others.len() == 2, "{preview:?}");
        ws.reorder(n[2], 0).unwrap();
        assert_eq!(vec![n[2], n[0], n[1]], order(&ws));
        layout(&mut ws);
        assert!(at_front(ws.tree(DESKTOP).unwrap().computed_rect(n[2])));
        ws.reorder(n[2], 1).unwrap();
        assert_eq!(vec![n[0], n[2], n[1]], order(&ws));
        assert_eq!(Err(Error::Argument), ws.reorder(n[2], 3));
    }

    #[test]
    fn a_dragged_panel_is_outlined_with_its_bar() {
        let (mut ws, n) = with_windows(2);
        ws.wrap_in_split_panel(n[0], true).unwrap();
        let panel = ws.tree(DESKTOP).unwrap().parent(n[0]).unwrap();
        ws.tree_of(panel).unwrap().node_mut(panel).padding = Rect::new(0, 30, 0, 0);
        layout(&mut ws);
        let (inside, tile) = (ws.tree(DESKTOP).unwrap().computed_rect(panel), ws.tree(DESKTOP).unwrap().computed_rect(n[0]));
        // Held over its own window it stays where it is, and the outline takes in the strip above.
        let outline = ws.preview_move_node(panel, tile.center(), true).unwrap().rect;
        assert_eq!(Rect::new(inside.left, inside.top - 30, inside.right, inside.bottom), outline);
        // A window's outline is the window.
        assert_eq!(Some(Preview { rect: tile, others: Vec::new() }), ws.preview_reorder(n[0], 0));
    }

    #[test]
    fn a_window_is_stacked_with_one_like_it() {
        let (mut ws, n) = with_windows(2);
        let third = ws.register_window_with(3, n[1], true, Rect::default()).unwrap();
        let tree = ws.tree(DESKTOP).unwrap();
        let stack = tree.parent(third).unwrap();
        assert!(tree.is_stack(stack) && tree.children(stack) == [n[1], third] && order(&ws) == [n[0], stack]);
        // The next one joins the stack that is there, whichever way it was asked to.
        let fourth = ws.register_window_with(4, third, false, Rect::default()).unwrap();
        assert_eq!(Some(stack), ws.tree(DESKTOP).unwrap().parent(fourth));
    }

    #[test]
    fn a_window_is_tiled_beside_one_like_it() {
        let (mut ws, n) = with_windows(2);
        layout(&mut ws);
        // The tile is tall (1000x2000): the two share it one above the other, in a panel of their own.
        let third = ws.register_window_with(3, n[1], false, Rect::default()).unwrap();
        let tree = ws.tree(DESKTOP).unwrap();
        let group = tree.parent(third).unwrap();
        assert!(!tree.is_stack(group) && tree.can_resize_in(group, Orientation::Vertical));
        assert!(tree.children(group) == [n[1], third] && order(&ws) == [n[0], group]);
        // More of them join that panel, each right after the one it is like, while the tiles stay roomy
        // (300px high at least): a seventh tile would not be, and nothing changes.
        let fourth = ws.register_window_with(4, n[1], false, Rect::default()).unwrap();
        assert_eq!([n[1], fourth, third], ws.tree(DESKTOP).unwrap().children(group));
        for hwnd in 5..=7 {
            ws.register_window_with(hwnd, third, false, Rect::default()).unwrap();
        }
        assert_eq!(Err(Error::NoPlacement), ws.register_window_with(8, third, false, Rect::default()));
        assert!(ws.tree(DESKTOP).unwrap().children(group).len() == 6 && !ws.has_window(8));
    }

    #[test]
    fn a_panel_nobody_asked_for_gives_way_to_its_last_window() {
        let (mut ws, n) = with_windows(2);
        let third = ws.register_window_with(3, n[1], false, Rect::default()).unwrap();
        let group = ws.tree(DESKTOP).unwrap().parent(third).unwrap();
        // Minimised, the window is expected back: the panel waits, and takes it back where it was.
        ws.unregister_window(3, false).unwrap();
        assert_eq!(vec![n[0], group], order(&ws));
        let third = ws.register_window_in(3, group, Rect::default()).unwrap();
        // Closed, it is not: the window that is left takes the panel's place.
        ws.unregister_window(3, true).unwrap();
        assert!(order(&ws) == [n[0], n[1]] && !ws.tree(DESKTOP).unwrap().is_attached(third));
        // A panel that was asked for stays, as it always did.
        ws.wrap_in_split_panel(n[1], true).unwrap();
        let asked_for = ws.tree(DESKTOP).unwrap().parent(n[1]).unwrap();
        let fourth = ws.register_window_in(4, asked_for, Rect::default()).unwrap();
        ws.unregister_window(4, true).unwrap();
        assert!(order(&ws) == [n[0], asked_for] && !ws.tree(DESKTOP).unwrap().is_attached(fourth));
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
        let third = ws.register_window_with(3, n[1], false, Rect::default()).unwrap();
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

    #[test]
    fn what_is_dropped_on_a_bar_trades_places_with_the_whole_panel() {
        let (mut ws, n) = with_windows(3);
        ws.drop_zones = true;
        ws.wrap_in_stack_panel(n[0]).unwrap();
        let stack = ws.tree(DESKTOP).unwrap().parent(n[0]).unwrap();
        ws.tree_of(stack).unwrap().node_mut(stack).padding = Rect::new(0, 30, 0, 0);
        layout(&mut ws);
        let bar = |ws: &TilingWorkspace| {
            let r = ws.tree(DESKTOP).unwrap().computed_rect(stack);
            Point::new(r.left + 10, r.top - 15)
        };
        // On the window of the stack: one more tab of it.
        ws.move_node(n[1], center(&ws, n[0]), true).unwrap();
        assert_eq!((&[n[0], n[1]][..], vec![stack, n[2]]), (ws.tree(DESKTOP).unwrap().children(stack), order(&ws)));
        layout(&mut ws);
        // On its bar, wherever on it: the window and the stack trade places, and the stack is as it was.
        let shown = ws.preview_move_node(n[2], bar(&ws), true).unwrap().rect;
        ws.move_node(n[2], bar(&ws), true).unwrap();
        assert_eq!((&[n[0], n[1]][..], vec![n[2], stack]), (ws.tree(DESKTOP).unwrap().children(stack), order(&ws)));
        layout(&mut ws);
        assert_eq!(shown, ws.tree(DESKTOP).unwrap().computed_rect(n[2]));
        // A tab of the stack let go on its own bar is put back: there is nothing for it to trade with.
        ws.move_node(n[1], bar(&ws), true).unwrap();
        assert_eq!((&[n[0], n[1]][..], vec![n[2], stack]), (ws.tree(DESKTOP).unwrap().children(stack), order(&ws)));
        // And the other way round, as it always was: the stack on the window.
        ws.move_node(stack, center(&ws, n[2]), true).unwrap();
        assert_eq!(vec![stack, n[2]], order(&ws));
    }

    /// `cargo test --release -- --ignored perf --nocapture`: what a drag asks of the layout, per mouse move.
    #[test]
    #[ignore = "measures"]
    fn perf_layout() {
        let (mut ws, n) = with_windows(4);
        for (hwnd, beside) in (5..=12).zip(n.iter().cycle()) {
            let _ = ws.wrap_in_split_panel(*beside, true);
            let panel = ws.tree(DESKTOP).unwrap().parent(*beside).unwrap();
            ws.register_window_in(hwnd, panel, POSITION).unwrap();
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
        time("preview of a drop on a window", &mut |i| _ = ws.preview_move_node(n[0], Point::new(1200 + i % 900, 300 + i % 500), true));
        time("preview of a snap", &mut |_| _ = ws.preview_snap(1, Area::Right));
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
    fn move_before_lands_before_even_when_a_panel_disappears() {
        let (mut ws, n) = with_windows(2);
        ws.wrap_in_split_panel(n[0], true).unwrap();
        // The panel around the first window goes away with it, which shifts the second one's index.
        ws.move_before(n[0], n[1]).unwrap();
        assert_eq!(vec![n[0], n[1]], order(&ws));
    }

    #[test]
    fn move_before_and_after_reject_siblings() {
        let (mut ws, n) = with_windows(3);
        assert_eq!(Err(Error::Argument), ws.move_after(n[0], n[1]));
        assert_eq!(Err(Error::Argument), ws.move_before(n[0], n[1]));
    }

    #[test]
    fn pull_up_from_chain() {
        let (mut ws, n) = with_windows(2);
        ws.wrap_in_split_panel(n[0], true).unwrap();
        let tree = ws.tree_mut(DESKTOP).unwrap();
        let (root, split) = (tree.root, tree.parent(n[0]).unwrap());
        tree.detach(root, n[1]);
        tree.attach(split, n[1]);
        ws.wrap_in_stack_panel(n[0]).unwrap();
        let tree = ws.tree_mut(DESKTOP).unwrap();
        tree.detach(split, n[1]);

        // root > split > stack > window
        assert_eq!(&[split], tree.children(root));
        let stack = tree.children(split)[0];
        assert!(tree.is_split(split) && tree.is_stack(stack));
        assert_eq!(&[n[0]], tree.children(stack));
        // The emptied stack is removed; the split is the first ancestor that survives the dry run.
        ws.pull_up(n[0]).unwrap();
        assert_eq!(vec![split], order(&ws));
        assert_eq!(&[n[0]], ws.tree(DESKTOP).unwrap().children(split));
    }

    #[test]
    fn full_panel_splits_the_focused_window() {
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
