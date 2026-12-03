//! Layout policies: where a new window goes and how big tiles ought to be, derived from the
//! display's resolution and aspect ratio.
//!
//! These are hints. They decide the initial placement and initial shares only; afterwards the user
//! can move, nest and resize anything, and hard limits still come from the windows themselves.

use crate::geom::{Point, Rect};
use crate::tree::{Kind, NodeId, Orientation, Tree};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    /// Picks one of the others from the shape of the display.
    Auto,
    /// Next to the focused window, splitting once a panel holds `AutoSplitCount`.
    Classic,
    /// As many columns as fit comfortably, then rows within them (rows first on portrait displays).
    Columns,
    /// Every new window halves the focused tile along its longer side.
    Spiral,
    /// One large main window, the rest stacked beside it.
    MasterStack,
}

/// Every policy with its settings.json name and its label in the settings window.
pub const POLICIES: &[(Policy, &str, &str)] = &[
    (Policy::Auto, "Auto", "Automatic"),
    (Policy::Classic, "Classic", "Classic"),
    (Policy::Columns, "Columns", "Columns"),
    (Policy::Spiral, "Spiral", "Spiral"),
    (Policy::MasterStack, "MasterStack", "Main window and stack"),
];

/// How a window joins a tiled window of the same program, where that is wanted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grouping {
    /// Next to it, in one panel: both stay visible.
    Panel,
    /// Behind it, as a tab of the same tile.
    Stack,
}

/// Every grouping with its settings.json name and its label in the settings window.
pub const GROUPINGS: &[(Grouping, &str, &str)] = &[(Grouping::Panel, "Panel", "Side by side"), (Grouping::Stack, "Stack", "As tabs")];

/// Where on a display a window is snapped to by dropping it at a screen edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    /// The top edge: the window is maximised, as it always was there.
    Full,
    Left,
    Right,
    /// The middle half, full height.
    Middle,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Area {
    /// This part of a display's work area.
    pub fn of(self, work_area: Rect) -> Rect {
        let (r, half_width, half_height) = (work_area, work_area.width() / 2, work_area.height() / 2);
        let (left, right) = match self {
            Area::Full => (r.left, r.right),
            Area::Left | Area::TopLeft | Area::BottomLeft => (r.left, r.left + half_width),
            Area::Right | Area::TopRight | Area::BottomRight => (r.left + half_width, r.right),
            Area::Middle => (r.left + half_width / 2, r.left + half_width / 2 + half_width),
        };
        let (top, bottom) = match self {
            Area::TopLeft | Area::TopRight => (r.top, r.top + half_height),
            Area::BottomLeft | Area::BottomRight => (r.top + half_height, r.bottom),
            _ => (r.top, r.bottom),
        };
        Rect::new(left, top, right, bottom)
    }

    /// Where a window dropped at `cursor` asks to go, the way windows are thrown at screen edges to
    /// snap them: the sides give halves, the corners quarters, the top the whole screen and the bottom
    /// the middle. `None` away from the edges. `reach` is how close (pixels) counts as "at the edge".
    pub fn at_edge(cursor: Point, bounds: Rect, work_area: Rect, reach: i32) -> Option<Area> {
        if !bounds.contains(cursor) {
            return None;
        }
        let (left, right) = (cursor.x < bounds.left + reach, cursor.x >= bounds.right - reach);
        // The taskbar may cover the bottom of the display: the edge of the work area counts there.
        let (top, bottom) = (cursor.y < bounds.top + reach, cursor.y >= work_area.bottom - reach);
        let corner = bounds.height() / 4;
        let (upper, lower) = (cursor.y < bounds.top + corner, cursor.y >= bounds.bottom - corner);
        Some(match (left, right) {
            (true, _) if upper => Area::TopLeft,
            (true, _) if lower => Area::BottomLeft,
            (true, _) => Area::Left,
            (_, true) if upper => Area::TopRight,
            (_, true) if lower => Area::BottomRight,
            (_, true) => Area::Right,
            _ if top => Area::Full,
            _ if bottom => Area::Middle,
            _ => return None,
        })
    }
}

// Comfortable tile sizes in logical (96 DPI) pixels.
const IDEAL_TILE: (f64, f64) = (800.0, 480.0);
const MIN_TILE: (f64, f64) = (480.0, 300.0);
/// From this aspect ratio on, a display is treated as ultrawide.
const ULTRAWIDE: f64 = 2.0;

