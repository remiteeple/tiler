//! macOS backend scaffolding (AppKit / CoreGraphics / Accessibility API).
//!
//! Process-level integration (Application Support paths, LaunchAgent autostart, `open` / `open -R`,
//! Unix socket IPC, native key names, fonts and default rules) is already implemented here.
//!
//! Remaining native hooks to complete the macOS port:
//! * `window`: `CGWindowListCopyWindowInfo`, `AXUIElement` (position/size/min-size/focus/minimize),
//!   `NSScreen` for displays/DPI/refresh rate, `NSRunningApplication` / `NSWorkspace` for icons
//! * `Desktops`: macOS Spaces (private `CGSConnection` / Mission Control notifications, or single-space fallback)
//! * `input`: `CGEventTapCreate` (requires Accessibility / Input Monitoring permission) translating
//!   macOS virtual key codes (`kVK_*`) to `crate::keys::Key`
//! * `Overlay`: borderless click-through `NSWindow` (`ignoresMouseEvents = YES`, `NSFloatingWindowLevel`)
//!   presenting `render::Canvas` via `CGImage` / `CALayer`
//! * `NativeConfigHost`: `NSWindow` + `NSView` + `NSTextField` / `NSTextView` / `NSColorPanel` / `NSMenu`
//! * `run`: `NSApplication` run loop with `NSStatusItem` menu bar icon & `NSWorkspace` observers
#![allow(unused_variables)]

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use super::{unix, Capabilities, ConfigHost, FieldLayout, Handler, OsInfo, TextField, Timer};
use crate::geom::{Point, Rect};
use crate::render::settings::View;
use crate::theme::{Palette, Theme};
use crate::ui::{Frame, MenuItem, ToastRow};
use crate::workspace::DesktopId;

pub const CAPABILITIES: Capabilities = Capabilities {
    elevation: false,
    native_snap: false,
    autostart: true,
    window_picker: true,
};

pub const SUPER_KEY: &str = "Cmd";
pub const ALT_KEY: &str = "Option";
pub const CTRL_KEY: &str = "Control";
pub const PRIMARY_MOD: &str = "Cmd";

pub fn os_info() -> OsInfo {
    let version = Command::new("sw_vers")
        .arg("-productVersion")
        .output()
        .ok()
        .and_then(|out| out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string()))
        .filter(|v| !v.is_empty());
    let name = match version {
        Some(v) => format!("macOS {v}"),
        None => "macOS".into(),
    };
    OsInfo { name, elevated: None }
}

pub fn default_never_tiled() -> (&'static [&'static str], &'static [&'static str]) {
    (&["Spotlight", "NotificationCenter", "ControlCenter", "SystemUIServer"], &[])
}

pub fn built_with_platform() -> &'static [(&'static str, &'static str)] {
    &[]
}

pub mod window {
    use super::super::{Display, WinState};
    use super::Desktops;
    use crate::geom::{Point, Rect};
    use crate::tree::WindowId;
    use std::path::PathBuf;
    use std::rc::Rc;

    fn launch_agent_path() -> PathBuf {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
            .join("Library/LaunchAgents/com.remiteeple.tiler.plist")
    }

    pub fn is_autostart_enabled() -> bool {
        launch_agent_path().exists()
    }

    pub fn set_autostart(enable: bool) {
        let path = launch_agent_path();
        if enable {
            let exe = std::env::current_exe().unwrap_or_default();
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let plist = format!(
                concat!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
                    "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n",
                    "<plist version=\"1.0\">\n<dict>\n",
                    "  <key>Label</key><string>com.remiteeple.tiler</string>\n",
                    "  <key>ProgramArguments</key><array><string>{}</string></array>\n",
                    "  <key>RunAtLoad</key><true/>\n",
                    "</dict>\n</plist>\n"
                ),
                exe.display()
            );
            let _ = std::fs::write(path, plist);
        } else {
            let _ = std::fs::remove_file(path);
        }
    }

    pub fn displays() -> Vec<Display> { Vec::new() }
    pub fn top_level_windows() -> Vec<WindowId> { Vec::new() }
    pub fn foreground() -> WindowId { 0 }
    pub fn is_top_level_visible(id: WindowId, desktops: &Desktops) -> bool { false }
    pub fn is_own(id: WindowId) -> bool { false }
    pub fn configuration(id: WindowId, displays: &[Display]) -> Option<(Rect, WinState, bool)> { None }
    pub fn rect(id: WindowId) -> Option<Rect> { None }
    pub fn is_dialog(id: WindowId) -> bool { false }
    pub fn is_game(id: WindowId) -> bool { false }
    pub fn frame_margins(id: WindowId) -> Rect { Rect::default() }
    pub fn track(id: WindowId) {}
    pub fn invalidate(id: WindowId) {}
    pub fn revalidate(id: WindowId, pins: bool) {}
    pub fn invalidate_all() {}
    pub fn forget(id: WindowId) {}
    pub fn can_resize(id: WindowId) -> bool { false }
    pub fn can_move(id: WindowId) -> bool { false }
    pub fn can_minimize(id: WindowId) -> bool { false }
    pub fn min_size(id: WindowId) -> Option<Point> { None }
    pub fn max_size(id: WindowId) -> Option<Point> { None }
    pub fn process_name(id: WindowId) -> String { String::new() }
    pub fn class_name(id: WindowId) -> String { String::new() }
    pub fn set_position(id: WindowId, rect: Rect) -> bool { false }
    pub fn set_positions(moves: &[(WindowId, Rect)]) {}
    pub fn set_state(id: WindowId, state: WinState) {}
    pub fn send_to_back(id: WindowId) {}
    pub fn square_corners(tiled: &std::collections::HashSet<WindowId>) {}
    pub fn force_activate(id: WindowId) -> bool { false }
    pub fn cursor() -> Point { Point::default() }
    pub fn has_input() -> bool { true }
    pub fn clip_cursor(area: Option<Rect>) {}
    pub fn is_shift_down() -> bool { false }
    pub fn is_ctrl_down() -> bool { false }
    pub fn beep() {}
    pub fn accent_color() -> Option<u32> { None }
    pub fn is_dark_mode() -> bool { false }
    pub fn is_taskbar_light() -> bool { false }
    pub fn has_rounded_corners() -> bool { true }
    pub fn font_family(mono: bool) -> &'static str {
        if mono { "SF Mono" } else { "SF Pro Text" }
    }
    pub fn icon_image(id: WindowId, big: bool) -> Option<Rc<tiny_skia::Pixmap>> { None }
    pub fn corner_radius(id: WindowId) -> i32 { 10 }
}

