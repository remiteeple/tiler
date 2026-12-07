//! The tiling tree: rows and columns (splits), windows and the empty cells of a grid. What the user
//! sees of it is tiles: a row or column is never drawn, a group of one gives way to its child, and an
//! empty cell takes no room.
//!
//! Nodes live in a per-desktop arena keyed by globally unique, monotonically increasing ids, so a
//! cloned tree keeps the same ids.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::flex::{Flex, Grow, Unsatisfiable};
use crate::geom::{Point, Rect, RectF};

pub type NodeId = u64;
/// Identifies a window to the platform (an HWND on Windows); opaque to the layout code.
pub type WindowId = isize;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Up,
    Right,
    Down,
}

#[derive(Clone, Debug)]
pub enum Kind {
    Split { orientation: Orientation, flex: Flex },
    Window(WindowId),
    EmptyCell,
}

impl Kind {
    pub fn split(orientation: Orientation) -> Self {
        Kind::Split { orientation, flex: Flex::default() }
    }
}

const MAX_SIZE: Point = Point::new(i16::MAX as i32, i16::MAX as i32);

#[derive(Clone, Debug)]
pub struct Node {
    pub kind: Kind,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub spacing: i32,
    /// A column of a grid: what leaves it leaves its cell behind (see `keeps_cells`).
    pub grid_column: bool,
    content_min: Point,
    content_max: Point,
    rect: RectF,
}

#[derive(Clone, Debug)]
pub struct Tree {
    nodes: HashMap<NodeId, Node>,
    pub root: NodeId,
    pub work_area: Rect,
    /// The grid the display is split up into, if it is (see `grid`).
    pub grid: Option<crate::grid::Grid>,
}

impl Tree {
    pub fn new(orientation: Orientation, work_area: Rect) -> Self {
        let mut tree = Tree { nodes: HashMap::new(), root: 0, work_area, grid: None };
        tree.root = tree.new_node(Kind::split(orientation));
        tree
    }

    /// Creates a detached node.
    pub fn new_node(&mut self, kind: Kind) -> NodeId {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        // A group has the gaps the top level was given, as every group has: what is tried out on a copy
        // of the tree (the preview of a drop) is then laid out exactly as the drop will be.
        let spacing = self.nodes.get(&self.root).filter(|_| matches!(kind, Kind::Split { .. })).map_or(0, |root| root.spacing);
        self.nodes.insert(
            id,
            Node {
                kind,
                parent: None,
                children: Vec::new(),
                spacing,
                grid_column: false,
                content_min: Point::default(),
                content_max: MAX_SIZE,
                rect: RectF::default(),
            },
        );
        id
    }

    /// Drops every node that is no longer reachable from the root.
    pub fn gc(&mut self) {
        let live: std::collections::HashSet<NodeId> = self.nodes(self.root).into_iter().collect();
        self.nodes.retain(|id, _| live.contains(id));
    }

