//! A backend that does nothing, compiled on systems without a real one. It keeps the portable
//! code building everywhere and doubles as the checklist for a port: give every item here a real
//! implementation (X11/Wayland, AppKit, ...) in a new sibling module.
#![allow(unused_variables)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::{Handler, Timer};
use crate::geom::{Point, Rect};
use crate::keys::Key;
use crate::settings::Settings;
use crate::theme::Theme;
use crate::tree::WindowId;
use crate::ui::{ConfigOutcome, Frame, MenuItem, ToastRow};
use crate::workspace::DesktopId;

/// Queries and actions on top-level windows.
pub mod window {
    use super::super::{Display, WinState};
    use super::Desktops;
    use crate::geom::{Point, Rect};
    use crate::tree::WindowId;
    use std::rc::Rc;

    pub fn displays() -> Vec<Display> {
        Vec::new()
    }
    /// All top-level windows, topmost first.
    pub fn top_level_windows() -> Vec<WindowId> {
        Vec::new()
    }
    pub fn foreground() -> WindowId {
        0
    }
    /// Whether this is an application window the user can see on some virtual desktop.
    pub fn is_top_level_visible(id: WindowId, desktops: &Desktops) -> bool {
        false
    }
    /// Position, state and always-on-top flag.
    pub fn configuration(id: WindowId, displays: &[Display]) -> Option<(Rect, WinState, bool)> {
        None
    }
    pub fn rect(id: WindowId) -> Option<Rect> {
        None
    }
    /// Invisible borders around the visible frame, to be added to a tile.
    pub fn is_dialog(id: WindowId) -> bool {
        false
    }
    /// A game, or a program that renders in 3D: left untiled unless the user tiles it.
    pub fn is_game(id: WindowId) -> bool {
        false
    }
    pub fn frame_margins(id: WindowId) -> Rect {
        Rect::default()
    }
    /// Starts caching facts about a window; `invalidate` drops them, `forget` ends tracking.
    pub fn track(id: WindowId) {}
    pub fn invalidate(id: WindowId) {}
    pub fn revalidate(id: WindowId, pins: bool) {}
    pub fn invalidate_all() {}
    pub fn forget(id: WindowId) {}
    pub fn can_resize(id: WindowId) -> bool {
        false
    }
    pub fn can_move(id: WindowId) -> bool {
        false
    }
    pub fn can_minimize(id: WindowId) -> bool {
        false
    }
    pub fn min_size(id: WindowId) -> Option<Point> {
        None
    }
    pub fn max_size(id: WindowId) -> Option<Point> {
        None
    }
    pub fn process_name(id: WindowId) -> String {
        String::new()
    }
    pub fn class_name(id: WindowId) -> String {
        String::new()
    }
    pub fn set_position(id: WindowId, rect: Rect) -> bool {
        false
    }
    /// Moves windows all at once, as one change of the screen.
    pub fn set_positions(moves: &[(WindowId, Rect)]) {}
    pub fn set_state(id: WindowId, state: WinState) {}
    pub fn send_to_back(id: WindowId) {}
    /// These windows get the square corners of snapped ones; those that had them before get back what they had.
    pub fn square_corners(tiled: &std::collections::HashSet<WindowId>) {}
    /// Gives the window keyboard focus; true on success.
    pub fn force_activate(id: WindowId) -> bool {
        false
    }
    pub fn cursor() -> Point {
        Point::default()
    }
    /// Whether this desktop has the input: not while the lock screen or a secure desktop has it.
    pub fn has_input() -> bool {
        true
    }
    /// Confines the cursor to `area`, or frees it.
    pub fn clip_cursor(area: Option<Rect>) {}
    pub fn is_shift_down() -> bool {
        false
    }
    pub fn is_ctrl_down() -> bool {
        false
    }
    pub fn beep() {}
    /// 0xRRGGBB
    pub fn accent_color() -> Option<u32> {
        None
    }
    pub fn is_dark_mode() -> bool {
        false
    }
    pub fn is_taskbar_light() -> bool {
        false
    }
    pub fn has_rounded_corners() -> bool {
        false
    }
    /// The system's font for text, or its monospaced one: the generic families, which the system's font configuration resolves.
    pub fn font_family(mono: bool) -> &'static str {
        if mono { "monospace" } else { "sans-serif" }
    }
    /// A window's small or large icon as a picture at its own size.
    pub fn icon_image(id: WindowId, big: bool) -> Option<Rc<tiny_skia::Pixmap>> {
        None
    }
    /// The radius of a window's corners, in unscaled pixels; 0 where they are square.
    pub fn corner_radius(id: WindowId) -> i32 {
        0
    }
}

