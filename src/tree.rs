//! The tiling tree: split panels, stack panels, windows and placeholders.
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
    Stack,
    Window(WindowId),
    Placeholder,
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
    pub padding: Rect,
    pub spacing: i32,
    /// A panel nobody asked for by name (the layout, a drop or grouping made it to hold two windows):
    /// it gives way to its last window, where one that was asked for stays until it is empty.
    pub transient: bool,
    content_min: Point,
    content_max: Point,
    rect: RectF,
}

#[derive(Clone, Debug)]
pub struct Tree {
    nodes: HashMap<NodeId, Node>,
    pub root: NodeId,
    pub work_area: Rect,
    /// How the display is split up into fixed places, if it is (see `segments`).
    pub segments: Option<crate::segments::Segments>,
}

impl Tree {
    pub fn new(orientation: Orientation, work_area: Rect) -> Self {
        let mut tree = Tree { nodes: HashMap::new(), root: 0, work_area, segments: None };
        tree.root = tree.new_node(Kind::split(orientation));
        tree
    }

    /// Creates a detached node.
    pub fn new_node(&mut self, kind: Kind) -> NodeId {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        // A panel has the gaps and the strip for its bar that the top-level panel was given, as every
        // panel has: what is tried out on a copy of the tree (the preview of a drop) is then laid out
        // exactly as the drop will be.
        let style = self.nodes.get(&self.root).filter(|_| matches!(kind, Kind::Split { .. } | Kind::Stack));
        let (spacing, padding) = style.map_or((0, Rect::default()), |root| (root.spacing, root.padding));
        self.nodes.insert(
            id,
            Node {
                kind,
                parent: None,
                children: Vec::new(),
                padding,
                spacing,
                transient: false,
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

    pub fn is_stack(&self, id: NodeId) -> bool {
        matches!(self.node(id).kind, Kind::Stack)
    }

    pub fn is_split(&self, id: NodeId) -> bool {
        matches!(self.node(id).kind, Kind::Split { .. })
    }

    pub fn is_placeholder(&self, id: NodeId) -> bool {
        matches!(self.node(id).kind, Kind::Placeholder)
    }

    pub fn is_panel(&self, id: NodeId) -> bool {
        self.is_split(id) || self.is_stack(id)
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
        let n = self.node(id);
        Point::new(n.content_min.x + n.padding.left + n.padding.right, n.content_min.y + n.padding.top + n.padding.bottom)
    }

    pub fn max_size(&self, id: NodeId) -> Point {
        let n = self.node(id);
        Point::new(n.content_max.x + n.padding.left + n.padding.right, n.content_max.y + n.padding.top + n.padding.bottom)
    }

    pub fn computed_rect(&self, id: NodeId) -> Rect {
        self.node(id).rect.to_rect()
    }

    pub fn computed_content_rect(&self, id: NodeId) -> Rect {
        let r = self.computed_rect(id);
        let p = self.node(id).padding;
        Rect::new(r.left + p.left, r.top + p.top, r.right - p.right, r.bottom - p.bottom)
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

    /// Whether what leaves `panel` leaves its place behind, as free space: the display is split up
    /// into segments, and the panel holds no more than its segments. (More, and something was added
    /// to them: that gives way again.)
    pub fn keeps_slots(&self, panel: NodeId) -> bool {
        let Some(segments) = self.segments else { return false };
        // The top level holds the columns, and a column holds its rows (one row is no panel at
        // all). Which column a panel is cannot be told once they have traded places: as many
        // rows as the one with the most, then.
        let most = match self.parent(panel) {
            None => segments.columns().len(),
            Some(root) if root == self.root => segments.columns().iter().map(|column| column.rows().len()).max().filter(|&rows| rows > 1).unwrap_or(0),
            _ => 0,
        };
        !self.node(panel).transient && self.is_split(panel) && self.children(panel).len() <= most
    }

    /// Takes `node` out of its panel, for good or to go elsewhere. The place of a segment stays.
    pub fn vacate(&mut self, node: NodeId) {
        let Some(parent) = self.parent(node) else { return };
        if self.keeps_slots(parent) {
            let free = self.new_node(Kind::Placeholder);
            self.replace(node, free);
        } else {
            self.detach(parent, node);
        }
    }

    pub fn remove(&mut self, node: NodeId, cleanup: bool, collapse: bool) {
        let Some(old_parent) = self.parent(node) else { return };
        self.vacate(node);
        if cleanup {
            self.cleanup(old_parent, collapse);
        }
    }

    pub fn cleanup(&mut self, panel: NodeId, collapse: bool) {
        self.prune(panel);
        if collapse || self.node(panel).transient {
            self.collapse_if_single(panel);
        }
    }

    /// Takes out a node that is expected back (its window was minimised): as `remove`, except that
    /// a transient panel is kept for it, so that it can return to exactly where it was.
    pub fn set_aside(&mut self, node: NodeId, collapse: bool) {
        let Some(parent) = self.parent(node) else { return };
        self.vacate(node);
        self.prune(parent);
        if collapse {
            self.collapse_if_single(parent);
        }
    }

    fn prune(&mut self, panel: NodeId) {
        if self.keeps_slots(panel) && !self.children(panel).is_empty() {
            return; // segments are there whether or not anything is in them
        }
        // Free slots outlive the windows around them, but not the last of them.
        if self.children(panel).iter().all(|&c| self.is_placeholder(c)) {
            self.remove_placeholders(panel);
        }
        self.remove_if_empty(panel);
    }

    fn remove_if_empty(&mut self, panel: NodeId) {
        if let (true, Some(parent)) = (self.children(panel).is_empty(), self.parent(panel)) {
            self.detach(parent, panel);
            // What is left may be one child, or nothing but free slots, which do not outlive the rest.
            if self.children(parent).len() <= 1 || self.children(parent).iter().all(|&c| self.is_placeholder(c)) {
                self.cleanup(parent, false);
            }
        }
    }

    /// Replaces a single-child panel with its child.
    pub fn collapse_if_single(&mut self, panel: NodeId) {
        if let (&[child], Some(parent)) = (self.children(panel), self.parent(panel)) {
            let index = self.index_of(parent, panel);
            self.set_reference(parent, index, child);
            self.node_mut(child).parent = Some(parent);
            let p = self.node_mut(panel);
            p.parent = None;
            p.children.clear();
        }
    }

    /// Something was put into `panel`: the slots a nested panel kept free for that are used up. Free
    /// space at the top level stays, because that is where the user chose not to tile.
    pub fn consume_slots(&mut self, panel: NodeId) {
        if panel != self.root {
            self.remove_placeholders(panel);
        }
    }

    /// Puts `new` (detached) where `old` is, with its share of the panel; `old` ends up detached.
    pub fn replace(&mut self, old: NodeId, new: NodeId) {
        if let Some(parent) = self.parent(old) {
            self.replace_reference(parent, self.index_of(parent, old), new);
        }
    }

    /// Gives `node` this share of its panel's length; the other children keep their proportions.
    pub fn set_share(&mut self, panel: NodeId, node: NodeId, share: f64) {
        let children = self.children(panel).to_vec();
        let Kind::Split { flex, .. } = &self.node(panel).kind else { return };
        let (length, widths): (f64, Vec<f64>) = (flex.container_width(), flex.items().iter().map(|item| item.width).collect());
        let Some(index) = children.iter().position(|&c| c == node).filter(|_| widths.len() == children.len()) else { return };
        let others = length - widths[index];
        if others > 0.0 {
            let shares: Vec<f64> = (0..widths.len()).map(|i| if i == index { share } else { widths[i] * (1.0 - share) / others }).collect();
            self.set_shares(panel, &shares);
        }
    }

    /// Gives the children of an arranged panel these shares of its length, as far as their limits allow.
    pub fn set_shares(&mut self, panel: NodeId, shares: &[f64]) {
        let children = self.children(panel).to_vec();
        let Kind::Split { flex, .. } = &self.node(panel).kind else { return };
        let length = flex.container_width();
        // From the start, each child trades with the next one; the last takes what remains.
        for (&child, share) in children.iter().zip(shares).take(children.len().saturating_sub(1)) {
            self.resize_to(panel, child, share * length, Grow::TowardsEnd);
        }
    }

    /// Makes the top-level panel run the other way; what it held becomes one tile of it.
    pub fn reorient_root(&mut self, orientation: Orientation) {
        if self.can_resize_in(self.root, orientation) {
            return;
        }
        // Segments are split up along the top level: turned the other way they are no more, and
        // what was free of them is given up.
        if self.segments.take().is_some() {
            self.give_up_free_space(false);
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

    /// Gives up all free space: the tiles fill the area again.
    pub fn give_up_free_space(&mut self, collapse: bool) {
        for slot in self.nodes(self.root).into_iter().filter(|&node| self.is_placeholder(node)).collect::<Vec<_>>() {
            if let Some(parent) = self.parent(slot) {
                self.detach(parent, slot);
                self.cleanup(parent, collapse);
            }
        }
    }

    pub fn remove_placeholders(&mut self, panel: NodeId) {
        for child in self.children(panel).to_vec() {
            if self.is_placeholder(child) {
                self.detach(panel, child);
            }
        }
    }

    /// Puts `panel` (detached, empty) where `node` was and makes `node` its only child.
    pub fn embed(&mut self, node: NodeId, panel: NodeId) {
        let Some(parent) = self.parent(node) else { return };
        let index = self.index_of(parent, node);
        self.replace_reference(parent, index, panel);
        self.attach(panel, node);
    }

    /// Swaps two attached nodes; each takes over the other's slot (and its size).
    pub fn swap(&mut self, a: NodeId, b: NodeId) {
        let (Some(pa), Some(pb)) = (self.parent(a), self.parent(b)) else { return };
        // A node cannot trade places with a panel it is inside of, nor a panel with a tab: stacks hold windows only.
        if self.ancestors(a).contains(&b) || self.ancestors(b).contains(&a) || self.is_panel(a) && self.is_stack(pb) || self.is_panel(b) && self.is_stack(pa) {
            return;
        }
        let (ia, ib) = (self.index_of(pa, a), self.index_of(pb, b));
        self.set_reference(pa, ia, b);
        self.node_mut(b).parent = Some(pa);
        self.set_reference(pb, ib, a);
        self.node_mut(a).parent = Some(pb);
    }

    pub fn move_child(&mut self, panel: NodeId, from: usize, to: usize) {
        let p = self.node_mut(panel);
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
            Kind::Stack => horizontal,
            _ => false,
        };
        if along_axis {
            let next = self.index_of(parent, node) as isize + step;
            if next >= 0 && (next as usize) < p.children.len() {
                return Some(p.children[next as usize]);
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

    pub fn max_size_for_insert(&self, panel: NodeId, node: NodeId) -> Point {
        let p = self.node(panel);
        let r = self.computed_rect(panel);
        let spacing = if self.is_window(node) { p.spacing } else { 0 };
        match &p.kind {
            Kind::Split { orientation, flex } => {
                let content = Rect::new(
                    r.left + p.padding.left + spacing / 2,
                    r.top + p.padding.top + spacing / 2,
                    r.right - p.padding.right - spacing / 2,
                    r.bottom - p.padding.bottom - spacing / 2,
                );
                let min = flex.min_width() as i32;
                match orientation {
                    Orientation::Horizontal => Point::new(content.width() - min, content.height()),
                    Orientation::Vertical => Point::new(content.width(), content.height() - min),
                }
            }
            _ => Point::new(r.width() - spacing, r.height() - spacing),
        }
    }

    pub fn can_resize_in(&self, panel: NodeId, orientation: Orientation) -> bool {
        matches!(self.node(panel).kind, Kind::Split { orientation: o, .. } if o == orientation)
    }

    pub fn resize_to(&mut self, panel: NodeId, node: NodeId, new_length: f64, direction: Grow) {
        let index = self.index_of(panel, node);
        let Kind::Split { flex, .. } = &self.node(panel).kind else { return };
        let Some(item) = flex.items().get(index) else { return };
        self.resize_by(panel, node, new_length - item.width, direction);
    }

    /// Grows `node` by `delta` and returns how much of that was possible. A one-sided resize trades space
    /// with the neighbour on that side only and stops where either of the two reaches its limit.
    pub fn resize_by(&mut self, panel: NodeId, node: NodeId, delta: f64, direction: Grow) -> f64 {
        let index = self.index_of(panel, node);
        let Kind::Split { flex, .. } = &mut self.node_mut(panel).kind else { return 0.0 };
        let items = flex.items();
        if items.len() <= 1 || index >= items.len() {
            return 0.0;
        }
        let (length, item) = (flex.container_width(), items[index]);
        let min_weight = 1.0 / 16.0;
        let mut width = ((item.width + delta) / length).max(min_weight).min(1.0 - min_weight) * length;
        if direction != Grow::Both {
            let neighbour = if direction == Grow::TowardsEnd { items.get(index + 1) } else { index.checked_sub(1).map(|i| &items[i]) };
            // A maximum of 0 means "not arranged yet": nothing to trade.
            let Some(n) = neighbour.copied().filter(|n| n.max > 0.0 && item.max > 0.0) else { return 0.0 };
            width = width.min(item.width + n.width - n.min).min(item.max).max(item.width + n.width - n.max).max(item.min);
        }
        if flex.resize_item(index, width, direction, false).is_ok() { width - item.width } else { 0.0 }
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
            Kind::Placeholder => return,
            Kind::Window(hwnd) => {
                // `min_size()` adds the padding; adding it here as well would count it twice.
                min_size(*hwnd).unwrap_or_default()
            }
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
                Point::new(width, height)
            }
            Kind::Stack => {
                let (mut width, mut height) = (0, 0);
                for &child in &children {
                    let (c, extra) = (self.min_size(child), around(child));
                    width = width.max(c.x + extra);
                    height = height.max(c.y + extra);
                }
                Point::new(width, height)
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
        // (min, max, is_window) along both axes, read before the panel is borrowed mutably.
        let sizes: Vec<(Point, Point, bool)> =
            children.iter().map(|&c| (self.min_size(c), self.max_size(c), self.is_window(c))).collect();
        let n = self.node_mut(id);
        let is_root = n.parent.is_none();
        let mut rect = if is_root { available } else { available.pad(n.padding.into()) };
        n.rect = rect;
        let half = RectF::uniform((n.spacing / 2) as f64);
        let spacing = n.spacing;

        let child_rects: Vec<RectF> = match &mut n.kind {
            Kind::Window(_) | Kind::Placeholder => return Ok(()),
            Kind::Stack => sizes.iter().map(|_| rect).collect(),
            Kind::Split { orientation, flex } => {
                let horizontal = *orientation == Orientation::Horizontal;
                if is_root {
                    rect = rect.pad(half);
                }
                flex.set_container_width(if horizontal { rect.width() } else { rect.height() })?;
                let mut constraints = Vec::with_capacity(sizes.len());
                for (i, &(min, max, is_window)) in sizes.iter().enumerate() {
                    let mut min = if horizontal { min.x } else { min.y } as f64;
                    if is_window {
                        min += spacing as f64;
                    }
                    let max = if horizontal { max.x } else { max.y } as f64;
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
                flex.items()
                    .iter()
                    .map(|item| {
                        let r = if horizontal {
                            RectF::offset_and_size(offset, rect.top, item.width, rect.height())
                        } else {
                            RectF::offset_and_size(rect.left, offset, rect.width(), item.width)
                        };
                        offset += item.width;
                        r
                    })
                    .collect()
            }
        };
        for ((&child, child_rect), &(_, _, is_window)) in children.iter().zip(child_rects).zip(&sizes) {
            self.arrange_node(child, if is_window { child_rect.pad(half) } else { child_rect })?;
        }
        Ok(())
    }
}

/// What every tree is relied on to be, spelled out for the property tests. Both panic with what is wrong.
#[cfg(test)]
impl Tree {
    /// Holds whatever was done to the tree: it is a tree (one parent each, no node twice), a split
    /// panel has a size for every child, a stack holds no panels, a window is in it once, and no
    /// nested panel is left without anything in it.
    pub fn check_structure(&self) {
        assert!(self.node(self.root).parent.is_none() && self.is_split(self.root), "the root is not a top-level split panel");
        let (mut seen, mut windows, mut pending) = (std::collections::HashSet::new(), std::collections::HashSet::new(), vec![self.root]);
        while let Some(id) = pending.pop() {
            assert!(seen.insert(id), "node {id} is in the tree twice");
            let node = self.node(id);
            for &child in &node.children {
                assert_eq!(Some(id), self.node(child).parent, "child {child} of {id} names another parent");
            }
            match &node.kind {
                Kind::Split { flex, .. } => assert_eq!(node.children.len(), flex.items().len(), "panel {id} lacks a size for a child"),
                Kind::Stack => assert!(!node.children.iter().any(|&c| self.is_panel(c)), "stack {id} holds a panel"),
                Kind::Window(hwnd) => assert!(node.children.is_empty() && windows.insert(*hwnd), "window {hwnd} is in the tree twice"),
                Kind::Placeholder => assert!(node.children.is_empty(), "free slot {id} has children"),
            }
            // (Segments are there before their windows.)
            let segments = self.keeps_slots(id) && !node.children.is_empty();
            assert!(id == self.root || !self.is_panel(id) || segments || node.children.iter().any(|&c| !self.is_placeholder(c)), "panel {id} holds nothing");
            pending.extend(&node.children);
        }
    }

    /// Holds once `arrange` has succeeded: the children of a split panel fill it side by side, in
    /// order, with nothing between them; every window is inside the work area and no smaller than it
    /// can be; and windows overlap only as tabs of one stack. A pixel of rounding is allowed.
    pub fn check_geometry(&self, min_size: &dyn Fn(WindowId) -> Option<Point>) {
        let inside = |inner: Rect, outer: Rect| inner.left >= outer.left - 1 && inner.top >= outer.top - 1 && inner.right <= outer.right + 1 && inner.bottom <= outer.bottom + 1;
        for id in self.nodes(self.root) {
            let node = self.node(id);
            if let (Kind::Split { orientation, flex }, false) = (&node.kind, node.children.is_empty()) {
                assert!((flex.used_width() - flex.container_width()).abs() < 0.5, "panel {id} uses {} of {}", flex.used_width(), flex.container_width());
                let along = |r: RectF| if *orientation == Orientation::Horizontal { (r.left, r.right) } else { (r.top, r.bottom) };
                // A window keeps half the spacing to itself on every side; its slot is that much larger.
                let slot = |c: NodeId| {
                    let (start, end) = along(self.node(c).rect);
                    let (own, around) = (self.node(c).padding, if self.is_window(c) { (node.spacing / 2) as f64 } else { 0.0 });
                    let (before, after) = if *orientation == Orientation::Horizontal { (own.left, own.right) } else { (own.top, own.bottom) };
                    if self.is_window(c) { (start - around, end + around) } else { (start - before as f64, end + after as f64) }
                };
                for pair in node.children.windows(2) {
                    assert!((slot(pair[0]).1 - slot(pair[1]).0).abs() < 0.5, "children {pair:?} of panel {id} do not meet: {:?} {:?}", slot(pair[0]), slot(pair[1]));
                }
            }
        }
        let windows = self.windows(self.root);
        for (i, &a) in windows.iter().enumerate() {
            let (r, min) = (self.computed_rect(a), self.hwnd(a).and_then(min_size).unwrap_or_default());
            assert!(inside(r, self.work_area), "window {a} at {r:?} is outside {:?}", self.work_area);
            assert!(r.width() >= min.x - 1 && r.height() >= min.y - 1, "window {a} at {r:?} is smaller than {min:?}");
            for &b in &windows[i + 1..] {
                let o = self.computed_rect(b);
                let overlap = r.left.max(o.left) < r.right.min(o.right) - 1 && r.top.max(o.top) < r.bottom.min(o.bottom) - 1;
                let tabs = self.ancestors(a).into_iter().find(|&x| self.is_stack(x)).is_some_and(|stack| self.ancestors(b).contains(&stack));
                assert!(!overlap || tabs, "windows {a} at {r:?} and {b} at {o:?} overlap");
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
    fn a_node_does_not_swap_with_its_own_panel() {
        let mut tree = Tree::new(Orientation::Horizontal, WORK_AREA);
        let (a, _) = add(&mut tree, NOTEPAD);
        let (b, _) = add(&mut tree, 10 + NOTEPAD);
        let panel = tree.new_node(Kind::split(Orientation::Vertical));
        tree.embed(a, panel);
        tree.swap(a, panel);
        assert_eq!((&[panel, b][..], &[a][..]), (tree.children(tree.root), tree.children(panel)));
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
