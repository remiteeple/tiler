//! Segments: a display split up into fixed places, columns and the rows within them, which windows
//! are then put into. Unlike the tiles a layout makes as windows come, a segment is there before
//! its window and stays when the window goes: empty, it shows the desktop. Once every segment is
//! taken the rules of the layout decide, and whatever they or the user add gives way again.
//!
//! "Columns" run along the top level of the display: on an upright one they are stacked, and the
//! rows within them are side by side.

use crate::geom::{Point, Rect};
use crate::layout::{self, Hints, Placement, Rules};
use crate::tree::{Kind, NodeId, Orientation, Tree, WindowId};

/// The most columns there can be, and the most rows in one of them.
pub const MOST_COLUMNS: usize = 6;
pub const MOST_ROWS: usize = 4;
/// Shares that are set by hand are parts of this, and no column and no row has less of it than these.
const WHOLE: i64 = 1000;
const LEAST: (i64, i64) = (50, 100);

/// The column of a grid that is wider than the others, if one is (see `Segments::grid`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wide {
    None,
    Left,
    Center,
    Right,
}

/// Every choice with the name it has where a settings.json describes a grid.
pub const WIDE: &[(Wide, &str)] = &[(Wide::None, "None"), (Wide::Left, "Left"), (Wide::Center, "Center"), (Wide::Right, "Right")];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Column {
    /// Its share of the display, as a weight among the columns.
    pub width: u16,
    rows: [u16; MOST_ROWS],
    count: u8,
}

impl Column {
    /// The shares its places have of it, as weights among them: one at least.
    pub fn rows(&self) -> &[u16] {
        &self.rows[..self.count as usize]
    }
}

/// A way to split a display up: columns of any widths, each with rows of any heights. (Of a fixed
/// size, so that a tree can carry one and be copied for every preview at no cost.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segments {
    columns: [Column; MOST_COLUMNS],
    count: u8,
}

/// One of the places a display is split up into: which, and where on the display.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub column: usize,
    pub row: usize,
    pub rect: Rect,
}

/// The same shares as parts of `WHOLE`, none of them less than `least`.
fn thousandths(weights: &mut [i64], least: i64) {
    let (total, count, mut left) = (weights.iter().sum::<i64>().max(1), weights.len(), WHOLE);
    for (i, weight) in weights.iter_mut().enumerate() {
        let after = least * (count - 1 - i) as i64;
        *weight = if i + 1 == count { left } else { ((*weight * WHOLE + total / 2) / total).clamp(least, left - after) };
        left -= *weight;
    }
}

/// What `at` gains its neighbour gives: the next one, or for the last the one before.
fn shift(weights: &mut [i64], at: usize, by: i64, least: i64) {
    let other = if at + 1 < weights.len() { at + 1 } else if at > 0 && at < weights.len() { at - 1 } else { return };
    let by = by.clamp((least - weights[at]).min(0), (weights[other] - least).max(0));
    weights[at] += by;
    weights[other] -= by;
}

impl Segments {
    /// Columns as (width, heights of its rows), all weights. Whatever is given, what comes of it is
    /// at least one place, and no more columns and rows than there can be.
    pub fn of(columns: &[(i64, Vec<i64>)]) -> Segments {
        let weight = |weight: i64| weight.clamp(1, 10 * WHOLE) as u16;
        let mut made = Segments { columns: [Column { width: 0, rows: [0; MOST_ROWS], count: 0 }; MOST_COLUMNS], count: 0 };
        for (width, rows) in columns.iter().take(MOST_COLUMNS) {
            let column = &mut made.columns[made.count as usize];
            column.width = weight(*width);
            for (row, height) in rows.iter().take(MOST_ROWS).enumerate() {
                (column.rows[row], column.count) = (weight(*height), row as u8 + 1);
            }
            if column.count == 0 {
                (column.rows[0], column.count) = (1, 1);
            }
            made.count += 1;
        }
        if made.count == 0 { Segments::of(&[(1, vec![1])]) } else { made }
    }

