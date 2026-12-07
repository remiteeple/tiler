//! Integer and floating-point rectangles.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self { left, top, right, bottom }
    }
    pub const fn offset_and_size(left: i32, top: i32, width: i32, height: i32) -> Self {
        Self::new(left, top, left + width, top + height)
    }
    pub const fn width(&self) -> i32 {
        self.right - self.left
    }
    pub const fn height(&self) -> i32 {
        self.bottom - self.top
    }
    pub const fn size(&self) -> Point {
        Point::new(self.width(), self.height())
    }
    pub const fn center(&self) -> Point {
        Point::new((self.left + self.right) / 2, (self.top + self.bottom) / 2)
    }
    /// Inclusive on all four edges.
    pub const fn contains(&self, pt: Point) -> bool {
        self.left <= pt.x && pt.x <= self.right && self.top <= pt.y && pt.y <= self.bottom
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RectF {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl RectF {
    pub const fn new(left: f64, top: f64, right: f64, bottom: f64) -> Self {
        Self { left, top, right, bottom }
    }
    pub fn offset_and_size(left: f64, top: f64, width: f64, height: f64) -> Self {
        Self::new(left, top, left + width, top + height)
    }
    pub fn uniform(v: f64) -> Self {
        Self::new(v, v, v, v)
    }
    pub fn width(&self) -> f64 {
        (self.right - self.left).abs()
    }
    pub fn height(&self) -> f64 {
        (self.bottom - self.top).abs()
    }
    /// Shrinks by per-edge amounts.
    pub fn pad(&self, p: RectF) -> Self {
        Self::new(self.left + p.left, self.top + p.top, self.right - p.right, self.bottom - p.bottom)
    }
    /// Rounds down, as the C# `(int)` casts did for the main display. Cut toward zero instead, a rect
    /// across zero (on a display left of or above the main one) would lose a pixel at each edge.
    pub fn to_rect(self) -> Rect {
        Rect::new(self.left.floor() as i32, self.top.floor() as i32, self.right.floor() as i32, self.bottom.floor() as i32)
    }
}

impl From<Rect> for RectF {
    fn from(r: Rect) -> Self {
        Self::new(r.left as f64, r.top as f64, r.right as f64, r.bottom as f64)
    }
}
