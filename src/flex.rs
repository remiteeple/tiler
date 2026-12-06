//! One-dimensional constraint solver.

const EPSILON: f64 = 1e-7;

fn eq(x: f64, y: f64) -> bool {
    (x - y).abs() < EPSILON
}
fn lt(x: f64, y: f64) -> bool {
    y - x > EPSILON
}
fn gt(x: f64, y: f64) -> bool {
    x - y > EPSILON
}
fn lte(x: f64, y: f64) -> bool {
    lt(x, y) || eq(x, y)
}
fn gte(x: f64, y: f64) -> bool {
    gt(x, y) || eq(x, y)
}
// f64::clamp panics when min > max; this never does.
fn clamp(v: f64, min: f64, max: f64) -> f64 {
    v.max(min).min(max)
}

/// UnsatisfiableFlexConstraintsException.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unsatisfiable;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlexItem {
    pub width: f64,
    pub min: f64,
    pub max: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grow {
    Both,
    TowardsStart,
    TowardsEnd,
}

#[derive(Clone, Debug)]
pub struct Flex {
    container: f64,
    items: Vec<FlexItem>,
}

impl Default for Flex {
    fn default() -> Self {
        Self { container: 1.0, items: Vec::new() }
    }
}

impl Flex {
    pub fn container_width(&self) -> f64 {
        self.container
    }
    pub fn used_width(&self) -> f64 {
        self.items.iter().map(|x| x.width).sum()
    }
    pub fn min_width(&self) -> f64 {
        self.items.iter().map(|x| x.min).sum()
    }
    pub fn unused_width(&self) -> f64 {
        self.container - self.used_width()
    }
    pub fn items(&self) -> &[FlexItem] {
        &self.items
    }

    fn transaction(&mut self, f: impl FnOnce(&mut Self) -> Result<(), Unsatisfiable>) -> Result<(), Unsatisfiable> {
        let saved = self.items.clone();
        let result = f(self);
        if result.is_err() {
            self.items = saved;
        }
        result
    }

    pub fn insert_item(&mut self, index: usize, min: f64, max: f64) -> Result<(), Unsatisfiable> {
        self.transaction(|s| {
            if gt(min, s.container - s.min_width()) {
                return Err(Unsatisfiable);
            }
            let width = s.allocate(min, max)?;
            s.items.insert(index, FlexItem { width, min, max });
            Ok(())
        })
    }

    /// Inserts an uninitialised (0, 0, 0) item; cannot fail.
    pub fn insert_empty(&mut self, index: usize) {
        self.items.insert(index, FlexItem { width: 0.0, min: 0.0, max: 0.0 });
    }

    pub fn remove_item(&mut self, index: usize) {
        let item = self.items.remove(index);
        self.apply_deltas(item.width, None);
    }

    pub fn update_all_constraints(&mut self, new: &[(f64, f64)]) -> Result<(), Unsatisfiable> {
        debug_assert_eq!(new.len(), self.items.len());
        self.transaction(|s| {
            for (item, &(min, max)) in s.items.iter_mut().zip(new) {
                item.min = min;
                item.max = max;
                if gt(min, s.container) {
                    return Err(Unsatisfiable);
                }
            }
            for index in 0..s.items.len() {
                let c = s.items[index];
                let closest = clamp(c.width, c.min, c.max);
                if !eq(c.width, closest) {
                    s.resize_item_unsafe(index, closest, Grow::Both, false)?;
                }
            }
            // Exactly within limits: a hair under its least is clamped by the next layout, and a tile
            // that ends on half a pixel would round the other way then than now.
            for item in &mut s.items {
                item.width = clamp(item.width, item.min, item.max);
            }
            Ok(())
        })
    }

    pub fn resize_item(&mut self, index: usize, width: f64, direction: Grow, uniformly: bool) -> Result<(), Unsatisfiable> {
        self.transaction(|s| s.resize_item_unsafe(index, width, direction, uniformly))
    }