/// Virtual desktops / workspaces.
pub struct Desktops {
    pub current: DesktopId,
}

impl Desktops {
    pub fn new() -> Self {
        Desktops { current: 0 }
    }
    pub fn window_desktop(&self, id: WindowId) -> Option<DesktopId> {
        Some(0)
    }
    pub fn is_on_current(&self, id: WindowId) -> bool {
        true
    }
    /// Pinned windows show on every desktop.
    pub fn is_pinned(&self, id: WindowId) -> bool {
        false
    }
    pub fn has_window(&self, desktop: DesktopId, id: WindowId) -> bool {
        true
    }
    /// Re-reads the current desktop; returns the previous one if it changed.
    pub fn update_current(&mut self, windows: impl Iterator<Item = WindowId>) -> Option<DesktopId> {
        None
    }
    pub fn can_switch(&self) -> bool {
        false
    }
    /// All desktops in display order.
    pub fn ordered(&self) -> Vec<DesktopId> {
        Vec::new()
    }
    pub fn switch_to(&self, desktop: DesktopId) -> bool {
        false
    }
    pub fn move_window(&self, id: WindowId, desktop: DesktopId) -> bool {
        false
    }
}

/// Draws outlines and toasts.
pub struct Overlay;

impl Overlay {
    pub fn new() -> Self {
        Overlay
    }
    pub fn reset(&mut self) {}
    pub fn set_theme(&mut self, theme: Theme) {}
    pub fn set_frames(&mut self, frames: Vec<Frame>, scale: f64) {}
    /// While seams are held (`edges`), takes the mouse and shows the cursor that says which way they move.
    pub fn cover(&mut self, edges: Option<Point>) {}
    pub fn show_toast(&mut self, rows: Vec<ToastRow>, area: Rect, scale: f64) {}
    pub fn hide_toast(&mut self) {}
    /// Moves toasts a frame further along; `enabled` false takes them all the way at once.
    pub fn animate(&mut self, enabled: bool) {}
    pub fn is_animating(&self) -> bool {
        false
    }
}

/// The settings window; reports what happens in it as `UiEvent::Config`.
pub struct ConfigWindow;

impl ConfigWindow {
    pub fn open(settings: &Settings, scale: f64) -> Self {
        ConfigWindow
    }
    pub fn focus(&self) {}
    pub fn animate(&mut self, enabled: bool) {}
    pub fn is_animating(&self) -> bool {
        false
    }
    /// The settings changed behind the window's back.
    pub fn reload(&mut self, settings: &Settings) {}
    pub fn on_event(&mut self, id: usize, detail: u32) -> ConfigOutcome {
        ConfigOutcome::Nothing
    }
    /// The key combination requested through `keys::capture_keys` arrived.
    pub fn on_captured(&mut self, keys: BTreeSet<Key>) -> ConfigOutcome {
        ConfigOutcome::Nothing
    }
    /// Opens the about page, as the tray menu asks.
    pub fn show_about(&mut self) {}
    pub fn show_tour(&mut self) {}
}

/// Runs the event loop: creates the handler once the platform is ready, installs the input hooks
/// (feeding `keys::key_event` / `keys::left_button_event`), delivers `Msg`s, calls `settle` after
/// each batch and `shutdown` at the end.
pub fn run<H: Handler>(make: impl FnOnce() -> H) {
    eprintln!("tiler doesn't support this operating system yet (see src/platform/stub.rs).");
}

pub fn set_timer(timer: Timer, interval: Option<u32>) {}
pub fn popup_menu(items: &[MenuItem]) -> usize {
    0
}
pub fn set_tray_tooltip(tooltip: &str) {}
/// The accent colour changed: the icon is drawn in it.
pub fn refresh_icon() {}
pub fn config_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").or(std::env::var_os("HOME")).unwrap_or_default()).join("tiler")
}
/// What this system calls the key that the core knows as the super key.
pub const SUPER_KEY: &str = "Super";
pub fn open_path(path: &Path) {}
/// Shows a file in the file browser, selected, or the folder it would be in.
pub fn reveal(path: &Path) {}
pub fn message_box(text: &str) {
    eprintln!("{text}");
}
pub fn attach_console() {}
pub fn is_already_running() -> bool {
    false
}
pub fn send_action(action: &str) -> bool {
    false
}
pub fn elevate() -> bool {
    false
}