    /// Columns that are alike, with rows that are alike. One column can be wider, with this share
    /// of the width in percent: that one stays whole.
    pub fn grid(columns: i32, rows: i32, wide: Wide, share: i32) -> Segments {
        let (columns, rows, share) = (columns.clamp(1, MOST_COLUMNS as i32) as usize, rows.clamp(1, MOST_ROWS as i32) as usize, share.clamp(20, 80) as i64);
        let wide = match wide {
            Wide::None => None,
            Wide::Left => Some(0),
            Wide::Center => Some((columns - 1) / 2),
            Wide::Right => Some(columns - 1),
        };
        let others = columns as i64 - 1;
        let column = |column: usize| match wide.filter(|_| others > 0) {
            Some(wide) if wide == column => (share * others, vec![1]),
            Some(_) => (100 - share, vec![1; rows]),
            None => (1, vec![1; rows]),
        };
        Segments::of(&(0..columns).map(column).collect::<Vec<_>>())
    }

    pub fn columns(&self) -> &[Column] {
        &self.columns[..self.count as usize]
    }

    fn parts(&self) -> Vec<(i64, Vec<i64>)> {
        self.columns().iter().map(|column| (column.width as i64, column.rows().iter().map(|&row| row as i64).collect())).collect()
    }

    /// Changes the columns and rows. `fine`: the shares are put in thousandths first, for a change
    /// that is to be finer than they are.
    fn edit(&mut self, fine: bool, change: impl FnOnce(&mut Vec<(i64, Vec<i64>)>)) {
        let mut parts = self.parts();
        if fine {
            let mut widths: Vec<i64> = parts.iter().map(|part| part.0).collect();
            thousandths(&mut widths, LEAST.0);
            for (part, width) in parts.iter_mut().zip(widths) {
                part.0 = width;
                thousandths(&mut part.1, LEAST.1);
            }
        }
        change(&mut parts);
        *self = Segments::of(&parts);
    }

    /// The share of the display a column has, or the share of its column a row has, in percent.
    pub fn share(&self, column: usize, row: Option<usize>) -> i32 {
        let of = |weights: Vec<i64>, at: usize| weights.get(at).map_or(0, |&weight| ((weight * 100) as f64 / weights.iter().sum::<i64>().max(1) as f64).round() as i32);
        let parts = self.parts();
        match row {
            None => of(parts.iter().map(|part| part.0).collect(), column),
            Some(row) => parts.get(column).map_or(0, |part| of(part.1.clone(), row)),
        }
    }

    /// Puts the line after `column` (or after `row` of it) at `at` of the two it runs between,
    /// from 0 to 1, to the nearest hundredth of the whole.
    pub fn divide(&mut self, column: usize, row: Option<usize>, at: f64) {
        let split = |first: i64, second: i64, least: i64| {
            let (both, least) = (first + second, least.min((first + second) / 2));
            let first = ((at * both as f64 / 10.0).round() as i64 * 10).clamp(least, both - least);
            (first, both - first)
        };
        self.edit(true, |parts| match row {
            None if column + 1 < parts.len() => (parts[column].0, parts[column + 1].0) = split(parts[column].0, parts[column + 1].0, LEAST.0),
            Some(row) if column < parts.len() && row + 1 < parts[column].1.len() => {
                let rows = &mut parts[column].1;
                (rows[row], rows[row + 1]) = split(rows[row], rows[row + 1], LEAST.1);
            }
            _ => {}
        });
    }

    /// Makes a column wider, or a row of it higher, by so many thousandths (narrower and lower by
    /// less than none), which its neighbour gives or takes.
    pub fn nudge(&mut self, column: usize, row: Option<usize>, by: i64) {
        self.edit(true, |parts| match row {
            None => {
                let mut widths: Vec<i64> = parts.iter().map(|part| part.0).collect();
                shift(&mut widths, column, by, LEAST.0);
                parts.iter_mut().zip(widths).for_each(|(part, width)| part.0 = width);
            }
            Some(row) => {
                if let Some(part) = parts.get_mut(column).filter(|part| row < part.1.len()) {
                    shift(&mut part.1, row, by, LEAST.1);
                }
            }
        });
    }

