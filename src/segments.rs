//! Segments: a display split up into fixed places, columns and the rows within them, which windows
//! are then put into. Unlike the tiles a layout makes as windows come, a segment is there before
//! its window and stays when the window goes: empty, it shows the desktop. Once every segment is
//! taken the rules of the layout decide, and whatever they or the user add gives way again.
//!
//! "Columns" run along the top level of the display: on an upright one they are stacked, and the
//! rows within them are side by side.

use crate::geom::{Point, Rect};
use crate::layout::{self, Hints, Placement, Rules};
use crate::tree::{Kind, Orientation, Tree, WindowId};

/// The column that is wider than the others, if one is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wide {
    None,
    Left,
    Center,
    Right,
}

/// Every choice with its settings.json name and its label in the settings window.
pub const WIDE: &[(Wide, &str, &str)] = &[(Wide::None, "None", "none"), (Wide::Left, "Left", "left"), (Wide::Center, "Center", "center"), (Wide::Right, "Right", "right")];

/// The least and the most there can be of columns, of rows, and of the wide column's share (percent).
pub const LIMITS: [(i32, i32); 3] = [(1, 6), (1, 4), (20, 80)];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segments {
    pub columns: i32,
    /// In every column but the wide one, which stays whole.
    pub rows: i32,
    pub wide: Wide,
    /// What the wide column takes of the width, in percent.
    pub share: i32,
}

impl Segments {
    /// Within `LIMITS`, whatever was asked for.
    pub fn new(columns: i32, rows: i32, wide: Wide, share: i32) -> Self {
        let within = |value: i32, limits: (i32, i32)| value.clamp(limits.0, limits.1);
        Segments { columns: within(columns, LIMITS[0]), rows: within(rows, LIMITS[1]), wide, share: within(share, LIMITS[2]) }
    }

    /// Which column is the wide one: none where there is only one.
    pub fn wide_column(&self) -> Option<usize> {
        let last = self.columns.max(1) as usize - 1;
        let column = match self.wide {
            Wide::None => return None,
            Wide::Left => 0,
            Wide::Center => last / 2,
            Wide::Right => last,
        };
        (last > 0).then_some(column)
    }

    /// The share of the width each column has.
    pub fn shares(&self) -> Vec<f64> {
        let count = self.columns.max(1) as usize;
        let share = self.share as f64 / 100.0;
        (0..count).map(|column| if self.wide_column().is_none() { 1.0 / count as f64 } else if self.wide_column() == Some(column) { share } else { (1.0 - share) / (count - 1) as f64 }).collect()
    }

    fn rows_of(&self, column: usize) -> i32 {
        if self.wide_column() == Some(column) { 1 } else { self.rows.max(1) }
    }

    /// "3 columns, 2 rows, wide center".
    pub fn label(&self) -> String {
        let counted = |count: i32, what: &str| format!("{count} {what}{}", if count == 1 { "" } else { "s" });
        let mut label = counted(self.columns, "column");
        if self.rows > 1 {
            label += &format!(", {}", counted(self.rows, "row"));
        }
        if self.wide_column().is_some() {
            label += &format!(", wide {}", WIDE.iter().find(|wide| wide.0 == self.wide).map_or("", |wide| wide.2));
        }
        label
    }

    /// Splits up a tree that holds nothing: a free place for every segment, each column at its share.
    pub fn lay_out(&self, tree: &mut Tree, min_size: &dyn Fn(WindowId) -> Option<Point>) {
        let root = tree.root;
        let across = if tree.can_resize_in(root, Orientation::Horizontal) { Orientation::Vertical } else { Orientation::Horizontal };
        for column in 0..self.columns.max(1) as usize {
            let rows = self.rows_of(column);
            let place = if rows > 1 { tree.new_node(Kind::split(across)) } else { tree.new_node(Kind::Placeholder) };
            for _ in 0..if rows > 1 { rows } else { 0 } {
                let free = tree.new_node(Kind::Placeholder);
                tree.attach(place, free);
            }
            tree.attach(root, place);
        }
        // Shares are of a length, which a panel has once it is arranged.
        tree.measure(min_size);
        if tree.arrange().is_ok() {
            tree.set_shares(root, &self.shares());
            let _ = tree.arrange();
        }
    }

