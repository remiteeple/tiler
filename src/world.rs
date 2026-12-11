//! The observed desktop: tracked windows, focus, displays and virtual desktops.
//!
//! Changes are detected from WinEvents plus periodic polling and reported as `Event`s.

use std::collections::{HashMap, VecDeque};
use std::time::Instant;

use crate::geom::Rect;
use crate::tree::WindowId;
use crate::platform::{window as win, Desktops, Display, WinState, WindowEvent};
use crate::workspace::{DesktopId, TilingError};

/// After this long a window is there, however far it had to go (the curve never quite arrives by itself).
const ANIMATION_SECONDS: f64 = 8.0 * crate::ui::GLIDE_SECONDS;
/// A window that is where it was when it was last asked to move is still busy with that. It is asked
/// again only once it has moved, or after this many frames: an application that is slow to resize gets
/// fewer steps, never a queue of them to work off after everything else has arrived.
const PATIENCE: u8 = 4;

/// A window on its way to the position the cache already reports.
struct Animation {
    from: Rect,
    to: Rect,
    start: Instant,
    /// Where it was last asked to be, where it was at that moment (none: not asked yet), and for how
    /// many frames it has been waited for since.
    asked: Rect,
    seen: Option<Rect>,
    waited: u8,
}

impl Animation {
    fn new(from: Rect, to: Rect) -> Self {
        Animation { from, to, start: Instant::now(), asked: from, seen: None, waited: 0 }
    }

    /// Where the window is `seconds` after it set off, on the curve everything else moves on. Each edge
    /// travels by itself: one that stays where it is does not move at all, neighbours keep the gap
    /// between them, and a window that only moves keeps its size.
    fn at(&self, seconds: f64) -> Rect {
        let t = 1.0 - (-seconds / crate::ui::GLIDE_SECONDS).exp();
        // (Rounded the same way on either side of zero, or a window across the origin would change size.)
        let lerp = |a: i32, b: i32| (a as f64 + (b - a) as f64 * t + 0.5).floor() as i32;
        Rect::new(lerp(self.from.left, self.to.left), lerp(self.from.top, self.to.top), lerp(self.from.right, self.to.right), lerp(self.from.bottom, self.to.bottom))
    }
}

pub struct Win {
    pub position: Rect,
    pub state: WinState,
    pub topmost: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum Event {
    Added(WindowId),
    Removed(WindowId),
    StateChanged { hwnd: WindowId, new: WinState, old: WinState },
    PositionChanged { hwnd: WindowId, new: Rect, old: Rect, internal: bool },
    TopmostChanged(WindowId),
    /// The user started / stopped dragging or resizing a window.
    MoveSizeStart(WindowId),
    MoveSizeEnd(WindowId),
    FocusChanged { new: Option<WindowId>, old: Option<WindowId> },
    DesktopChanged { old: DesktopId },
    DisplaysChanged,
}

pub struct World {
    /// Application windows on any virtual desktop.
    pub windows: HashMap<WindowId, Win>,
    pub focused: Option<WindowId>,
    pub vd: Desktops,
    pub displays: Vec<Display>,
    pub events: VecDeque<Event>,
    /// Tiling failures to tell the user about.
    pub failures: Vec<TilingError>,
    animations: HashMap<WindowId, Animation>,
    /// When the windows were last asked whether they are pinned to every desktop.
    pins_checked: Instant,
}

/// Pinning a window raises no event and is rare: looking every couple of seconds is plenty.
const PIN_CHECK: std::time::Duration = std::time::Duration::from_secs(2);

impl World {
    pub fn new() -> Self {
        let mut world = World {
            windows: HashMap::new(),
            focused: None,
            vd: Desktops::new(),
            displays: win::displays(),
            events: VecDeque::new(),
            failures: Vec::new(),
            animations: HashMap::new(),
            pins_checked: Instant::now(),
        };
        world.refresh();
        world.events.clear(); // nobody is listening yet
        world
    }

    pub fn position(&self, hwnd: WindowId) -> Rect {
        self.windows.get(&hwnd).map(|w| w.position).unwrap_or_default()
    }

    pub fn state(&self, hwnd: WindowId) -> WinState {
        self.windows.get(&hwnd).map_or(WinState::Minimized, |w| w.state)
    }