/// What a policy suggests for one display.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hints {
    /// Never `Auto`.
    pub policy: Policy,
    /// Of the top-level panel: side by side on landscape displays, stacked on portrait ones.
    pub orientation: Orientation,
    /// Tiles along the top-level panel before windows are stacked across it.
    pub max_main: usize,
    /// Tiles across (e.g. rows within a column).
    pub max_cross: usize,
    /// Below this size (pixels) a tile is considered cramped; splits avoid going under it.
    pub min_tile: Point,
    /// On ultrawide displays the first window takes the middle half and leaves the sides free, to be
    /// filled by the next two: nothing has to span the whole width.
    pub center_first: bool,
    /// Share of the display the main window gets under `MasterStack`.
    pub master_ratio: f64,
}

impl Hints {
    /// Derives the hints from the usable area of a display (pixels) and its DPI scaling.
    pub fn for_display(policy: Policy, work_area: Rect, scaling: f64) -> Hints {
        let scaling = if scaling > 0.0 { scaling } else { 1.0 };
        let (width, height) = (work_area.width().max(1) as f64 / scaling, work_area.height().max(1) as f64 / scaling);
        let aspect = width / height;
        let portrait = aspect < 1.0;
        // Only when the layout is left to us: someone who asks for columns gets plain columns.
        let center_first = policy == Policy::Auto && aspect >= ULTRAWIDE;
        let policy = match policy {
            // Tall, very wide or simply large displays have room for a grid; ordinary ones are best
            // used with one main window.
            Policy::Auto if portrait || aspect >= ULTRAWIDE || width >= 2400.0 => Policy::Columns,
            Policy::Auto => Policy::MasterStack,
            other => other,
        };
        let count = |length: f64, ideal: f64, most: f64| (length / ideal).round().clamp(1.0, most) as usize;
        let (max_main, max_cross) = if portrait { (count(height, IDEAL_TILE.1, 6.0), count(width, IDEAL_TILE.0, 4.0)) } else { (count(width, IDEAL_TILE.0, 6.0), count(height, IDEAL_TILE.1, 4.0)) };
        Hints {
            policy,
            orientation: if portrait { Orientation::Vertical } else { Orientation::Horizontal },
            // A wide middle with a column on each side; more windows become rows in the side columns.
            max_main: if center_first { 3 } else { max_main },
            max_cross,
            min_tile: Point::new((MIN_TILE.0 * scaling) as i32, (MIN_TILE.1 * scaling) as i32),
            center_first,
            // 60% on 4:3, down to an even split on ultrawide displays
            master_ratio: 0.5 + 0.1 * ((ULTRAWIDE - aspect) / (ULTRAWIDE - 4.0 / 3.0)).clamp(0.0, 1.0),
        }
    }

    /// The share of the top-level panel its first child should be given now, if the policy has an
    /// opinion: under `MasterStack`, when the second tile has just appeared.
    pub fn master_share(&self, tree: &Tree) -> Option<f64> {
        (self.policy == Policy::MasterStack && tiles(tree, tree.root).len() == 2).then_some(self.master_ratio)
    }
}

/// Where a new window should go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Placement {
    /// At the end of this panel.
    Into(NodeId),
    /// Wrap this window in a new split panel of the given orientation and add the new one to it.
    Split(NodeId, Orientation),
    /// Take the place of this free slot.
    Fill(NodeId),
    /// The first window of an ultrawide display: the middle half, with free space on both sides.
    Center,
}

/// The children of a panel that are not placeholders.
fn tiles(tree: &Tree, panel: NodeId) -> Vec<NodeId> {
    tree.children(panel).iter().copied().filter(|&c| !tree.is_placeholder(c)).collect()
}

fn cross(orientation: Orientation) -> Orientation {
    match orientation {
        Orientation::Horizontal => Orientation::Vertical,
        Orientation::Vertical => Orientation::Horizontal,
    }
}

