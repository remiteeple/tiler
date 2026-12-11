//! Linux backend scaffolding (X11 / EWMH and Wayland).
//!
//! XDG-compliant configuration paths (`$XDG_CONFIG_HOME/tiler` or `~/.config/tiler`),
//! XDG autostart (`.desktop` entry), `xdg-open`, Unix socket IPC, OS release detection,
//! native key labels, fonts and default rules are already implemented here.
//!
//! Remaining native hooks to complete the Linux port:
//! * `window`: X11 (`x11rb` + EWMH `_NET_CLIENT_LIST`, `_NET_ACTIVE_WINDOW`, `_NET_WORKAREA`,
//!   `_NET_WM_STATE`, `WM_NORMAL_HINTS`, `_NET_WM_ICON`, RandR for displays) and/or Wayland
//!   compositor protocols (KWin / GNOME Shell / ext-foreign-toplevel / wlr-layer-shell)
//! * `Desktops`: EWMH `_NET_CURRENT_DESKTOP`, `_NET_NUMBER_OF_DESKTOPS`, `_NET_WM_DESKTOP`
//! * `input`: XInput2 / XGrabKey + XGrabButton on X11, or `xdg-desktop-portal` GlobalShortcuts
//!   translating X11 KeySyms / evdev codes to `crate::keys::Key`
//! * `Overlay`: ARGB override-redirect X11 windows with `XShapeCombineRectangles` input pass-through,
//!   or `zwlr_layer_shell_v1` overlay surfaces on Wayland
//! * `NativeConfigHost`: X11/Wayland/GTK4 window hosting `render::settings::paint` + native entries
//! * `run`: event loop integrating display events, IPC socket, timers and StatusNotifierItem tray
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

pub const SUPER_KEY: &str = "Super";
pub const ALT_KEY: &str = "Alt";
pub const CTRL_KEY: &str = "Ctrl";
pub const PRIMARY_MOD: &str = "Ctrl";

pub fn os_info() -> OsInfo {
    let pretty = std::fs::read_to_string("/etc/os-release").ok().and_then(|text| {
        text.lines()
            .find_map(|line| line.strip_prefix("PRETTY_NAME="))
            .map(|val| val.trim().trim_matches('"').to_string())
    });
    let session = std::env::var("XDG_SESSION_TYPE").ok().filter(|s| !s.is_empty());
    let name = match (pretty, session) {
        (Some(distro), Some(session)) => format!("{distro} ({session})"),
        (Some(distro), None) => distro,
        (None, Some(session)) => format!("Linux ({session})"),
        (None, None) => "Linux".into(),
    };
    OsInfo { name, elevated: None }
}

pub fn default_never_tiled() -> (&'static [&'static str], &'static [&'static str]) {
    (&["plasmashell", "krunner", "rofi", "wofi", "xfce4-panel", "waybar"], &[])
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

    fn autostart_path() -> PathBuf {
        super::xdg_config_home().join("autostart").join("tiler.desktop")
    }

    pub fn is_autostart_enabled() -> bool {
        autostart_path().exists()
    }

    pub fn set_autostart(enable: bool) {
        let path = autostart_path();
        if enable {
            let exe = std::env::current_exe().unwrap_or_default();
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let desktop = format!(
                "[Desktop Entry]\nType=Application\nName=tiler\nComment=A tiling window manager\nExec=\"{}\"\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
                exe.display()
            );
            let _ = std::fs::write(path, desktop);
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
        if mono { "monospace" } else { "sans-serif" }
    }
    pub fn icon_image(id: WindowId, big: bool) -> Option<Rc<tiny_skia::Pixmap>> { None }
    pub fn corner_radius(id: WindowId) -> i32 { 0 }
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
        for (cmd, args) in [("wl-paste", &["--no-newline"][..]), ("xclip", &["-selection", "clipboard", "-o"]), ("xsel", &["--clipboard", "--output"])] {
            if let Ok(out) = Command::new(cmd).args(args).output() {
                if out.status.success() {
                    return String::from_utf8_lossy(&out.stdout).into_owned();
                }
            }
        }
        String::new()
    }
    fn clipboard_set(&self, text: &str) {
        use std::io::Write;
        for (cmd, args) in [("wl-copy", &[][..]), ("xclip", &["-selection", "clipboard"]), ("xsel", &["--clipboard", "--input"])] {
            if let Ok(mut child) = Command::new(cmd).args(args).stdin(std::process::Stdio::piped()).spawn() {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(text.as_bytes());
                }
                if child.wait().is_ok_and(|s| s.success()) {
                    return;
                }
            }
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
    eprintln!("tiler's Linux windowing backend is not implemented yet (see src/platform/linux/mod.rs).");
}

pub fn set_timer(timer: Timer, interval: Option<u32>) {}
pub fn popup_menu(items: &[MenuItem]) -> usize { 0 }
pub fn set_tray_tooltip(tooltip: &str) {}
pub fn set_tray_paused(paused: bool) {}
pub fn refresh_icon() {}
pub fn set_menu_dark(dark: bool) {}
pub fn set_tiling_active(active: bool) {}
pub fn wake_input() {}

fn xdg_config_home() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg);
    }
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
}

pub fn config_dir() -> PathBuf {
    xdg_config_home().join("tiler")
}

pub fn open_path(path: &Path) {
    let _ = Command::new("xdg-open").arg(path).spawn();
}

pub fn open_url(url: &str) {
    let _ = Command::new("xdg-open").arg(url).spawn();
}

pub fn reveal(path: &Path) {
    let target = if path.is_dir() { Some(path) } else { path.parent() };
    if let Some(folder) = target {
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