    pub fn primary_display(&self) -> Option<&Display> {
        self.displays.iter().find(|d| d.primary).or(self.displays.first())
    }

    /// Tracked windows on the current virtual desktop.
    pub fn current_desktop_windows(&self) -> Vec<WindowId> {
        self.windows.keys().copied().filter(|&h| self.vd.has_window(self.vd.current, h)).collect()
    }

    fn check_visibility(&mut self, hwnd: WindowId) {
        let visible = win::is_top_level_visible(hwnd, &self.vd);
        if visible && !self.windows.contains_key(&hwnd) {
            if let Some((position, state, topmost)) = win::configuration(hwnd, &self.displays) {
                win::track(hwnd);
                self.windows.insert(hwnd, Win { position, state, topmost });
                self.events.push_back(Event::Added(hwnd));
            }
        } else if !visible && self.windows.remove(&hwnd).is_some() {
            win::forget(hwnd);
            self.animations.remove(&hwnd);
            self.events.push_back(Event::Removed(hwnd));
        }
    }

    /// Re-reads a tracked window's position, state and topmost flag. What is cached about it (style,
    /// size limits and so on) is asked for again if its state changed, or always if `thorough`.
    fn check_changes(&mut self, hwnd: WindowId, thorough: bool) {
        if !self.windows.contains_key(&hwnd) {
            return;
        }
        if thorough {
            win::invalidate(hwnd);
        }
        let Some((mut position, state, topmost)) = win::configuration(hwnd, &self.displays) else { return };
        let Some(w) = self.windows.get_mut(&hwnd) else { return };
        if self.animations.contains_key(&hwnd) {
            position = w.position; // in transit: the cache already holds the destination
        }
        let (old_position, old_state, old_topmost) = (w.position, w.state, w.topmost);
        (w.position, w.state, w.topmost) = (position, state, topmost);
        // A mere move changes none of the cached facts; asking again costs a round trip to the window.
        if !thorough && (old_state, old_topmost) != (state, topmost) {
            win::invalidate(hwnd);
        }
        if old_topmost != topmost {
            self.events.push_back(Event::TopmostChanged(hwnd));
        }
        if old_state != state {
            self.events.push_back(Event::StateChanged { hwnd, new: state, old: old_state });
        }
        if old_position != position {
            self.events.push_back(Event::PositionChanged { hwnd, new: position, old: old_position, internal: false });
        }
    }

    pub fn on_window_event(&mut self, event: WindowEvent) {
        match event {
            WindowEvent::Destroyed(hwnd) => self.check_visibility(hwnd),
            WindowEvent::DesktopSwitched => self.refresh(),
            WindowEvent::MoveSizeStart(hwnd) if self.windows.contains_key(&hwnd) => self.begin_move_size(hwnd),
            WindowEvent::MoveSizeEnd(hwnd) if self.windows.contains_key(&hwnd) => {
                // Thorough: it may have been dropped on a display with another scale.
                self.check_changes(hwnd, true);
                self.events.push_back(Event::MoveSizeEnd(hwnd));
            }
            // Our own animation frames are not news.
            WindowEvent::Moved(hwnd) if !self.animations.contains_key(&hwnd) => self.check_changes(hwnd, false),
            WindowEvent::Changed(hwnd) => {
                self.check_visibility(hwnd);
                self.check_changes(hwnd, true);
            }
            // Every window of both desktops reports this at each switch. What is known of them still
            // holds: asked again, each would have to answer before anything is laid out, and one that
            // is slow to (0.1 s for an editor that dozes in the background) holds up all of them.
            WindowEvent::Cloaked(hwnd) => {
                self.check_visibility(hwnd);
                self.check_changes(hwnd, false);
            }
            _ => {}
        }
    }

    /// The system says displays or work areas changed.
    pub fn refresh_displays(&mut self) {
        let displays = win::displays();
        if !displays.is_empty() && displays != self.displays {
            win::invalidate_all();
            self.displays = displays;
            self.events.push_back(Event::DisplaysChanged);
        }
    }

    /// The shell restarted: what we held of its virtual desktop service is gone.
    pub fn reconnect_desktops(&mut self) {
        self.vd = Desktops::new();
        self.refresh();
    }