/// Suggests where to put a new window, given the focused node. `classic_count` is `AutoSplitCount`.
pub fn place(tree: &Tree, focused: Option<NodeId>, hints: &Hints, classic_count: usize) -> Placement {
    let anchor = focused.filter(|&f| tree.contains(f) && tree.is_window(f) && tree.is_attached(f));
    let anchor_parent = anchor.and_then(|a| tree.parent(a));
    let root = tree.root;
    // Free space comes first, whatever the policy: the slot the focused panel keeps, else the largest
    // one anywhere (the right-hand one of equals). That is what fills the other half after a snap.
    let slot_in = |panel: NodeId| tree.children(panel).iter().copied().find(|&c| tree.is_placeholder(c));
    let area = |slot: &NodeId| tree.computed_rect(*slot).width() as i64 * tree.computed_rect(*slot).height() as i64;
    if let Some(slot) = anchor_parent.filter(|&p| p != root).and_then(slot_in).or_else(|| tree.nodes(root).into_iter().filter(|&n| tree.is_placeholder(n)).max_by_key(area)) {
        return Placement::Fill(slot);
    }
    if hints.policy == Policy::Classic {
        return place_classic(tree, anchor, anchor_parent.unwrap_or(root), classic_count);
    }
    if hints.center_first && tree.children(root).is_empty() && tree.can_resize_in(root, Orientation::Horizontal) {
        return Placement::Center;
    }
    // What the user set up explicitly wins: a focused stack.
    if let Some(parent) = anchor_parent.filter(|&p| tree.is_stack(p)) {
        return Placement::Into(parent);
    }
    let top = tiles(tree, root);
    let cross_axis = cross(hints.orientation);
    // Adds to the tile across the main axis: a lone window becomes a panel, a panel grows.
    let grow = |tile: NodeId| if tree.is_window(tile) { Placement::Split(tile, cross_axis) } else { Placement::Into(tile) };
    match hints.policy {
        Policy::Columns => {
            if top.len() < hints.max_main {
                return Placement::Into(root);
            }
            // Every column exists: stack into the focused one while it has room, else the emptiest.
            let rows = |tile: &NodeId| tree.windows(*tile).len();
            let focused_tile = anchor.and_then(|a| top.iter().copied().find(|&t| tree.nodes(t).contains(&a)));
            // Around a wide middle the side columns take the extra windows; the middle stays whole.
            let (sides, focused_tile) = if hints.center_first && top.len() == 3 { (vec![top[0], top[2]], None) } else { (top.clone(), focused_tile) };
            let emptiest = sides.iter().copied().min_by_key(rows);
            match focused_tile.filter(|t| rows(t) < hints.max_cross).or(emptiest.filter(|t| rows(t) < hints.max_cross)) {
                Some(tile) => grow(tile),
                None => Placement::Into(root), // everything is full: one more column it is
            }
        }
        Policy::MasterStack => match top.as_slice() {
            [] | [_] => Placement::Into(root),
            [.., secondary] => grow(*secondary),
        },
        _ => {
            // Spiral: halve the focused (or the newest) tile along its longer side.
            let Some(tile) = anchor.or_else(|| tree.windows(root).into_iter().max()) else { return Placement::Into(root) };
            let size = Some(tree.computed_rect(tile)).filter(|r| r.width() > 0 && r.height() > 0).unwrap_or(tree.work_area);
            let wanted = if side_by_side(size, hints) { Orientation::Horizontal } else { Orientation::Vertical };
            match tree.parent(tile) {
                Some(parent) if tree.can_resize_in(parent, wanted) && tiles(tree, parent).len() == 1 => Placement::Into(parent),
                _ => Placement::Split(tile, wanted),
            }
        }
    }
}

/// Whether a tile of this size is better halved into a left and a right half than into an upper and
/// a lower one: side by side, unless that leaves the halves much taller than wide, or cramped.
pub fn side_by_side(size: Rect, hints: &Hints) -> bool {
    let (half_width, half_height) = (size.width() / 2, size.height() / 2);
    if half_width < hints.min_tile.x && half_height >= hints.min_tile.y {
        false
    } else if half_height < hints.min_tile.y && half_width >= hints.min_tile.x {
        true
    } else {
        size.width() as f64 >= size.height() as f64 * 1.2
    }
}