pub struct Desktops {
    pub current: DesktopId,
}

impl Desktops {
    pub fn new() -> Self { Desktops { current: 0 } }
    pub fn window_desktop(&self, id: crate::tree::WindowId) -> Option<DesktopId> { Some(0) }
    pub fn is_on_current(&self, id: crate::tree::WindowId) -> bool { true }
    pub fn is_pinned(&self, id: crate::tree::WindowId) -> bool { false }
    pub fn has_window(&self, desktop: DesktopId, id: crate::tree::WindowId) -> bool { true }
    pub fn update_current(&mut self, windows: impl Iterator<Item = crate::tree::WindowId>) -> Option<DesktopId> { None }
    pub fn can_switch(&self) -> bool { false }
    pub fn ordered(&self) -> Vec<DesktopId> { Vec::new() }
    pub fn switch_to(&self, desktop: DesktopId) -> bool { false }
    pub fn move_window(&self, id: crate::tree::WindowId, desktop: DesktopId) -> bool { false }
}

pub struct Overlay;

impl Overlay {
    pub fn new() -> Self { Overlay }
    pub fn reset(&mut self) {}
    pub fn set_theme(&mut self, theme: Theme) {}
    pub fn set_frames(&mut self, frames: Vec<Frame>, scale: f64) {}
    pub fn cover(&mut self, edges: Option<Point>) {}
    pub fn show_toast(&mut self, rows: Vec<ToastRow>, area: Rect, scale: f64) {}
    pub fn hide_toast(&mut self) {}
    pub fn animate(&mut self, enabled: bool) {}
    pub fn is_animating(&self) -> bool { false }
}

pub struct NativeConfigHost {
    scale: f64,
}

impl NativeConfigHost {
    pub fn open(_view: Rc<RefCell<View>>, scale: f64) -> Self {
        Self { scale }
    }
}

impl ConfigHost for NativeConfigHost {
    fn focus(&self) {}
    fn invalidate(&self) {}
    fn dress(&self, _palette: Palette, _font_family: &str, _scale: f64) {}
    fn place_fields(&self, _layout: &FieldLayout, _scale: f64) {}
    fn field_text(&self, _field: TextField) -> String { String::new() }
    fn set_field_text(&self, _field: TextField, _text: &str) {}
    fn field_modified(&self, _field: TextField) -> bool { false }
    fn focus_field(&self, _field: Option<TextField>, _select_all: bool, _caret_end: bool) {}
    fn clipboard_get(&self) -> String {
        Command::new("pbpaste").output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
    }
    fn clipboard_set(&self, text: &str) {
        use std::io::Write;
        if let Ok(mut child) = Command::new("pbcopy").stdin(std::process::Stdio::piped()).spawn() {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            let _ = child.wait();
        }
    }
    fn pick_color(&mut self, _current: u32) -> Option<u32> { None }
    fn popup_menu(&self, _items: &[MenuItem], _client_pos: Option<Point>) -> usize { 0 }
    fn start_window_picker(&self) {}
    fn window_center(&self) -> Option<Point> { None }
    fn scale(&self) -> f64 { self.scale }
    fn set_scale(&mut self, scale: f64) { self.scale = scale; }
}

pub fn run<H: Handler>(make: impl FnOnce() -> H) {
    eprintln!("tiler's macOS windowing backend is not implemented yet (see src/platform/macos/mod.rs).");
}

pub fn set_timer(timer: Timer, interval: Option<u32>) {}
pub fn popup_menu(items: &[MenuItem]) -> usize { 0 }
pub fn set_tray_tooltip(tooltip: &str) {}
pub fn set_tray_paused(paused: bool) {}
pub fn refresh_icon() {}
pub fn set_menu_dark(dark: bool) {}
pub fn set_tiling_active(active: bool) {}
pub fn wake_input() {}

pub fn config_dir() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(xdg).join("tiler");
    }
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
        .join("Library/Application Support/tiler")
}

pub fn open_path(path: &Path) {
    let _ = Command::new("open").arg(path).spawn();
}

pub fn open_url(url: &str) {
    let _ = Command::new("open").arg(url).spawn();
}

pub fn reveal(path: &Path) {
    if path.exists() {
        let _ = Command::new("open").arg("-R").arg(path).spawn();
    } else if let Some(folder) = path.parent() {
        let _ = std::fs::create_dir_all(folder);
        open_path(folder);
    }
}

pub fn restart_self() {
    unix::restart_self();
}

pub fn message_box(text: &str) {
    eprintln!("{text}");
}

pub fn attach_console() {}
pub fn is_already_running() -> bool { unix::is_already_running() }
pub fn send_action(action: &str) -> bool { unix::send_action(action) }
pub fn elevate() -> bool { false }