    /// Dirty-checks every window; some changes (window styles, desktops) raise no events.
    pub fn refresh(&mut self) {
        let desktop_changed = if self.vd.can_switch() {
            self.vd.update_current(std::iter::empty())
        } else {
            let candidates: Vec<WindowId> = std::iter::once(win::foreground()).chain(self.windows.keys().copied()).collect();
            self.vd.update_current(candidates.into_iter())
        };
        if let Some(old) = desktop_changed {
            self.events.push_back(Event::DesktopChanged { old });
        }
        let mut all = win::top_level_windows();
        all.extend(self.windows.keys()); // destroyed windows are no longer enumerated
        all.sort_unstable();
        all.dedup();
        let pins = self.pins_checked.elapsed() >= PIN_CHECK;
        if pins {
            self.pins_checked = Instant::now();
        }
        for hwnd in all {
            self.check_visibility(hwnd);
            win::revalidate(hwnd, pins);
            self.check_changes(hwnd, false);
        }
        self.check_foreground();
    }

    pub fn check_foreground(&mut self) {
        let new = Some(win::foreground()).filter(|h| self.windows.contains_key(h));
        if new != self.focused {
            let old = std::mem::replace(&mut self.focused, new);
            self.events.push_back(Event::FocusChanged { new, old });
        }
    }

    /// The user grabbed a window (by its title bar, or anywhere with the drag keys held).
    pub fn begin_move_size(&mut self, hwnd: WindowId) {
        self.animations.remove(&hwnd);
        self.events.push_back(Event::MoveSizeStart(hwnd));
    }

    /// Moves a restored window, smoothly if asked to; unresizable windows keep their size.
    pub fn set_position(&mut self, hwnd: WindowId, mut target: Rect, animate: bool) {
        let Some(w) = self.windows.get_mut(&hwnd).filter(|w| w.state == WinState::Restored) else { return };
        if !win::can_resize(hwnd) {
            target = Rect::offset_and_size(target.left, target.top, w.position.width(), w.position.height());
        }
        let from = animate.then(|| win::rect(hwnd)).flatten();
        match from {
            Some(from) if from != target => _ = self.animations.insert(hwnd, Animation::new(from, target)),
            _ => {
                self.animations.remove(&hwnd);
                if !win::set_position(hwnd, target) {
                    return;
                }
            }
        }
        if w.position != target {
            let old = std::mem::replace(&mut w.position, target);
            self.events.push_back(Event::PositionChanged { hwnd, new: target, old, internal: true });
        }
    }

    /// Moves restored windows all at once (see `win::set_positions`), without animation; unresizable
    /// windows keep their size. Unlike `set_position` it reports nothing: it is only what tiler meant, and
    /// a window that will not have it says so by moving.
    pub fn set_positions(&mut self, moves: Vec<(WindowId, Rect)>) {
        let mut placed = Vec::with_capacity(moves.len());
        for (hwnd, mut target) in moves {
            let Some(w) = self.windows.get_mut(&hwnd).filter(|w| w.state == WinState::Restored) else { continue };
            if !win::can_resize(hwnd) {
                target = Rect::offset_and_size(target.left, target.top, w.position.width(), w.position.height());
            }
            self.animations.remove(&hwnd);
            w.position = target;
            placed.push((hwnd, target));
        }
        if !placed.is_empty() {
            win::set_positions(&placed);
        }
    }

    pub fn is_animating(&self) -> bool {
        !self.animations.is_empty()
    }

    /// Advances running animations by one frame.
    pub fn tick_animations(&mut self) {
        self.animations.retain(|&hwnd, animation| {
            let seconds = animation.start.elapsed().as_secs_f64();
            let next = if seconds < ANIMATION_SECONDS { animation.at(seconds) } else { animation.to };
            let (arrived, now) = (next == animation.to, win::rect(hwnd));
            if !arrived && now == animation.seen && animation.waited < PATIENCE {
                animation.waited += 1; // still busy with the step before
            } else if next != animation.asked {
                win::set_position(hwnd, next);
                (animation.asked, animation.seen, animation.waited) = (next, now, 0);
            }
            !arrived
        });
    }