fn place_classic(tree: &Tree, anchor: Option<NodeId>, parent: NodeId, count: usize) -> Placement {
    let children = tiles(tree, parent);
    if let (true, Kind::Split { orientation, .. }) = (children.len() >= count, &tree.node(parent).kind) {
        // The panel is full: split one of its windows in the other direction.
        let to_split = anchor.filter(|a| children.contains(a)).or(children.last().copied());
        if let Some(to_split) = to_split.filter(|&n| tree.is_window(n)) {
            return Placement::Split(to_split, cross(*orientation));
        }
    }
    Placement::Into(parent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::TilingWorkspace;

    fn hints(policy: Policy, width: i32, height: i32, scaling: f64) -> Hints {
        Hints::for_display(policy, Rect::new(0, 0, width, height), scaling)
    }

    /// On any display, wherever it is and however it is scaled: every area lies within the work
    /// area, the halves and the quarters meet with nothing between them, nothing outside the display
    /// is at one of its edges, and the hints are ones a layout can be made from.
    #[test]
    fn areas_and_hints_suit_any_display() {
        crate::prop::check(3000, |rng| {
            let work = Rect::offset_and_size(rng.range(-5000, 5000), rng.range(-5000, 5000), rng.range(1, 8000), rng.range(1, 5000));
            for area in [Area::Full, Area::Left, Area::Right, Area::Middle, Area::TopLeft, Area::TopRight, Area::BottomLeft, Area::BottomRight] {
                let r = area.of(work);
                assert!(work.left <= r.left && r.left <= r.right && r.right <= work.right && work.top <= r.top && r.top <= r.bottom && r.bottom <= work.bottom, "{area:?} of {work:?} is {r:?}");
            }
            let of = |area: Area| area.of(work);
            assert_eq!((work.left, of(Area::Left).right, work.right), (of(Area::Left).left, of(Area::Right).left, of(Area::Right).right));
            assert_eq!((of(Area::TopLeft).right, of(Area::TopLeft).bottom, of(Area::TopRight).bottom), (of(Area::TopRight).left, of(Area::BottomLeft).top, of(Area::BottomRight).top));
            let cursor = Point::new(rng.range(-6000, 14000), rng.range(-6000, 11000));
            assert!(work.contains(cursor) || Area::at_edge(cursor, work, work, 16).is_none());
            let policy = POLICIES[rng.below(POLICIES.len())].0;
            let hints = Hints::for_display(policy, work, [0.0, 1.0, 1.25, 1.5, 2.0, 3.5][rng.below(6)]);
            assert!(hints.policy != Policy::Auto && hints.max_main >= 1 && hints.max_cross >= 1 && hints.min_tile.x > 0 && hints.min_tile.y > 0, "{hints:?}");
            assert!((0.5..=0.6).contains(&hints.master_ratio), "{hints:?}");
        });
    }

    #[test]
    fn hints_follow_resolution_and_aspect() {
        let full_hd = hints(Policy::Auto, 1920, 1080, 1.0);
        assert_eq!((Policy::MasterStack, Orientation::Horizontal, 2, 2), (full_hd.policy, full_hd.orientation, full_hd.max_main, full_hd.max_cross));
        assert!(!full_hd.center_first);
        assert!((full_hd.master_ratio - 0.533).abs() < 0.01);
        assert!((hints(Policy::Auto, 1600, 1200, 1.0).master_ratio - 0.6).abs() < 0.001);

        let ultrawide = hints(Policy::Auto, 3440, 1440, 1.0);
        assert_eq!((Policy::Columns, 3, 3, true), (ultrawide.policy, ultrawide.max_main, ultrawide.max_cross, ultrawide.center_first));
        assert_eq!(0.5, ultrawide.master_ratio);

        let portrait = hints(Policy::Auto, 1080, 1920, 1.0);
        assert_eq!((Policy::Columns, Orientation::Vertical, 4, 1), (portrait.policy, portrait.orientation, portrait.max_main, portrait.max_cross));

        // A 4K panel at 150% is a 2560x1440 desktop: three columns, and sizes scale with the DPI.
        let scaled = hints(Policy::Auto, 3840, 2160, 1.5);
        assert_eq!((Policy::Columns, 3, 3, Point::new(720, 450)), (scaled.policy, scaled.max_main, scaled.max_cross, scaled.min_tile));
        assert_eq!(Policy::MasterStack, hints(Policy::Auto, 2560, 1440, 1.25).policy);

        // An explicit choice is kept, and Classic never limits tile widths.
        assert_eq!(Policy::Spiral, hints(Policy::Spiral, 3440, 1440, 1.0).policy);
        assert!(!hints(Policy::Classic, 3440, 1440, 1.0).center_first);
    }

    #[test]
    fn an_ultrawide_display_fills_from_the_middle() {
        // The first window takes the middle half; the next two the quarters beside it (right first).
        assert_eq!(vec![Rect::new(860, 0, 2580, 1440)], tile(Policy::Auto, 3440, 1440, 1));
        assert_eq!(vec![Rect::new(860, 0, 2580, 1440), Rect::new(2580, 0, 3440, 1440)], tile(Policy::Auto, 3440, 1440, 2));
        let three = tile(Policy::Auto, 3440, 1440, 3);
        assert_eq!(Rect::new(0, 0, 860, 1440), three[2]);
        // From then on the side columns are split; the middle stays whole.
        let five = tile(Policy::Auto, 3440, 1440, 5);
        assert_eq!(Rect::new(860, 0, 2580, 1440), five[0]);
        assert_eq!(5, five.iter().filter(|r| r.width() == 860 || r.width() == 1720).count());
        assert_eq!(4, five.iter().filter(|r| r.height() == 720).count());
    }

    #[test]
    fn areas_and_the_edges_that_ask_for_them() {
        let (bounds, work) = (Rect::new(0, 0, 3440, 1440), Rect::new(0, 0, 3440, 1392));
        assert_eq!(Rect::new(1720, 0, 3440, 1392), Area::Right.of(work));
        assert_eq!(Rect::new(860, 0, 2580, 1392), Area::Middle.of(work));
        assert_eq!(Rect::new(0, 696, 1720, 1392), Area::BottomLeft.of(work));
        let at = |x, y| Area::at_edge(Point::new(x, y), bounds, work, 16);
        assert_eq!((Some(Area::Right), Some(Area::Left)), (at(3439, 700), at(3, 700)));
        assert_eq!((Some(Area::TopLeft), Some(Area::BottomRight)), (at(0, 100), at(3430, 1300)));
        assert_eq!((Some(Area::Full), Some(Area::Middle)), (at(1700, 2), at(1700, 1380)));
        assert_eq!((None, None), (at(1700, 700), at(4000, 700)));
    }

    /// Registers `count` windows, each focused after it arrives, and returns their tiles.
    fn tile(policy: Policy, width: i32, height: i32, count: isize) -> Vec<Rect> {
        let area = Rect::new(0, 0, width, height);
        let mut ws = TilingWorkspace::new(|_| None);
        ws.layout = hints(policy, width, height, 1.0);
        ws.register_desktop(1, area, ws.layout.orientation).unwrap();
        let mut nodes = Vec::new();
        for hwnd in 1..=count {
            let node = ws.register_window(hwnd, Some(1), area, 2).unwrap();
            ws.set_focus(node);
            let tree = ws.tree_mut(1).unwrap();
            tree.measure(&|_| None);
            tree.arrange().unwrap();
            nodes.push(node);
        }
        let tree = ws.tree(1).unwrap();
        nodes.into_iter().map(|n| tree.computed_rect(n)).collect()
    }

    #[test]
    fn master_stack_gives_the_first_window_the_larger_share() {
        let tiles = tile(Policy::MasterStack, 1600, 1200, 3);
        assert_eq!(Rect::new(0, 0, 960, 1200), tiles[0]); // 60% on 4:3
        assert_eq!(Rect::new(960, 0, 1600, 600), tiles[1]);
        assert_eq!(Rect::new(960, 600, 1600, 1200), tiles[2]);
    }

    #[test]
    fn columns_fill_the_width_before_stacking() {
        let tiles = tile(Policy::Columns, 2400, 1000, 4);
        // Three 800px columns; the fourth window joins the focused (third) column.
        assert_eq!(vec![Rect::new(0, 0, 800, 1000), Rect::new(800, 0, 1600, 1000), Rect::new(1600, 0, 2400, 500), Rect::new(1600, 500, 2400, 1000)], tiles);
        // On a portrait display the same policy makes rows.
        assert_eq!(vec![Rect::new(0, 0, 1000, 800), Rect::new(0, 800, 1000, 1600)], tile(Policy::Columns, 1000, 1600, 2));
    }

    #[test]
    fn spiral_halves_the_focused_tile_along_its_longer_side() {
        let tiles = tile(Policy::Spiral, 1920, 1080, 4);
        assert_eq!(vec![Rect::new(0, 0, 960, 1080), Rect::new(960, 0, 1920, 540), Rect::new(960, 540, 1440, 1080), Rect::new(1440, 540, 1920, 1080)], tiles);
    }

    #[test]
    fn classic_splits_at_the_fixed_count() {
        let tiles = tile(Policy::Classic, 1920, 1080, 3);
        assert_eq!(vec![Rect::new(0, 0, 960, 1080), Rect::new(960, 0, 1920, 540), Rect::new(960, 540, 1920, 1080)], tiles);
    }
}