    pub fn contains(&self, id: NodeId) -> bool {
        self.nodes.contains_key(&id)
    }

    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[&id]
    }

    pub fn node_mut(&mut self, id: NodeId) -> &mut Node {
        self.nodes.get_mut(&id).expect("stale node id")
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.node(id).parent
    }

    pub fn children(&self, id: NodeId) -> &[NodeId] {
        &self.node(id).children
    }

    pub fn is_window(&self, id: NodeId) -> bool {
        matches!(self.node(id).kind, Kind::Window(_))
    }

    pub fn is_split(&self, id: NodeId) -> bool {
        matches!(self.node(id).kind, Kind::Split { .. })
    }

    pub fn is_empty_cell(&self, id: NodeId) -> bool {
        matches!(self.node(id).kind, Kind::EmptyCell)
    }

    pub fn hwnd(&self, id: NodeId) -> Option<WindowId> {
        match self.node(id).kind {
            Kind::Window(h) => Some(h),
            _ => None,
        }
    }

    /// True if the node exists and hangs off the root.
    pub fn is_attached(&self, id: NodeId) -> bool {
        self.contains(id) && self.path_to_root(id).last() == Some(&self.root)
    }

    /// Pre-order traversal including `id` itself.
    pub fn nodes(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            out.push(n);
            stack.extend(self.children(n).iter().rev());
        }
        out
    }

    /// Window nodes under `id`, in layout order.
    pub fn windows(&self, id: NodeId) -> Vec<NodeId> {
        self.nodes(id).into_iter().filter(|&n| self.is_window(n)).collect()
    }

    pub fn find_node(&self, hwnd: WindowId) -> Option<NodeId> {
        let mut stack = vec![self.root];
        while let Some(n) = stack.pop() {
            if self.hwnd(n) == Some(hwnd) {
                return Some(n);
            }
            stack.extend(self.children(n));
        }
        None
    }

    pub fn ancestors(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut p = self.parent(id);
        while let Some(n) = p {
            out.push(n);
            p = self.parent(n);
        }
        out
    }

    pub fn path_to_root(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = vec![id];
        out.extend(self.ancestors(id));
        out
    }

    /// Returns the child count when `node` is not a child.
    pub fn index_of(&self, parent: NodeId, node: NodeId) -> usize {
        let children = self.children(parent);
        children.iter().position(|&c| c == node).unwrap_or(children.len())
    }

    pub fn min_size(&self, id: NodeId) -> Point {
        self.node(id).content_min
    }

    pub fn max_size(&self, id: NodeId) -> Point {
        self.node(id).content_max
    }

    pub fn computed_rect(&self, id: NodeId) -> Rect {
        self.node(id).rect.to_rect()
    }

    // ---- structure ----

    fn set_reference(&mut self, parent: NodeId, index: usize, node: NodeId) {
        self.node_mut(parent).children[index] = node;
    }

    fn replace_reference(&mut self, parent: NodeId, index: usize, node: NodeId) {
        let original = self.children(parent)[index];
        self.set_reference(parent, index, node);
        self.node_mut(node).parent = Some(parent);
        self.node_mut(original).parent = None;
    }

    pub fn attach(&mut self, parent: NodeId, node: NodeId) {
        self.attach_at(parent, usize::MAX, node);
    }

    pub fn attach_at(&mut self, parent: NodeId, index: usize, node: NodeId) {
        self.node_mut(node).parent = Some(parent);
        let p = self.node_mut(parent);
        let index = index.min(p.children.len());
        p.children.insert(index, node);
        if let Kind::Split { flex, .. } = &mut p.kind {
            // Sized on the next arrange pass.
            if flex.insert_item(index, 0.0, 0.0).is_err() {
                flex.insert_empty(index);
            }
        }
    }

    pub fn detach(&mut self, parent: NodeId, node: NodeId) {
        let p = self.node_mut(parent);
        let Some(index) = p.children.iter().position(|&c| c == node) else { return };
        p.children.remove(index);
        if let Kind::Split { flex, .. } = &mut p.kind {
            flex.remove_item(index);
        }
        self.node_mut(node).parent = None;
    }

    /// Whether what leaves `group` leaves its cell behind, empty: the display is a grid, `group` is
    /// its top level or one of its columns, and it holds no more than its cells. (More, and something
    /// was added to them: that gives way again.)
    pub fn keeps_cells(&self, group: NodeId) -> bool {
        let Some(grid) = self.grid else { return false };
        // The top level holds the columns, and a column holds its rows (one row is no group at
        // all). Which column a group is cannot be told once they have traded places: as many
        // rows as the one with the most, then.
        let most = match self.parent(group) {
            None => grid.columns().len(),
            Some(root) if root == self.root && self.node(group).grid_column => grid.columns().iter().map(|column| column.rows().len()).max().unwrap_or(0),
            _ => 0,
        };
        self.is_split(group) && self.children(group).len() <= most
    }

    /// Whether `node` takes room in its group: what holds a window does. An empty cell of a grid, or
    /// a column of nothing else, keeps its share for the next window, and meanwhile the others have
    /// all of the group, in their proportions (see `stretch`).
    pub fn takes_room(&self, node: NodeId) -> bool {
        self.is_window(node) || self.children(node).iter().any(|&c| self.takes_room(c))
    }

    /// Which children of `group` take room: all of them where none holds a window, so that an empty
    /// grid is laid out as it is meant to be, ready for its first window.
    fn room(&self, group: NodeId) -> Vec<bool> {
        let room: Vec<bool> = self.children(group).iter().map(|&c| self.takes_room(c)).collect();
        if room.contains(&true) { room } else { vec![true; room.len()] }
    }

    /// Where `node` is in the work area by the shares it and the groups around it have, as if every
    /// cell took room: how the empty cells of a grid, which take none, are told apart.
    pub fn share_rect(&self, node: NodeId) -> RectF {
        let Some(group) = self.parent(node) else { return self.work_area.into() };
        let outer = self.share_rect(group);
        let Kind::Split { orientation, flex } = &self.node(group).kind else { return outer };
        let (widths, index) = (flex.items().iter().map(|item| item.width).collect::<Vec<f64>>(), self.index_of(group, node));
        let total: f64 = widths.iter().sum();
        let Some(&width) = widths.get(index).filter(|_| total > 0.0) else { return outer };
        let (start, share) = (widths[..index].iter().sum::<f64>() / total, width / total);
        match orientation {
            Orientation::Horizontal => RectF::offset_and_size(outer.left + start * outer.width(), outer.top, share * outer.width(), outer.height()),
            Orientation::Vertical => RectF::offset_and_size(outer.left, outer.top + start * outer.height(), outer.width(), share * outer.height()),
        }
    }

    /// Takes `node` out of its group, for good or to go elsewhere. The cell of a grid stays.
    pub fn vacate(&mut self, node: NodeId) {
        let Some(parent) = self.parent(node) else { return };
        if self.keeps_cells(parent) {
            let cell = self.new_node(Kind::EmptyCell);
            self.replace(node, cell);
        } else {
            self.detach(parent, node);
        }
    }

    pub fn remove(&mut self, node: NodeId) {
        let Some(old_parent) = self.parent(node) else { return };
        self.vacate(node);
        self.cleanup(old_parent);
    }

    /// Something left `group`: emptied it goes, and with one child left that child takes its place.
    pub fn cleanup(&mut self, group: NodeId) {
        self.prune(group);
        self.collapse_if_single(group);
    }

    fn prune(&mut self, group: NodeId) {
        if self.keeps_cells(group) && !self.children(group).is_empty() {
            return; // the cells of a grid are there whether or not anything is in them
        }
        // Empty cells outlive the windows around them, but not the last of them.
        if self.children(group).iter().all(|&c| self.is_empty_cell(c)) {
            self.remove_empty_cells(group);
        }
        self.remove_if_empty(group);
    }

    fn remove_if_empty(&mut self, group: NodeId) {
        if let (true, Some(parent)) = (self.children(group).is_empty(), self.parent(group)) {
            self.detach(parent, group);
            // What is left may be one child, or nothing but empty cells, which do not outlive the rest.
            self.cleanup(parent);
        }
    }

    /// Replaces a group of one with its child.
    pub fn collapse_if_single(&mut self, group: NodeId) {
        if let (&[child], Some(parent)) = (self.children(group), self.parent(group)) {
            let index = self.index_of(parent, group);
            self.set_reference(parent, index, child);
            self.node_mut(child).parent = Some(parent);
            let p = self.node_mut(group);
            p.parent = None;
            p.children.clear();
        }
    }

    /// Puts `node` (detached) into `group` at `index`, as `attach_at` does. In a grid column it takes
    /// the empty cell nearest to there, if there is one, and every row keeps its share: the windows in
    /// between move along a row. Returns whether it took one.
    pub fn insert(&mut self, group: NodeId, index: usize, node: NodeId) -> bool {
        let in_grid = self.node(group).grid_column;
        let nearest = self.children(group).iter().copied().enumerate().filter(|&(_, c)| in_grid && self.is_empty_cell(c)).min_by_key(|&(at, _)| at.abs_diff(index));
        let Some((at, cell)) = nearest else {
            self.attach_at(group, index, node);
            return false;
        };
        self.replace(cell, node);
        // The child moves; the sizes stay where they are.
        let children = &mut self.node_mut(group).children;
        children.remove(at);
        children.insert(if at < index { index - 1 } else { index }.min(children.len()), node);
        true
    }

    /// Puts `new` (detached) where `old` is, with its share of the group; `old` ends up detached.
    pub fn replace(&mut self, old: NodeId, new: NodeId) {
        if let Some(parent) = self.parent(old) {
            self.replace_reference(parent, self.index_of(parent, old), new);
        }
    }

    /// Gives `node` this share of its group's length; the other children keep their proportions.
    pub fn set_share(&mut self, group: NodeId, node: NodeId, share: f64) {
        let children = self.children(group).to_vec();
        let Kind::Split { flex, .. } = &self.node(group).kind else { return };
        let (length, widths): (f64, Vec<f64>) = (flex.container_width(), flex.items().iter().map(|item| item.width).collect());
        let Some(index) = children.iter().position(|&c| c == node).filter(|_| widths.len() == children.len()) else { return };
        let others = length - widths[index];
        if others > 0.0 {
            let shares: Vec<f64> = (0..widths.len()).map(|i| if i == index { share } else { widths[i] * (1.0 - share) / others }).collect();
            self.set_shares(group, &shares);
        }
    }

    /// Gives the children of an arranged row or column these shares of its length, as far as their limits allow.
    pub fn set_shares(&mut self, group: NodeId, shares: &[f64]) {
        let children = self.children(group).to_vec();
        let Kind::Split { flex, .. } = &self.node(group).kind else { return };
        let length = flex.container_width();
        // From the start, each child trades with the next one; the last takes what remains.
        for (&child, share) in children.iter().zip(shares).take(children.len().saturating_sub(1)) {
            self.resize_to(group, child, share * length, Grow::TowardsEnd);
        }
    }

    /// Makes the top level run the other way; what it held becomes one tile of it.
    pub fn reorient_root(&mut self, orientation: Orientation) {
        if self.can_resize_in(self.root, orientation) {
            return;
        }
        // A grid is split up along the top level: turned the other way it is no more, and its empty
        // cells are given up.
        if self.grid.take().is_some() {
            self.give_up_empty_cells(self.root);
        }
        let (root, children) = (self.root, self.children(self.root).to_vec());
        let Kind::Split { orientation: old, .. } = self.node(root).kind else { return };
        children.iter().for_each(|&child| self.detach(root, child));
        self.node_mut(root).kind = Kind::split(orientation);
        let holder = if children.len() > 1 {
            let inner = self.new_node(Kind::split(old));
            self.attach(root, inner);
            inner
        } else {
            root
        };
        children.into_iter().for_each(|child| self.attach(holder, child));
    }

    /// Takes the empty cells out of `within` (and what held only them), the grid being no more.
    pub fn give_up_empty_cells(&mut self, within: NodeId) {
        for cell in self.nodes(within).into_iter().filter(|&node| self.is_empty_cell(node)).collect::<Vec<_>>() {
            if let Some(parent) = self.parent(cell) {
                self.detach(parent, cell);
                self.cleanup(parent);
            }
        }
    }

    pub fn remove_empty_cells(&mut self, group: NodeId) {
        for child in self.children(group).to_vec() {
            if self.is_empty_cell(child) {
                self.detach(group, child);
            }
        }
    }

    /// Puts `group` (detached, empty) where `node` was and makes `node` its only child.
    pub fn embed(&mut self, node: NodeId, group: NodeId) {
        let Some(parent) = self.parent(node) else { return };
        let index = self.index_of(parent, node);
        self.replace_reference(parent, index, group);
        self.attach(group, node);
    }

    /// Swaps two attached nodes; each takes over the other's place (and its size).
    pub fn swap(&mut self, a: NodeId, b: NodeId) {
        let (Some(pa), Some(pb)) = (self.parent(a), self.parent(b)) else { return };
        // A node cannot trade places with a group it is inside of.
        if self.ancestors(a).contains(&b) || self.ancestors(b).contains(&a) {
            return;
        }
        let (ia, ib) = (self.index_of(pa, a), self.index_of(pb, b));
        self.set_reference(pa, ia, b);
        self.node_mut(b).parent = Some(pa);
        self.set_reference(pb, ib, a);
        self.node_mut(a).parent = Some(pb);
    }

    pub fn move_child(&mut self, group: NodeId, from: usize, to: usize) {
        let p = self.node_mut(group);
        let n = p.children.remove(from);
        p.children.insert(to, n);
        if let Kind::Split { flex, .. } = &mut p.kind {
            flex.move_item(from, to);
        }
    }

    // ---- navigation ----

    fn find_adjacent(&self, node: NodeId, horizontal: bool, step: isize) -> Option<NodeId> {
        let parent = self.parent(node)?;
        let p = self.node(parent);
        let along_axis = match p.kind {
            Kind::Split { orientation, .. } => (orientation == Orientation::Horizontal) == horizontal,
            _ => false,
        };
        if along_axis {
            // Past empty cells, which take no room.
            let index = self.index_of(parent, node);
            let next = if step > 0 { p.children[index + 1..].iter().find(|&&c| self.takes_room(c)) } else { p.children[..index].iter().rev().find(|&&c| self.takes_room(c)) };
            if let Some(&next) = next {
                return Some(next);
            }
        }
        self.find_adjacent(parent, horizontal, step)
    }

    pub fn adjacent_node(&self, node: NodeId, direction: Direction) -> Option<NodeId> {
        match direction {
            Direction::Down => self.find_adjacent(node, false, 1),
            Direction::Up => self.find_adjacent(node, false, -1),
            Direction::Left => self.find_adjacent(node, true, -1),
            Direction::Right => self.find_adjacent(node, true, 1),
        }
    }

    pub fn adjacent_window(&self, node: NodeId, direction: Direction) -> Option<NodeId> {
        let windows = self.windows(self.adjacent_node(node, direction)?);
        match direction {
            Direction::Left | Direction::Up => windows.last().copied(),
            _ => windows.first().copied(),
        }
    }

    // ---- sizing ----

    pub fn max_size_for_insert(&self, group: NodeId, node: NodeId) -> Point {
        let p = self.node(group);
        let r = self.computed_rect(group);
        let spacing = if self.is_window(node) { p.spacing } else { 0 };
        match &p.kind {
            Kind::Split { orientation, flex } => {
                let content = Rect::new(r.left + spacing / 2, r.top + spacing / 2, r.right - spacing / 2, r.bottom - spacing / 2);
                let min = flex.min_width() as i32;
                match orientation {
                    Orientation::Horizontal => Point::new(content.width() - min, content.height()),
                    Orientation::Vertical => Point::new(content.width(), content.height() - min),
                }
            }
            _ => Point::new(r.width() - spacing, r.height() - spacing),
        }
    }

    pub fn can_resize_in(&self, group: NodeId, orientation: Orientation) -> bool {
        matches!(self.node(group).kind, Kind::Split { orientation: o, .. } if o == orientation)
    }

    pub fn resize_to(&mut self, group: NodeId, node: NodeId, new_length: f64, direction: Grow) {
        let (index, room) = (self.index_of(group, node), self.room(group));
        let Kind::Split { flex, .. } = &self.node(group).kind else { return };
        let Some(item) = flex.items().get(index) else { return };
        self.resize_by(group, node, new_length - item.width * stretch(flex, &room), direction);
    }

    /// Grows `node` by `delta` and returns how much of that was possible. A one-sided resize trades space
    /// with the neighbour on that side only and stops where either of the two reaches its limit.
    pub fn resize_by(&mut self, group: NodeId, node: NodeId, delta: f64, direction: Grow) -> f64 {
        let (index, room) = (self.index_of(group, node), self.room(group));
        let Kind::Split { flex, .. } = &mut self.node_mut(group).kind else { return 0.0 };
        let items = flex.items().to_vec();
        if room.iter().filter(|&&takes| takes).count() <= 1 || index >= items.len() {
            return 0.0;
        }
        // Lengths are as on screen, where empty cells that take no room are not there to trade with.
        let stretch = stretch(flex, &room);
        let (length, item, delta) = (flex.container_width() / stretch, items[index], delta / stretch);
        let min_weight = 1.0 / 16.0;
        let mut width = ((item.width + delta) / length).max(min_weight).min(1.0 - min_weight) * length;
        let neighbour = match direction {
            Grow::TowardsEnd => (index + 1..items.len()).find(|&i| room[i]),
            Grow::TowardsStart => (0..index).rev().find(|&i| room[i]),
            Grow::Both => None,
        };
        if direction != Grow::Both {
            // A maximum of 0 means "not arranged yet": nothing to trade.
            let Some(n) = neighbour.map(|i| items[i]).filter(|n| n.max > 0.0 && item.max > 0.0) else { return 0.0 };
            width = width.min(item.width + n.width - n.min).min(item.max).max(item.width + n.width - n.max).max(item.min);
        }
        // Held where they are meanwhile: empty cells that take no room, and in a one-sided resize all but the two.
        let held: Vec<(f64, f64)> = items.iter().enumerate().map(|(i, it)| if room[i] && neighbour.is_none_or(|n| i == n || i == index) { (it.min, it.max) } else { (it.width, it.width) }).collect();
        let resized = flex.update_all_constraints(&held).and_then(|()| flex.resize_item(index, width, Grow::Both, false)).is_ok();
        let _ = flex.update_all_constraints(&items.iter().map(|it| (it.min, it.max)).collect::<Vec<_>>());
        if resized { (width - item.width) * stretch } else { 0.0 }
    }

    // ---- layout ----

    /// Pass 1: collects minimum sizes bottom-up.
    pub fn measure(&mut self, min_size: &dyn Fn(WindowId) -> Option<Point>) {
        self.measure_node(self.root, min_size);
    }

    pub fn measure_node(&mut self, id: NodeId, min_size: &dyn Fn(WindowId) -> Option<Point>) {
        let children = self.children(id).to_vec();
        for &child in &children {
            self.measure_node(child, min_size);
        }
        let n = self.node(id);
        let spacing = n.spacing;
        // As `arrange` has it: a window keeps half the spacing to itself on every side.
        let around = |child: NodeId| if self.is_window(child) { spacing } else { 0 };
        let content_min = match &n.kind {
            Kind::EmptyCell => return,
            Kind::Window(hwnd) => min_size(*hwnd).unwrap_or_default(),
            Kind::Split { orientation, .. } => {
                let (mut width, mut height) = (0, 0);
                for &child in &children {
                    let (c, extra) = (self.min_size(child), around(child));
                    if *orientation == Orientation::Horizontal {
                        width += c.x + extra;
                        height = height.max(c.y + extra);
                    } else {
                        height += c.y + extra;
                        width = width.max(c.x + extra);
                    }
                }
                // Its flex needs a pixel to lay out anything, empty cells too.
                Point::new(width.max(1), height.max(1))
            }
        };
        self.node_mut(id).content_min = content_min;
    }

    /// Pass 2: assigns rectangles top-down. Fails when minimum sizes cannot be honoured.
    pub fn arrange(&mut self) -> Result<(), Unsatisfiable> {
        self.arrange_node(self.root, self.work_area.into())
    }

    fn arrange_node(&mut self, id: NodeId, available: RectF) -> Result<(), Unsatisfiable> {
        let children = self.children(id).to_vec();
        // (min, max, is_window) along both axes, read before the group is borrowed mutably.
        let sizes: Vec<(Point, Point, bool)> =
            children.iter().map(|&c| (self.min_size(c), self.max_size(c), self.is_window(c))).collect();
        let room = self.room(id);
        let n = self.node_mut(id);
        let is_root = n.parent.is_none();
        let mut rect = available;
        n.rect = rect;
        let half = RectF::uniform((n.spacing / 2) as f64);
        let spacing = n.spacing;

        let child_rects: Vec<RectF> = match &mut n.kind {
            Kind::Window(_) | Kind::EmptyCell => return Ok(()),
            Kind::Split { orientation, flex } => {
                let horizontal = *orientation == Orientation::Horizontal;
                if is_root {
                    rect = rect.pad(half);
                }
                let length = if horizontal { rect.width() } else { rect.height() };
                if flex.set_container_width(length).is_err() {
                    // The least sizes it holds may be of windows that have left since (their cells
                    // stay): the ones of now decide, below.
                    let relaxed: Vec<(f64, f64)> = flex.items().iter().map(|item| (0.0, item.max)).collect();
                    flex.update_all_constraints(&relaxed)?;
                    flex.set_container_width(length)?;
                }
                let mut constraints = Vec::with_capacity(sizes.len());
                for (i, &(min, max, is_window)) in sizes.iter().enumerate() {
                    let mut min = if horizontal { min.x } else { min.y } as f64;
                    if is_window {
                        min += spacing as f64;
                    }                    let max = if horizontal { max.x } else { max.y } as f64;
                    if flex.items()[i].max == 0.0 {
                        // First arrange since the child was attached: give it its share now.
                        flex.remove_item(i);
                        if let Err(e) = flex.insert_item(i, min, max) {
                            flex.insert_empty(i);
                            return Err(e);
                        }
                    }
                    constraints.push((min, max));
                }
                flex.update_all_constraints(&constraints)?;
                let mut offset = if horizontal { rect.left } else { rect.top };
                lengths(flex, &room)
                    .into_iter()
                    .map(|width| {
                        let r = if horizontal {
                            RectF::offset_and_size(offset, rect.top, width, rect.height())
                        } else {
                            RectF::offset_and_size(rect.left, offset, rect.width(), width)
                        };
                        offset += width;
                        r
                    })
                    .collect()
            }
        };
        for (((&child, child_rect), &(_, _, is_window)), &takes) in children.iter().zip(child_rects).zip(&sizes).zip(&room) {
            if takes {
                self.arrange_node(child, if is_window { child_rect.pad(half) } else { child_rect })?;
            } else {
                self.node_mut(child).rect = child_rect; // no length, and nothing in it to lay out
            }
        }
        Ok(())
    }
}