    fn resize_item_unsafe(&mut self, index: usize, width: f64, direction: Grow, uniformly: bool) -> Result<(), Unsatisfiable> {
        let mut c = self.items[index];
        if lt(width, c.min) || gt(width, c.max) {
            return Err(Unsatisfiable);
        }
        let delta = width - c.width;
        let mut mask = self.create_resize_mask(index, direction, uniformly);
        if !mask.iter().any(|&x| x) {
            return Err(Unsatisfiable);
        }
        let allocation = self.unused_width() - delta;
        if gt(delta, 0.0) {
            let leftover = self.apply_deltas(allocation, Some(&mask));
            // Try to minimize the leftover using the set of items
            mask.fill(false);
            mask[index] = true;
            let leftover = self.apply_deltas(leftover, Some(&mask));
            if gt(leftover.abs(), 0.0) {
                return Err(Unsatisfiable);
            }
        } else {
            self.apply_deltas(allocation, Some(&mask));
        }
        c.width = width;
        self.items[index] = c;
        Ok(())
    }

    pub fn set_container_width(&mut self, new_width: f64) -> Result<(), Unsatisfiable> {
        if lt(new_width, 1.0) || lt(new_width, self.min_width()) {
            return Err(Unsatisfiable);
        }
        let scale = new_width / self.container;
        for x in &mut self.items {
            x.width = clamp(x.width * scale, x.min, x.max);
        }
        self.container = new_width;
        // Items held at their minimum leave the others too wide for a smaller
        // container, and the last children would be laid out past its edge. Take the excess back.
        let excess = self.unused_width();
        if lt(excess, 0.0) {
            self.apply_deltas(excess, None);
        }
        Ok(())
    }

    /// `true` entries are excluded from the redistribution.
    fn create_resize_mask(&self, index: usize, direction: Grow, uniformly: bool) -> Vec<bool> {
        let n = self.items.len();
        let mut mask = vec![false; n];
        if uniformly {
            mask[index] = true;
            match direction {
                Grow::TowardsEnd => mask[..index].fill(true),
                Grow::TowardsStart => mask[index + 1..].fill(true),
                Grow::Both => {}
            }
        } else {
            match direction {
                Grow::TowardsEnd if index + 1 < n => {
                    mask.fill(true);
                    mask[index + 1] = false;
                }
                Grow::TowardsStart if index > 0 => {
                    mask.fill(true);
                    mask[index - 1] = false;
                }
                Grow::Both => mask[index] = true,
                _ => {}
            }
        }
        mask
    }

    pub fn move_item(&mut self, from: usize, to: usize) {
        let item = self.items.remove(from);
        self.items.insert(to, item);
    }

    fn allocate(&mut self, min: f64, max: f64) -> Result<f64, Unsatisfiable> {
        let optimal = (self.container - self.min_width()).min(self.container / (self.items.len() + 1) as f64);
        let auto = clamp(optimal.max(self.unused_width()), min, max);
        if gt(auto, self.unused_width()) {
            let unavailable = self.apply_deltas(self.unused_width() - auto, None);
            if gt(unavailable, 0.0) {
                return Err(Unsatisfiable);
            }
        }
        Ok(auto)
    }

    fn apply_deltas(&mut self, total_delta: f64, mask: Option<&[bool]>) -> f64 {
        if lte(total_delta.abs(), 0.0) {
            return 0.0;
        }
        let c = self.container;
        let grow = gte(total_delta, 0.0);
        // Values and boundaries as fractions of the container width
        let mut cons: Vec<(f64, f64)> = self
            .items
            .iter()
            .map(|x| (x.width / c, if grow { x.max.min(c) } else { x.min } / c))
            .collect();
        let no_mask = vec![false; cons.len()];
        let required = calculate_deltas(&mut cons, total_delta / c, mask.unwrap_or(&no_mask));
        // The widths only: a maximum cut down to this container would hold the item back in a wider one.
        for (item, (value, _)) in self.items.iter_mut().zip(cons) {
            item.width = value * c;
        }
        required
    }
}

