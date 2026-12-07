//! The boundary between the tiling logic and the operating system.
//!
//! Everything outside this module is portable. To support another OS, add a sibling of
//! `windows/` that provides the same items (`stub.rs` lists them with empty bodies) and select
//! it below:
//!
//! * `window`: queries and actions on top-level windows, identified by an opaque `WindowId`
//! * `Desktops`: virtual desktops / workspaces
//! * `Overlay` and `ConfigWindow`: drawing the UI described by `crate::ui`
//! * `run`: the event loop, which turns native notifications into `Msg`s for a `Handler`
//! * timers, menus, the tray icon and a few process-level helpers
//!
//! Keys are identified by Windows virtual-key codes everywhere (that is what settings.json
//! stores); other backends translate their native key codes when reporting input.

use crate::geom::Rect;
use crate::tree::WindowId;
use crate::ui::UiEvent;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[cfg(not(windows))]
mod stub;
#[cfg(not(windows))]
pub use stub::*;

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