/// How much longer on screen than its share each child that takes `room` is: the empty cells that
/// take none leave the whole row or column to the others, in their proportions.
fn stretch(flex: &Flex, room: &[bool]) -> f64 {
    let shown: f64 = flex.items().iter().zip(room).filter(|(_, &takes)| takes).map(|(item, _)| item.width).sum();
    if room.contains(&false) && shown > 0.0 { flex.container_width() / shown } else { 1.0 }
}

/// How long each child is on screen, by `stretch`; evenly, when what takes room has no share at all.
fn lengths(flex: &Flex, room: &[bool]) -> Vec<f64> {
    let (stretch, takers) = (stretch(flex, room), room.iter().filter(|&&takes| takes).count() as f64);
    let none = flex.items().iter().zip(room).all(|(item, &takes)| !takes || item.width <= 0.0);
    flex.items().iter().zip(room).map(|(item, &takes)| if !takes { 0.0 } else if none { flex.container_width() / takers } else { item.width * stretch }).collect()
}

/// What every tree is relied on to be, spelled out for the property tests. Both panic with what is wrong.
#[cfg(test)]
impl Tree {
    /// Holds whatever was done to the tree: it is a tree (one parent each, no node twice), a row or
    /// column has a size for every child, a window is in it once, no group
    /// below the top level has fewer than two children, and only a grid has empty cells: at the top
    /// level, or in one of its columns, which alone may hold nothing else.
    pub fn check_structure(&self) {
        assert!(self.node(self.root).parent.is_none() && self.is_split(self.root), "the root is not a top-level row or column");
        let (mut seen, mut windows, mut pending) = (std::collections::HashSet::new(), std::collections::HashSet::new(), vec![self.root]);
        while let Some(id) = pending.pop() {
            assert!(seen.insert(id), "node {id} is in the tree twice");
            let node = self.node(id);
            for &child in &node.children {
                assert_eq!(Some(id), self.node(child).parent, "child {child} of {id} names another parent");
            }
            match &node.kind {
                Kind::Split { flex, .. } => assert_eq!(node.children.len(), flex.items().len(), "group {id} lacks a size for a child"),
                Kind::Window(hwnd) => assert!(node.children.is_empty() && windows.insert(*hwnd), "window {hwnd} is in the tree twice"),
                Kind::EmptyCell => {
                    let in_grid = node.parent.is_some_and(|p| p == self.root || self.node(p).grid_column);
                    assert!(node.children.is_empty() && self.grid.is_some() && in_grid, "empty cell {id} is not in a grid");
                }
            }
            if id != self.root && self.is_split(id) {
                assert!(node.children.len() > 1, "group {id} has one child");
                assert!(self.keeps_cells(id) || node.children.iter().any(|&c| !self.is_empty_cell(c)), "group {id} holds nothing");
            }
            pending.extend(&node.children);
        }
    }