fn calculate_deltas(cons: &mut [(f64, f64)], total_delta: f64, done: &[bool]) -> f64 {
    // How much available space we actually have as a fraction of the container width
    let available: f64 = cons.iter().zip(done).map(|(x, &d)| if d { 0.0 } else { x.1 - x.0 }).sum();
    if eq(available, 0.0) {
        return -total_delta;
    }
    let factor = (total_delta / available).min(1.0);
    for (x, &d) in cons.iter_mut().zip(done) {
        if !d {
            x.0 += factor * (x.1 - x.0);
        }
    }
    (available - total_delta).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(expected: f64, actual: f64) {
        assert!((expected - actual).abs() <= 0.1, "expected {expected}, got {actual}");
    }

    /// Container of 100 holding [90..10000, 0..20, 0..20].
    fn overfull() -> Flex {
        let mut f = Flex::default();
        f.set_container_width(100.0).unwrap();
        f.insert_item(0, 0.0, 20.0).unwrap();
        f.insert_item(0, 0.0, 20.0).unwrap();
        f.insert_item(0, 90.0, 10000.0).unwrap();
        f
    }

    fn two(a: (f64, f64), b: (f64, f64)) -> Flex {
        let mut f = Flex::default();
        f.set_container_width(100.0).unwrap();
        f.insert_item(0, a.0, a.1).unwrap();
        f.insert_item(0, b.0, b.1).unwrap();
        f
    }

    /// Whatever is done to a solver, every item stays within its limits and together they never take
    /// more than the container has; what fails changes nothing; and only the operations that are
    /// given limits change limits.
    #[test]
    fn any_sequence_of_operations_keeps_the_items_within_their_limits() {
        crate::prop::check(3000, |rng| {
            let mut f = Flex::default();
            f.set_container_width(rng.range(100, 4000) as f64).unwrap();
            for step in 0..30 {
                let (before, n) = (f.items.clone(), f.items.len());
                let mut limits: Vec<(f64, f64)> = before.iter().map(|item| (item.min, item.max)).collect();
                let result = match rng.below(6) {
                    0 | 1 => {
                        let (index, min) = (rng.below(n + 1), rng.range(0, 400) as f64);
                        let max = min + rng.range(1, 40000) as f64;
                        limits.insert(index, (min, max));
                        f.insert_item(index, min, max)
                    }
                    2 if n > 0 => {
                        let index = rng.below(n);
                        limits.remove(index);
                        f.remove_item(index);
                        Ok(())
                    }
                    3 if n > 0 => {
                        let index = rng.below(n);
                        let item = f.items[index];
                        let width = item.min + rng.range(0, 1000) as f64 / 1000.0 * (item.max.min(f.container) - item.min);
                        let direction = [Grow::Both, Grow::TowardsStart, Grow::TowardsEnd][rng.below(3)];
                        f.resize_item(index, width, direction, rng.flip())
                    }
                    4 => f.set_container_width(rng.range(1, 4000) as f64),
                    5 if n > 0 => {
                        limits = limits.iter().map(|&(_, max)| ((rng.range(0, 400) as f64).min(max), max)).collect();
                        f.update_all_constraints(&limits)
                    }
                    _ => Ok(()),
                };
                if result.is_err() {
                    assert_eq!(before, f.items, "step {step} failed and changed something");
                    continue;
                }
                assert!(lte(f.used_width(), f.container), "step {step}: {} used of {}", f.used_width(), f.container);
                for (item, limit) in f.items.iter().zip(limits) {
                    assert!(gte(item.width, item.min) && lte(item.width, item.max), "step {step}: {item:?} is outside its limits");
                    assert!(eq(item.min, limit.0) && eq(item.max, limit.1), "step {step}: the limits {limit:?} became {item:?}");
                }
            }
        });
    }

    #[test]
    fn creation_and_empty_resize() {
        let mut f = Flex::default();
        assert_eq!(f.container_width(), 1.0);
        near(0.0, f.min_width());
        near(0.0, f.used_width());
        f.set_container_width(100.0).unwrap();
        assert_eq!(f.container_width(), 100.0);
        near(0.0, f.used_width());
    }

    #[test]
    fn expand_then_add() {
        let mut f = Flex::default();
        f.set_container_width(100.0).unwrap();
        f.insert_item(0, 0.0, 100.0).unwrap();
        near(0.0, f.min_width());
        near(100.0, f.used_width());
    }

    #[test]
    fn add_before_expand() {
        let mut f = Flex::default();
        f.insert_item(0, 0.0, 100.0).unwrap();
        f.insert_item(0, 0.0, 100.0).unwrap();
        f.set_container_width(100.0).unwrap();
        near(50.0, f.items()[0].width);
        near(50.0, f.items()[1].width);
        near(0.0, f.min_width());
        near(100.0, f.used_width());
    }

    #[test]
    fn two_equal_items() {
        let f = two((0.0, 100.0), (50.0, 100.0));
        near(50.0, f.min_width());
        near(100.0, f.used_width());
        near(50.0, f.items()[0].width);
        near(50.0, f.items()[1].width);
    }

    #[test]
    fn shrink_to_fit() {
        let mut f = two((0.0, 100.0), (0.0, 100.0));
        f.insert_item(0, 0.0, 100.0).unwrap();
        near(100.0, f.used_width());
        for i in 0..3 {
            near(33.3, f.items()[i].width);
        }
    }

    #[test]
    fn underfull() {
        let mut f = two((0.0, 20.0), (0.0, 20.0));
        f.insert_item(0, 0.0, 20.0).unwrap();
        near(60.0, f.used_width());
        for i in 0..3 {
            near(20.0, f.items()[i].width);
        }
    }

    #[test]
    fn underfull_then_overfull() {
        let f = overfull();
        near(90.0, f.min_width());
        near(100.0, f.used_width());
        near(90.0, f.items()[0].width);
        near(5.0, f.items()[1].width);
        near(5.0, f.items()[2].width);
    }

    #[test]
    fn grow_item_underfull() {
        let mut f = Flex::default();
        f.set_container_width(25.0).unwrap();
        f.insert_item(0, 0.0, 20.0).unwrap();
        f.insert_item(0, 0.0, 20.0).unwrap();
        f.resize_item(0, 15.0, Grow::Both, false).unwrap();
        near(15.0, f.items()[0].width);
        near(10.0, f.items()[1].width);
    }

    #[test]
    fn grow_and_shrink_item() {
        let mut f = two((0.0, 100.0), (0.0, 100.0));
        f.resize_item(0, 75.0, Grow::Both, false).unwrap();
        near(75.0, f.items()[0].width);
        near(25.0, f.items()[1].width);

        let mut f = two((0.0, 100.0), (0.0, 100.0));
        f.resize_item(0, 25.0, Grow::Both, false).unwrap();
        near(25.0, f.items()[0].width);
        near(75.0, f.items()[1].width);
    }

    #[test]
    fn add_third_balanced_then_remove() {
        let mut f = two((40.0, 100.0), (10.0, 100.0));
        near(50.0, f.items()[0].width);
        near(50.0, f.items()[1].width);
        f.insert_item(0, 10.0, 100.0).unwrap();
        near(33.3, f.items()[0].width);
        near(23.3, f.items()[1].width);
        near(43.3, f.items()[2].width);
        f.remove_item(2);
        near(53.4, f.items()[0].width);
        near(46.5, f.items()[1].width);
    }

    #[test]
    fn add_third_unbalanced() {
        let mut f = two((40.0, 100.0), (10.0, 100.0));
        f.resize_item(1, 60.0, Grow::Both, false).unwrap();
        near(40.0, f.items()[0].width);
        near(60.0, f.items()[1].width);
        f.insert_item(0, 10.0, 100.0).unwrap();
        near(33.3, f.items()[0].width);
        near(20.0, f.items()[1].width);
        near(46.6, f.items()[2].width);

        let mut f = two((40.0, 100.0), (10.0, 100.0));
        f.resize_item(0, 60.0, Grow::Both, false).unwrap();
        near(60.0, f.items()[0].width);
        near(40.0, f.items()[1].width);
        f.insert_item(0, 10.0, 100.0).unwrap();
        near(33.3, f.items()[0].width);
        near(26.6, f.items()[1].width);
        near(40.0, f.items()[2].width);
    }
}