    /// Halves a column and puts a new one, whole, after it. False where there is no room for one.
    pub fn add_column(&mut self, after: usize) -> bool {
        let before = self.count;
        self.edit(true, |parts| {
            if let Some(half) = parts.get(after).map(|part| part.0 / 2).filter(|&half| half >= LEAST.0 && parts.len() < MOST_COLUMNS) {
                parts[after].0 -= half;
                parts.insert(after + 1, (half, vec![1]));
            }
        });
        self.count != before
    }

    /// Halves a place and puts a new one after it in its column. False where there is no room for one.
    pub fn add_row(&mut self, column: usize, after: usize) -> bool {
        let before = *self;
        self.edit(true, |parts| {
            let Some(rows) = parts.get_mut(column).map(|part| &mut part.1) else { return };
            if let Some(half) = rows.get(after).map(|row| row / 2).filter(|&half| half >= LEAST.1 && rows.len() < MOST_ROWS) {
                rows[after] -= half;
                rows.insert(after + 1, half);
            }
        });
        self.columns().get(column).map(|c| c.count) != before.columns().get(column).map(|c| c.count)
    }

    /// Takes a place away: the one before it gets its room (the one after, for the first). The
    /// last place of a column takes the column with it. False for the last place there is.
    pub fn remove(&mut self, column: usize, row: usize) -> bool {
        let before = *self;
        self.edit(false, |parts| {
            let rows = parts.get(column).map_or(0, |part| part.1.len());
            if rows > 1 && row < rows {
                let gone = parts[column].1.remove(row);
                parts[column].1[row.saturating_sub(1)] += gone;
            } else if rows == 1 && parts.len() > 1 {
                let gone = parts.remove(column).0;
                parts[column.saturating_sub(1)].0 += gone;
            }
        });
        *self != before
    }

    /// Two places trade places: within a column the two rows, otherwise their columns as they are.
    pub fn trade(&mut self, a: (usize, usize), b: (usize, usize)) {
        self.edit(false, |parts| {
            if a.0 != b.0 && a.0.max(b.0) < parts.len() {
                parts.swap(a.0, b.0);
            } else if let Some(rows) = parts.get_mut(a.0).map(|part| &mut part.1).filter(|rows| a.0 == b.0 && a.1.max(b.1) < rows.len()) {
                rows.swap(a.1, b.1);
            }
        });
    }

    /// Every column as wide as the others, and every row as high as the others of its column.
    pub fn even(&mut self) {
        self.edit(false, |parts| parts.iter_mut().for_each(|part| *part = (1, vec![1; part.1.len()])));
    }

    /// "3 columns, 2 rows, wide center": what it is, as briefly as that can be said.
    pub fn label(&self) -> String {
        let counted = |count: usize, what: &str| format!("{count} {what}{}", if count == 1 { "" } else { "s" });
        let columns = self.columns();
        let widest = columns.iter().map(|column| column.width).max().unwrap_or(0);
        // One column that is wider than every other.
        let wide = columns.iter().position(|column| column.width == widest).filter(|_| columns.iter().filter(|column| column.width == widest).count() == 1 && columns.len() > 1);
        let mut rows = columns.iter().enumerate().filter(|(at, column)| Some(*at) != wide || column.count > 1).map(|(_, column)| column.count as usize);
        let (first, places) = (rows.next().unwrap_or(1), columns.iter().map(|column| column.count as usize).sum());
        let mut label = counted(columns.len(), "column");
        if !rows.all(|count| count == first) {
            label += &format!(", {}", counted(places, "place"));
        } else if first > 1 {
            label += &format!(", {}", counted(first, "row"));
        }
        if let Some(wide) = wide {
            label += [", wide left", ", wide center", ", wide right"][if wide == 0 { 0 } else if wide + 1 == columns.len() { 2 } else { 1 }];
        }
        label
    }

