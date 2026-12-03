//! What the overlay shows and what the user can do to it, independent of how it is drawn.

use crate::geom::Rect;
use crate::settings::Settings;
use crate::tree::{NodeId, WindowId};

/// How a panel holds its tiles: side by side, one above the other, or all in one place as tabs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Row,
    Column,
    Stack,
}

/// A strip above a nested panel. It stands for the panel, and each of its tabs for a child: the
/// bar is what the whole panel is dragged by and dropped on, a tab is what one child is.
#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    pub panel: NodeId,
    /// Drawn at the end of the bar (see `GRIP`).
    pub shape: Shape,
    pub rect: Rect,
    /// DPI scale of the display the bar is on.
    pub scale: f64,
    pub tabs: Vec<Tab>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    pub node: NodeId,
    pub title: String,
    /// The window whose icon to show (the first one, for a panel).
    pub window: Option<WindowId>,
    /// On the path to the focused window; in a stack, the tab that shows, focused or not.
    pub active: bool,
}

/// How much of the end of a bar (pixels, before scaling) is kept free of tabs: however many there
/// are, there is somewhere to take hold of the panel as a whole.
pub const GRIP: f64 = 28.0;

/// How wide the tabs of a bar are: they share it equally (less the `GRIP`), up to a comfortable
/// width, like browser tabs.
pub fn tab_width(bar_width: i32, tabs: usize, scale: f64) -> i32 {
    ((bar_width - (GRIP * scale) as i32) / tabs.max(1) as i32).min((240.0 * scale) as i32).max(1)
}

/// A rounded rectangle on screen (`rect` is its outer edge): focus highlight, drop preview or an empty slot.
/// The default one is empty and draws nothing: it keeps a place in a list of frames.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    pub rect: Rect,
    /// 0xRRGGBB
    pub color: u32,
    /// Unscaled pixels.
    pub width: i32,
    pub radius: i32,
    /// How opaque the inside is, 0 (just the outline) to 255.
    pub fill: u8,
    /// Of the whole thing; below 255 while it fades in or out.
    pub opacity: u8,
}

/// An outline on its way to where it should be. It eases towards its target a little every frame, so a
/// target that changes mid-way (a drop preview following the cursor) bends the motion instead of restarting
/// it, and most of the distance is covered at once.
pub struct Glide {
    /// Left, top, right, bottom, fill and opacity as drawn now.
    at: [f64; 6],
    pub target: Frame,
    /// Fading out, to be dropped once it `is_gone`.
    pub leaving: bool,
}

/// How fast things settle: every animation in the application covers about two thirds of what is left
/// in this many seconds. Windows, outlines, bars, toasts and the settings window all use this one curve,
/// which starts at once and can be re-aimed at any moment.
pub const GLIDE_SECONDS: f64 = 0.06;

/// A step of `seconds` from `value` towards `goal`, arriving once within half a unit (so opacities are
/// counted from 0 to 255, like pixels).
pub fn approach(value: f64, goal: f64, seconds: f64) -> f64 {
    let next = value + (goal - value) * (1.0 - (-seconds / GLIDE_SECONDS).exp());
    if (goal - next).abs() < 0.5 { goal } else { next }
}

/// Measures the time between the frames of an animation; at rest until something moves.
#[derive(Default)]
pub struct Clock(Option<std::time::Instant>);

impl Clock {
    /// Seconds since the previous frame: none on the first one, and never a leap after a long pause.
    pub fn tick(&mut self) -> f64 {
        let now = std::time::Instant::now();
        self.0.replace(now).map_or(0.0, |last| (now - last).as_secs_f64().min(0.05))
    }

    pub fn stop(&mut self) {
        self.0 = None;
    }

    pub fn is_running(&self) -> bool {
        self.0.is_some()
    }
}

impl Glide {
    /// Starts in place but invisible: an outline fades in where it belongs.
    pub fn new(target: Frame) -> Self {
        let mut glide = Glide { at: [0.0; 6], target, leaving: false };
        glide.at = glide.goal();
        glide.at[5] = 0.0;
        glide
    }

    fn goal(&self) -> [f64; 6] {
        let r = self.target.rect;
        [r.left as f64, r.top as f64, r.right as f64, r.bottom as f64, self.target.fill as f64, if self.leaving { 0.0 } else { self.target.opacity as f64 }]
    }