    /// The segments of a display with this work area, in the order windows are put into them when
    /// each new window is the focused one: what the settings window draws, and what happens.
    pub fn preview(&self, area: Rect) -> Vec<Rect> {
        let hints = Hints::for_display(area, 1.0);
        let mut tree = Tree::new(hints.orientation, area);
        tree.segments = Some(*self);
        self.lay_out(&mut tree, &|_| None);
        let (rules, mut order, mut focused) = (Rules::default(), Vec::new(), None);
        while let (Placement::Fill(free), _) = layout::place(&tree, focused, &hints, &rules, 1) {
            order.push(tree.computed_rect(free));
            let window = tree.new_node(Kind::Window(order.len() as WindowId));
            tree.replace(free, window);
            focused = Some(window);
        }
        order
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect::new(0, 0, 1920, 1080);

    #[test]
    fn segments_are_filled_from_the_middle_and_the_wide_one_first() {
        // Three alike: the middle one, then from the left.
        let even = Segments::new(3, 1, Wide::None, 50).preview(AREA);
        assert_eq!(vec![Rect::new(640, 0, 1280, 1080), Rect::new(0, 0, 640, 1080), Rect::new(1280, 0, 1920, 1080)], even);
        // A wide one comes first wherever it is, and stays whole; the others have their rows, and a
        // window goes below the one before it while there is room there.
        let wide = Segments::new(3, 2, Wide::Right, 50).preview(AREA);
        assert_eq!(Rect::new(960, 0, 1920, 1080), wide[0]);
        assert_eq!(vec![Rect::new(480, 0, 960, 540), Rect::new(480, 540, 960, 1080), Rect::new(0, 0, 480, 540), Rect::new(0, 540, 480, 1080)], wide[1..]);
        assert_eq!("3 columns, 2 rows, wide right", Segments::new(3, 2, Wide::Right, 50).label());
        // One column has nothing to be wider than; on an upright display the columns are stacked.
        assert_eq!((None, "1 column"), (Segments::new(1, 1, Wide::Center, 70).wide_column(), Segments::new(1, 1, Wide::Center, 70).label().as_str()));
        let upright = Segments::new(2, 1, Wide::None, 50).preview(Rect::new(0, 0, 1080, 1920));
        assert_eq!(vec![Rect::new(0, 0, 1080, 960), Rect::new(0, 960, 1080, 1920)], upright);
    }

    /// Whatever is asked for: the segments are all there, inside the display, and none on another.
    #[test]
    fn any_segments_split_up_any_display() {
        crate::prop::check(300, |rng| {
            let segments = Segments::new(rng.range(-2, 9), rng.range(-2, 7), WIDE[rng.below(4)].0, rng.range(0, 100));
            let area = Rect::offset_and_size(rng.range(-3000, 3000), rng.range(-2000, 2000), rng.range(800, 5120), rng.range(600, 2880));
            let places = segments.preview(area);
            let wide = segments.wide_column().is_some() as i32;
            assert_eq!((segments.columns - wide) * segments.rows + wide, places.len() as i32, "{segments:?}");
            assert!((segments.shares().iter().sum::<f64>() - 1.0).abs() < 1e-9);
            for (i, a) in places.iter().enumerate() {
                assert!(a.width() > 0 && a.height() > 0 && a.left >= area.left - 1 && a.top >= area.top - 1 && a.right <= area.right + 1 && a.bottom <= area.bottom + 1, "{a:?} in {area:?}");
                assert!(places[i + 1..].iter().all(|b| a.left.max(b.left) >= a.right.min(b.right) - 1 || a.top.max(b.top) >= a.bottom.min(b.bottom) - 1), "{places:?}");
            }
        });
    }
}