    /// Splits up a tree that holds nothing: a free place for every segment, each at its share.
    pub fn lay_out(&self, tree: &mut Tree, min_size: &dyn Fn(WindowId) -> Option<Point>) {
        let root = tree.root;
        let across = if tree.can_resize_in(root, Orientation::Horizontal) { Orientation::Vertical } else { Orientation::Horizontal };
        for column in self.columns() {
            let place = if column.count > 1 { tree.new_node(Kind::split(across)) } else { tree.new_node(Kind::Placeholder) };
            for _ in 0..if column.count > 1 { column.count } else { 0 } {
                let free = tree.new_node(Kind::Placeholder);
                tree.attach(place, free);
            }
            tree.attach(root, place);
        }
        // Shares are of a length, which a panel has once it is arranged.
        let shares = |weights: Vec<f64>| weights.iter().map(|weight| weight / weights.iter().sum::<f64>().max(1.0)).collect::<Vec<f64>>();
        tree.measure(min_size);
        if tree.arrange().is_ok() {
            tree.set_shares(root, &shares(self.columns().iter().map(|column| column.width as f64).collect()));
            for (column, panel) in self.columns().iter().zip(tree.children(root).to_vec()) {
                if column.count > 1 && tree.arrange().is_ok() {
                    tree.set_shares(panel, &shares(column.rows().iter().map(|&row| row as f64).collect()));
                }
            }
            let _ = tree.arrange();
        }
    }