    /// Holds once `arrange` has succeeded: the children of a row or column that take room fill it side
    /// by side, in order, with nothing between them, and the empty cells that take none have no length
    /// (see `takes_room`); every window is inside the work area and no smaller than it can be; windows
    /// do not overlap; and the tiles (each window with its half of the gaps around it) cover the work
    /// area exactly. A pixel of rounding is allowed.
    pub fn check_geometry(&self, min_size: &dyn Fn(WindowId) -> Option<Point>) {
        let inside = |inner: Rect, outer: Rect| inner.left >= outer.left - 1 && inner.top >= outer.top - 1 && inner.right <= outer.right + 1 && inner.bottom <= outer.bottom + 1;
        // A tile's own room: a window keeps half the spacing to itself on every side.
        let tile = |c: NodeId| {
            let (r, half) = (self.node(c).rect, if self.is_window(c) { self.parent(c).map_or(0, |p| self.node(p).spacing / 2) as f64 } else { 0.0 });
            RectF { left: r.left - half, top: r.top - half, right: r.right + half, bottom: r.bottom + half }
        };
        let (mut tiles, mut pending) = (Vec::new(), vec![self.root]);
        while let Some(id) = pending.pop() {
            let node = self.node(id);
            if self.is_window(id) {
                tiles.push(tile(id));
            }
            let Kind::Split { orientation, flex } = &node.kind else { continue };
            if node.children.is_empty() {
                continue;
            }
            assert!((flex.used_width() - flex.container_width()).abs() < 0.5, "group {id} uses {} of {}", flex.used_width(), flex.container_width());
            let along = |r: RectF| if *orientation == Orientation::Horizontal { (r.left, r.right) } else { (r.top, r.bottom) };
            let room = self.room(id);
            let shown: Vec<NodeId> = node.children.iter().zip(&room).filter(|&(_, &takes)| takes).map(|(&c, _)| c).collect();
            for pair in shown.windows(2) {
                let (a, b) = (along(tile(pair[0])), along(tile(pair[1])));
                assert!((a.1 - b.0).abs() < 0.5, "children {pair:?} of group {id} do not meet: {a:?} {b:?}");
            }
            // The top level keeps half the spacing at its edges, as a window does.
            let ((start, end), inset) = (along(node.rect), if id == self.root { (node.spacing / 2) as f64 } else { 0.0 });
            let (first, last) = (along(tile(shown[0])).0, along(tile(shown[shown.len() - 1])).1);
            assert!((first - start - inset).abs() < 0.5 && (end - inset - last).abs() < 0.5, "the children of group {id} span {first}..{last} of {start}..{end}");
            for (&c, _) in node.children.iter().zip(&room).filter(|&(_, &takes)| !takes) {
                let (start, end) = along(self.node(c).rect);
                assert!(end - start < 0.5, "empty cell {c} of group {id} takes room");
            }
            pending.extend(shown);
        }
        let windows = self.windows(self.root);
        for (i, &a) in windows.iter().enumerate() {
            let (r, min) = (self.computed_rect(a), self.hwnd(a).and_then(min_size).unwrap_or_default());
            assert!(inside(r, self.work_area), "window {a} at {r:?} is outside {:?}", self.work_area);
            assert!(r.width() >= min.x - 1 && r.height() >= min.y - 1, "window {a} at {r:?} is smaller than {min:?}");
            for &b in &windows[i + 1..] {
                let o = self.computed_rect(b);
                let overlap = r.left.max(o.left) < r.right.min(o.right) - 1 && r.top.max(o.top) < r.bottom.min(o.bottom) - 1;
                assert!(!overlap, "windows {a} at {r:?} and {b} at {o:?} overlap");
            }
        }
        // Tiles that do not overlap, inside the work area and as large as it all together, cover it.
        if windows.is_empty() {
            return;
        }
        let area = RectF::from(self.work_area).pad(RectF::uniform((self.node(self.root).spacing / 2) as f64));
        let covered: f64 = tiles.iter().map(|t| t.width() * t.height()).sum();
        assert!((covered - area.width() * area.height()).abs() < tiles.len() as f64, "the tiles cover {covered} of {}: there is a hole", area.width() * area.height());
        for (i, a) in tiles.iter().enumerate() {
            assert!(a.left >= area.left - 0.5 && a.top >= area.top - 0.5 && a.right <= area.right + 0.5 && a.bottom <= area.bottom + 0.5, "tile {a:?} is outside {area:?}");
            for b in &tiles[i + 1..] {
                assert!(a.left.max(b.left) >= a.right.min(b.right) - 0.5 || a.top.max(b.top) >= a.bottom.min(b.bottom) - 0.5, "tiles {a:?} and {b:?} overlap");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK_AREA: Rect = Rect::new(0, 0, 1920, 1080);

    // Mock windows: the minimum size is encoded in the handle's last digit.
    const NOTEPAD: WindowId = 0;
    const EXPLORER: WindowId = 1;
    const DISCORD: WindowId = 2;

    fn min_size(hwnd: WindowId) -> Option<Point> {
        match hwnd % 10 {
            1 => Some(Point::new(161, 243)),
            2 => Some(Point::new(940, 500)),
            _ => None,
        }
    }

    fn add(tree: &mut Tree, hwnd: WindowId) -> (NodeId, Result<(), Unsatisfiable>) {
        let node = tree.new_node(Kind::Window(hwnd));
        tree.attach(tree.root, node);
        tree.measure(&min_size);
        (node, tree.arrange())
    }

    #[test]
    fn one_window_fills_work_area() {
        let mut tree = Tree::new(Orientation::Horizontal, WORK_AREA);
        let (notepad, result) = add(&mut tree, NOTEPAD);
        result.unwrap();
        assert_eq!(WORK_AREA, tree.computed_rect(notepad));
    }

    #[test]
    fn one_sided_resize_stops_at_the_neighbours_minimum() {
        let mut tree = Tree::new(Orientation::Horizontal, WORK_AREA);
        let (a, _) = add(&mut tree, NOTEPAD);
        let (b, _) = add(&mut tree, EXPLORER);
        let (c, result) = add(&mut tree, 10 + NOTEPAD);
        result.unwrap();
        let (before, third) = (tree.computed_rect(b), tree.computed_rect(c));
        // The neighbour gives all it has above its minimum of 161; the third window is not asked.
        let given = tree.resize_by(tree.root, a, 2000.0, Grow::TowardsEnd);
        assert!((given - (before.width() - 161) as f64).abs() <= 1.0, "{given}");
        tree.arrange().unwrap();
        assert_eq!(Rect::new(before.right - 161, 0, before.right, 1080), tree.computed_rect(b));
        assert_eq!(third, tree.computed_rect(c));
        assert_eq!(0.0, tree.resize_by(tree.root, a, 100.0, Grow::TowardsEnd).round());
    }

    #[test]
    fn shrinking_the_work_area_keeps_everything_inside() {
        let mut tree = Tree::new(Orientation::Horizontal, WORK_AREA);
        let _ = add(&mut tree, NOTEPAD);
        let _ = add(&mut tree, 600); // minimum width 600
        let (last, result) = add(&mut tree, 10 + NOTEPAD);
        result.unwrap();
        tree.work_area = Rect::new(0, 0, 1300, 1080);
        tree.measure(&|hwnd| (hwnd == 600).then(|| Point::new(600, 100)));
        tree.arrange().unwrap();
        assert_eq!(1300, tree.computed_rect(last).right);
    }

    #[test]
    fn a_node_does_not_swap_with_its_own_group() {
        let mut tree = Tree::new(Orientation::Horizontal, WORK_AREA);
        let (a, _) = add(&mut tree, NOTEPAD);
        let (b, _) = add(&mut tree, 10 + NOTEPAD);
        let group = tree.new_node(Kind::split(Orientation::Vertical));
        tree.embed(a, group);
        tree.swap(a, group);
        assert_eq!((&[group, b][..], &[a][..]), (tree.children(tree.root), tree.children(group)));
    }

    #[test]
    fn two_and_three_windows_share_equally() {
        let mut tree = Tree::new(Orientation::Horizontal, WORK_AREA);
        let (a, _) = add(&mut tree, NOTEPAD);
        let (b, result) = add(&mut tree, 10 + NOTEPAD);
        result.unwrap();
        assert_eq!(Rect::new(0, 0, 960, 1080), tree.computed_rect(a));
        assert_eq!(Rect::new(960, 0, 1920, 1080), tree.computed_rect(b));

        let (c, result) = add(&mut tree, EXPLORER);
        result.unwrap();
        assert_eq!(Rect::new(0, 0, 640, 1080), tree.computed_rect(a));
        assert_eq!(Rect::new(640, 0, 1280, 1080), tree.computed_rect(b));
        assert_eq!(Rect::new(1280, 0, 1920, 1080), tree.computed_rect(c));
    }

    #[test]
    fn four_windows_one_large() {
        let mut tree = Tree::new(Orientation::Horizontal, WORK_AREA);
        for hwnd in [NOTEPAD, 10 + NOTEPAD, EXPLORER, DISCORD] {
            add(&mut tree, hwnd).1.unwrap();
        }
    }

    #[test]
    fn third_large_window_does_not_fit() {
        let mut tree = Tree::new(Orientation::Horizontal, WORK_AREA);
        add(&mut tree, EXPLORER).1.unwrap();
        add(&mut tree, DISCORD).1.unwrap();
        assert_eq!(Err(Unsatisfiable), add(&mut tree, 10 + DISCORD).1);
    }

    #[test]
    fn window_grows_too_large() {
        let mut tree = Tree::new(Orientation::Horizontal, WORK_AREA);
        add(&mut tree, EXPLORER).1.unwrap();
        add(&mut tree, 10 + EXPLORER).1.unwrap();
        add(&mut tree, DISCORD).1.unwrap();
        // Replace with a larger window to simulate the window growing after it was added
        let grown = tree.new_node(Kind::Window(10 + DISCORD));
        tree.replace_reference(tree.root, 1, grown);
        tree.measure(&min_size);
        assert_eq!(Err(Unsatisfiable), tree.arrange());
    }
}