    pub fn set_state(&mut self, hwnd: WindowId, state: WinState) {
        win::set_state(hwnd, state);
        if let Some(w) = self.windows.get_mut(&hwnd).filter(|w| w.state != state) {
            let old = std::mem::replace(&mut w.state, state);
            self.events.push_back(Event::StateChanged { hwnd, new: state, old });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window on its way: an edge that stays where it is never moves, a window that only moves
    /// keeps its size, nothing overshoots, and it arrives.
    #[test]
    fn every_edge_of_a_moving_window_glides_by_itself() {
        let (from, grown, moved) = (Rect::new(0, 0, 640, 1000), Rect::new(0, 0, 960, 1000), Rect::new(-333, 77, 307, 1077));
        let mut last = from.right;
        for step in 0..=100 {
            let seconds = step as f64 * ANIMATION_SECONDS / 100.0;
            let at = Animation::new(from, grown).at(seconds);
            assert!((at.left, at.top, at.bottom) == (0, 0, 1000) && (last..=960).contains(&at.right), "{at:?}");
            last = at.right;
            let at = Animation::new(from, moved).at(seconds);
            assert!((at.width(), at.height()) == (640, 1000), "{at:?}");
        }
        assert_eq!(960, last);
    }

    /// `cargo test -- --ignored --nocapture live` prints what the tiler sees. Moves nothing.
    #[test]
    #[cfg(windows)]
    #[ignore = "inspects the live desktop"]
    fn live_desktop_snapshot() {
        unsafe { windows_sys::Win32::System::Com::CoInitializeEx(std::ptr::null(), 0) };
        let mut world = World::new();
        assert!(!world.displays.is_empty());
        let start = Instant::now();
        (0..20).for_each(|_| world.refresh());
        println!("poll: {:?} per refresh, {} windows tracked", start.elapsed() / 20, world.windows.len());
        // What the tiler then asks about every window, at the latest when it next lays them out.
        let windows: Vec<WindowId> = world.windows.keys().copied().collect();
        println!("class, corner radius, game: {:?}", windows.iter().map(|&h| (win::class_name(h), win::corner_radius(h), win::is_game(h))).collect::<Vec<_>>());
        let facts = |world: &World| windows.iter().for_each(|&h| _ = (win::can_resize(h), world.vd.is_pinned(h), win::min_size(h), win::frame_margins(h)));
        let start = Instant::now();
        (0..20).for_each(|_| {
            world.refresh();
            facts(&world);
        });
        println!("poll and the facts it throws away: {:?}", start.elapsed() / 20);
        for (name, fact) in [
            ("pinned", (|w: &World, h| _ = w.vd.is_pinned(h)) as fn(&World, WindowId)),
            ("margins", |_, h| _ = win::frame_margins(h)),
            ("size limits", |_, h| _ = win::min_size(h)),
        ] {
            let mut total = std::time::Duration::ZERO;
            for _ in 0..20 {
                windows.iter().for_each(|&h| win::invalidate(h));
                windows.iter().for_each(|&h| _ = win::can_resize(h));
                let start = Instant::now();
                windows.iter().for_each(|&h| fact(&world, h));
                total += start.elapsed();
            }
            println!("  {name}, asked afresh: {:?}", total / 20);
        }
        let start = Instant::now();
        (0..20).for_each(|_| facts(&world));
        println!("the facts, kept: {:?}", start.elapsed() / 20);
        let start = Instant::now();
        (0..20).for_each(|_| windows.iter().for_each(|&h| _ = (world.vd.window_desktop(h), world.vd.is_on_current(h))));
        println!("desktop of every window: {:?}", start.elapsed() / 20);
        for d in &world.displays {
            println!("{d:?}");
        }
        let desktops = world.vd.ordered();
        println!("current desktop {:032x} of {desktops:032x?}", world.vd.current);
        for (&hwnd, w) in &world.windows {
            let desktop = world.vd.window_desktop(hwnd);
            println!(
                "{hwnd:08x} {:?} {:?} topmost={} desktop={desktop:x?} pinned={} resizable={} min={:?} margins={:?} {}:{}",
                w.state, w.position, w.topmost, world.vd.is_pinned(hwnd), win::can_resize(hwnd), win::min_size(hwnd),
                win::frame_margins(hwnd), win::process_name(hwnd), win::class_name(hwnd),
            );
            // The documented and the undocumented interface must agree on desktop ids.
            assert!(desktops.is_empty() || desktop.is_none_or(|d| desktops.contains(&d)));
        }
        assert!(!world.windows.is_empty());
        assert!(desktops.is_empty() || desktops.contains(&world.vd.current));
    }
}