    /// The places of a display with this work area, in the order windows are put into them when
    /// each new window is the focused one: what the settings window draws, and what happens.
    pub fn preview(&self, area: Rect) -> Vec<Place> {
        let hints = Hints::for_display(area, 1.0);
        let mut tree = Tree::new(hints.orientation, area);
        tree.segments = Some(*self);
        self.lay_out(&mut tree, &|_| None);
        // Which place each free slot is, before windows take them.
        let mut which: Vec<(NodeId, usize, usize)> = Vec::new();
        for (column, &node) in tree.children(tree.root).iter().enumerate() {
            match tree.children(node) {
                [] => which.push((node, column, 0)),
                rows => which.extend(rows.iter().enumerate().map(|(row, &slot)| (slot, column, row))),
            }
        }
        let (rules, mut order, mut focused) = (Rules::default(), Vec::new(), None);
        while let (Placement::Fill(free), _) = layout::place(&tree, focused, &hints, &rules, 1) {
            let Some(&(_, column, row)) = which.iter().find(|place| place.0 == free) else { break };
            order.push(Place { column, row, rect: tree.computed_rect(free) });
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

    fn rects(segments: Segments, area: Rect) -> Vec<Rect> {
        segments.preview(area).into_iter().map(|place| place.rect).collect()
    }

    #[test]
    fn segments_are_filled_largest_first_and_from_the_middle() {
        // Three alike: the middle one, then from the left.
        assert_eq!(vec![Rect::new(640, 0, 1280, 1080), Rect::new(0, 0, 640, 1080), Rect::new(1280, 0, 1920, 1080)], rects(Segments::grid(3, 1, Wide::None, 50), AREA));
        // A wide one comes first wherever it is, and stays whole; the others have their rows, and a
        // window goes below the one before it while there is room there.
        let wide = Segments::grid(3, 2, Wide::Right, 50);
        let places = wide.preview(AREA);
        assert_eq!((2, 0, Rect::new(960, 0, 1920, 1080)), (places[0].column, places[0].row, places[0].rect));
        assert_eq!(vec![Rect::new(480, 0, 960, 540), Rect::new(480, 540, 960, 1080), Rect::new(0, 0, 480, 540), Rect::new(0, 540, 480, 1080)], rects(wide, AREA)[1..]);
        assert_eq!("3 columns, 2 rows, wide right", wide.label());
        // One column has nothing to be wider than; on an upright display the columns are stacked.
        assert_eq!("1 column", Segments::grid(1, 1, Wide::Center, 70).label());
        assert_eq!(vec![Rect::new(0, 0, 1080, 960), Rect::new(0, 960, 1080, 1920)], rects(Segments::grid(2, 1, Wide::None, 50), Rect::new(0, 0, 1080, 1920)));
    }

    #[test]
    fn places_are_shaped_one_by_one() {
        let mut segments = Segments::grid(2, 1, Wide::None, 50);
        // The line between two columns is put where it is dragged to, to the hundredth; a column
        // keeps a twentieth of the display at least.
        segments.divide(0, None, 0.304);
        assert_eq!((30, 70, "2 columns, wide right"), (segments.share(0, None), segments.share(1, None), segments.label().as_str()));
        segments.divide(0, None, 7.0);
        assert_eq!((95, 5), (segments.share(0, None), segments.share(1, None)));
        segments.even();
        // A row below the second column's place, which is then made higher: its neighbour gives.
        assert!(segments.add_row(1, 0) && !segments.add_row(7, 0));
        segments.nudge(1, Some(1), 100);
        assert_eq!((40, 60, "2 columns, 3 places"), (segments.share(1, Some(0)), segments.share(1, Some(1)), segments.label().as_str()));
        // (The largest place takes the first window, then the next largest.)
        assert_eq!(vec![Rect::new(0, 0, 960, 1080), Rect::new(960, 432, 1920, 1080), Rect::new(960, 0, 1920, 432)], rects(segments, AREA));
        // A column beside the first; the columns of two places trade places as they are.
        assert!(segments.add_column(0));
        assert_eq!([25, 25, 50], [0, 1, 2].map(|column| segments.share(column, None)));
        segments.trade((0, 0), (2, 1));
        assert_eq!(([50, 25, 25], 2), ([0, 1, 2].map(|column| segments.share(column, None)), segments.columns()[0].rows().len()));
        // Taken away, a place leaves its room to the one beside it; the last one stays.
        assert!(segments.remove(0, 0) && segments.remove(0, 0));
        assert_eq!((2, [75, 25]), (segments.columns().len(), [0, 1].map(|column| segments.share(column, None))));
        assert!(segments.remove(1, 0) && !segments.remove(0, 0) && segments == Segments::of(&[(1000, vec![1])]));
    }

    /// Whatever is made of them, by hand or in a file: the places are all there, inside the
    /// display, and none on another.
    #[test]
    fn any_segments_split_up_any_display() {
        crate::prop::check(300, |rng| {
            let mut segments = Segments::grid(rng.range(-2, 9), rng.range(-2, 7), WIDE[rng.below(4)].0, rng.range(0, 100));
            if rng.flip() {
                segments = Segments::of(&(0..rng.below(9)).map(|_| (rng.range(-5, 3000) as i64, (0..rng.below(7)).map(|_| rng.range(-5, 3000) as i64).collect())).collect::<Vec<_>>());
            }
            for _ in 0..rng.below(12) {
                let (column, row, by) = (rng.below(7), rng.below(5), rng.range(-1500, 1500));
                match rng.below(7) {
                    0 => segments.divide(column, rng.flip().then_some(row), by as f64 / 1000.0),
                    1 => segments.nudge(column, rng.flip().then_some(row), by as i64),
                    2 => _ = segments.add_column(column),
                    3 => _ = segments.add_row(column, row),
                    4 => _ = segments.remove(column, row),
                    5 => segments.trade((column, row), (rng.below(7), rng.below(5))),
                    _ => segments.even(),
                }
            }
            let area = Rect::offset_and_size(rng.range(-3000, 3000), rng.range(-2000, 2000), rng.range(800, 5120), rng.range(600, 2880));
            let places = segments.preview(area);
            let count: usize = segments.columns().iter().map(|column| column.rows().len()).sum();
            assert!((1..=MOST_COLUMNS).contains(&segments.columns().len()) && count == places.len(), "{segments:?}");
            let whole: i32 = (0..segments.columns().len()).map(|column| segments.share(column, None)).sum();
            assert!((97..=103).contains(&whole), "the columns make up {whole}% of {segments:?}");
            for (i, a) in places.iter().map(|place| place.rect).enumerate() {
                assert!(a.width() > 0 && a.height() > 0 && a.left >= area.left - 1 && a.top >= area.top - 1 && a.right <= area.right + 1 && a.bottom <= area.bottom + 1, "{a:?} in {area:?}");
                assert!(places[i + 1..].iter().all(|b| a.left.max(b.rect.left) >= a.right.min(b.rect.right) - 1 || a.top.max(b.rect.top) >= a.bottom.min(b.rect.bottom) - 1), "{places:?}");
            }
        });
    }
}
