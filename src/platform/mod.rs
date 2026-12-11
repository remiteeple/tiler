//! The boundary between the tiling logic and the operating system.
//!
//! Everything outside this module is portable — including the layout engine, input state machine,
//! renderer (`crate::render`) and settings UI controller (`crate::config`).
//!
//! To support another OS, implement the modules and functions re-exported below in its sibling
//! directory (`macos/`, `linux/`, or another target):
//!
//! * `window`: queries and actions on top-level windows, identified by an opaque `WindowId`
//! * `Desktops`: virtual desktops / workspaces (Spaces on macOS, EWMH/Wayland workspaces on Linux)
//! * `Overlay`: presenting rendered outlines, drop previews and toasts
//! * `NativeConfigHost`: implementing `ConfigHost` to host the portable settings window
//! * `run`: the event loop, turning native notifications into `Msg`s for a `Handler`
//! * timers, tray icon, native menus, OS capabilities, clipboard and process helpers
//!
//! Keys are identified by Windows virtual-key codes everywhere (the canonical wire format stored
//! in `settings.json` and shared codes); non-Windows backends translate their native key codes
//! at the input boundary.

use crate::geom::{Point, Rect};
use crate::theme::Palette;
use crate::tree::WindowId;
use crate::ui::{MenuItem, UiEvent};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[cfg(unix)]
mod unix;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod stub;
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub use stub::*;

/// Features that only exist or make sense on certain operating systems.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// Can restart with elevated privileges (Windows UAC) to manage elevated app windows.
    pub elevation: bool,
    /// Supports native snapped-window look & OS snap-key integration (Windows 11 Snap).
    pub native_snap: bool,
    /// Supports registering tiler to launch automatically on user sign-in.
    pub autostart: bool,
    /// Supports interactive click-to-pick window selection for window rules.
    pub window_picker: bool,
}

/// Operating system details displayed on the About page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OsInfo {
    /// Human-readable OS name and version, e.g. `"Windows 11 (build 26100)"`, `"macOS"`, `"Linux"`.
    pub name: String,
    /// Whether tiler currently runs with elevated privileges, if applicable on this OS.
    pub elevated: Option<bool>,
}

/// Which native text-entry widget of the settings window is being addressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextField {
    Search,
    RuleApp,
    RuleClass,
    Source,
}

/// Placement and visibility of the settings window's native text fields (in unscaled logical pixels).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FieldLayout {
    pub search: (f64, f64, f64, f64, bool),
    pub rule_app: (f64, f64, f64, f64, bool),
    pub rule_class: (f64, f64, f64, f64, bool),
    pub source: (f64, f64, f64, f64, bool, bool),
}

/// The minimal native surface required to host the portable `crate::config::ConfigController`.
///
/// Every OS backend implements this trait (Win32 HWND + EDIT controls, macOS NSWindow + NSTextField,
/// Linux Wayland/X11/GTK window + entry widgets) so all ~2,800 lines of settings state, pages,
/// search, tour, grid designer, rule editor, theme/layout editors and sharing stay 100% shared.
pub trait ConfigHost {
    fn focus(&self);
    fn invalidate(&self);
    /// Applies the active theme palette and font to native window chrome and text widgets.
    fn dress(&self, palette: Palette, font_family: &str, scale: f64);
    /// Positions, shows/hides and toggles read-only state on native text widgets.
    fn place_fields(&self, layout: &FieldLayout, scale: f64);
    fn field_text(&self, field: TextField) -> String;
    fn set_field_text(&self, field: TextField, text: &str);
    fn field_modified(&self, field: TextField) -> bool;
    /// Moves keyboard focus to a text field (or `None` to return focus to the main settings canvas).
    fn focus_field(&self, field: Option<TextField>, select_all: bool, caret_end: bool);
    fn clipboard_get(&self) -> String;
    fn clipboard_set(&self, text: &str);
    /// Opens the OS native colour picker initialized with `current` (0xRRGGBB).
    fn pick_color(&mut self, current: u32) -> Option<u32>;
    /// Shows a native context menu at `client_pos` (in client pixels) or at the cursor if `None`.
    fn popup_menu(&self, items: &[MenuItem], client_pos: Option<Point>) -> usize;
    /// Starts an OS-level eyedropper/picker that posts `ConfigEvent::Picked(WindowId)`.
    fn start_window_picker(&self);
    /// Centre of the settings window in screen coordinates, to pick its display on the Grid page.
    fn window_center(&self) -> Option<Point>;
    fn scale(&self) -> f64;
    fn set_scale(&mut self, scale: f64);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinState {
    Restored,
    Minimized,
    Maximized,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Display {
    /// What the system calls it now, e.g. `\\\\.\\DISPLAY1`: handed out afresh, so it tells displays apart only while tiler runs.
    pub name: String,
    /// What it is known by from one start to the next, and when it is connected again: settings.json
    /// keeps what is the display's own by this.
    pub id: String,
    /// The monitor's own name, where the system has one; else empty.
    pub label: String,
    pub bounds: Rect,
    /// `bounds` minus docked bars.
    pub work_area: Rect,
    pub scaling: f64,
    pub refresh_rate: u32,
    pub primary: bool,
}

/// A native notification about a window. Backends may over-report; the world re-checks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WindowEvent {
    /// Created, shown, hidden, minimised, restored or otherwise different: look again.
    Changed(WindowId),
    /// Hidden or brought back by a switch of desktops: the window itself is as it was.
    Cloaked(WindowId),
    Destroyed(WindowId),
    Moved(WindowId),
    /// The user started / finished dragging or resizing it.
    MoveSizeStart(WindowId),
    MoveSizeEnd(WindowId),
    DesktopSwitched,
    Foreground,
}

/// What the event loop delivers.
#[derive(Debug)]
pub enum Msg {
    Window(WindowEvent),
    /// The periodic safety-net poll.
    Tick,
    /// An animation / drag frame.
    Frame,
    ToastTimeout,
    /// `keys::take_events` has something.
    Input,
    /// Displays, system colours or the work area changed.
    SystemChanged,
    /// The desktop shell started again: connections to it have to be made anew.
    ShellRestarted,
    TrayClick,
    TrayMenu,
    /// `--action NAME` from another process.
    Action(String),
    Ui(UiEvent),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timer {
    Tick,
    /// Paced by the display's refresh where the backend can; the interval is only a fallback.
    Frame,
    Toast,
}

/// The application, as the event loop sees it.
pub trait Handler {
    /// Returns false to exit.
    fn handle(&mut self, msg: Msg) -> bool;
    /// Called after each batch of messages.
    fn settle(&mut self);
    fn shutdown(&mut self);
}