    /// Moves on by `seconds` (infinity: all the way). Returns whether it has arrived.
    pub fn step(&mut self, seconds: f64) -> bool {
        let goal = self.goal();
        for (at, goal) in self.at.iter_mut().zip(goal) {
            *at = approach(*at, goal, seconds);
        }
        self.at == goal
    }

    pub fn is_gone(&self) -> bool {
        self.leaving && self.at[5] == 0.0
    }

    /// What to draw now.
    pub fn frame(&self) -> Frame {
        let [left, top, right, bottom, fill, opacity] = self.at.map(|v| v.round() as i32);
        Frame { rect: Rect::new(left, top, right, bottom), fill: fill as u8, opacity: opacity as u8, ..self.target }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// From anywhere to anywhere, in frames of any length: what is animated gets nearer with every
    /// step, never goes past, and arrives. And tabs, however many, are a pixel wide at least and
    /// together no wider than their bar, if they can be.
    #[test]
    fn every_animation_arrives_and_never_overshoots() {
        crate::prop::check(3000, |rng| {
            let (mut value, goal) = (rng.range(-5000, 5000) as f64, rng.range(-5000, 5000) as f64);
            for step in 0.. {
                if value == goal {
                    break;
                }
                let next = approach(value, goal, rng.range(1, 50) as f64 / 1000.0);
                assert!((next - goal).abs() < (value - goal).abs() && (next - goal) * (value - goal) >= 0.0, "from {value} towards {goal}: {next}");
                assert!(step < 2000, "{value} never reaches {goal}");
                value = next;
            }
            let (bar, tabs) = (rng.range(1, 6000), rng.below(60));
            let width = tab_width(bar, tabs, [1.0, 1.5, 2.0][rng.below(3)]);
            assert!(width >= 1 && (width == 1 || width as usize * tabs <= bar as usize), "{tabs} tabs of {width} on a bar of {bar}");
        });
    }

    #[test]
    fn outlines_glide_and_can_be_retargeted() {
        let frame = |left| Frame { rect: Rect::new(left, 0, left + 100, 100), color: 0, width: 2, radius: 8, fill: 0, opacity: 255 };
        let mut glide = Glide::new(frame(0));
        assert_eq!(0, glide.frame().opacity);
        assert!(!glide.step(0.004) && (1..255).contains(&glide.frame().opacity), "fading in");
        glide.target = frame(1000);
        assert!(!glide.step(GLIDE_SECONDS));
        assert!((550..750).contains(&glide.frame().rect.left), "{:?}", glide.frame().rect); // about two thirds
        glide.target = frame(500); // changed its mind half-way: no restart, it just heads there
        assert!((0..200).any(|_| glide.step(0.004)));
        assert_eq!(frame(500), glide.frame());
        // Leaving fades out; without animation everything happens in one step.
        glide.leaving = true;
        assert!(glide.step(f64::INFINITY) && glide.is_gone());
    }
}

/// A row of a toast: key combination (may be empty) and text. The first row is the headline.
pub type ToastRow = (String, String);

/// An entry of a popup menu: id, label, checked. `None` is a separator.
pub type MenuItem<'a> = Option<(usize, &'a str, bool)>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

/// What the user did to the overlay or the settings window.
#[derive(Debug)]
pub enum UiEvent {
    /// A tab (or the bar beside the tabs) was clicked.
    Bar { panel: NodeId, tab: Option<NodeId>, button: Button },
    /// A tab is being dragged, or the bar itself when it was grabbed beside the tabs (`tab` is none).
    /// `to` is the place among the tabs it would be put down at, while it is carried along the bar.
    BarDragging { panel: NodeId, tab: Option<NodeId>, to: Option<usize> },
    /// The same, when the button is let go.
    BarDropped { panel: NodeId, tab: Option<NodeId>, to: Option<usize> },
    /// The drag was taken away (by Alt+Tab, say): nothing is dropped.
    BarLetGo { panel: NodeId },
    /// Something happened in the settings window; meaningful only to `ConfigWindow::on_event`.
    Config(usize, u32),
}

/// What the settings window wants after an event.
pub enum ConfigOutcome {
    Nothing,
    /// Something changed; these are the new settings (already written to disk).
    Saved { settings: Box<Settings>, close: bool },
    Close,
}
