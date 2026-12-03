//! Windows, displays and input state via Win32.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr::{null, null_mut};

use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::geom::{Point, Rect};
use crate::tree::WindowId;
use super::Desktops;
use crate::platform::{Display, WinState};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn from_wide(buf: &[u16]) -> String {
    String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())])
}

fn to_rect(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right, r.bottom)
}

pub fn displays() -> Vec<Display> {
    unsafe extern "system" fn callback(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let out = &mut *(data as *mut Vec<Display>);
        let mut info: MONITORINFOEXW = std::mem::zeroed();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // 8 = mirroring pseudo-display
        if GetMonitorInfoW(monitor, &mut info as *mut _ as *mut MONITORINFO) != 0 && info.monitorInfo.dwFlags & 8 == 0 {
            let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
            let mut mode: DEVMODEW = std::mem::zeroed();
            mode.dmSize = size_of::<DEVMODEW>() as u16;
            let has_mode = EnumDisplaySettingsW(info.szDevice.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode) != 0;
            out.push(Display {
                name: from_wide(&info.szDevice),
                bounds: to_rect(info.monitorInfo.rcMonitor),
                work_area: to_rect(info.monitorInfo.rcWork),
                scaling: dpi_x as f64 / 96.0,
                refresh_rate: if has_mode && mode.dmDisplayFrequency > 1 { mode.dmDisplayFrequency } else { 60 },
                primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            });
        }
        1
    }
    let mut out: Vec<Display> = Vec::new();
    unsafe { EnumDisplayMonitors(null_mut(), null(), Some(callback), &mut out as *mut _ as LPARAM) };
    out
}

/// All top-level windows, topmost first.
pub fn top_level_windows() -> Vec<WindowId> {
    unsafe extern "system" fn callback(hwnd: HWND, data: LPARAM) -> BOOL {
        (*(data as *mut Vec<WindowId>)).push(hwnd as WindowId);
        1
    }
    let mut out: Vec<WindowId> = Vec::new();
    unsafe { EnumWindows(Some(callback), &mut out as *mut _ as LPARAM) };
    out
}

pub fn rect(hwnd: WindowId) -> Option<Rect> {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    (unsafe { GetWindowRect(hwnd as HWND, &mut r) } != 0).then(|| to_rect(r))
}

fn style(hwnd: WindowId) -> u32 {
    unsafe { GetWindowLongW(hwnd as HWND, GWL_STYLE) as u32 }
}

fn ex_style(hwnd: WindowId) -> u32 {
    unsafe { GetWindowLongW(hwnd as HWND, GWL_EXSTYLE) as u32 }
}

pub fn class_name(hwnd: WindowId) -> String {
    let mut buf = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd as HWND, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..len.max(0) as usize])
}

fn cloaked(hwnd: WindowId) -> u32 {
    let mut value = 0u32;
    unsafe { DwmGetWindowAttribute(hwnd as HWND, DWMWA_CLOAKED as u32, &mut value as *mut _ as *mut _, 4) };
    value
}

/// Whether this is an application window the user can see on some virtual desktop.
pub fn is_top_level_visible(hwnd: WindowId, vd: &Desktops) -> bool {
    unsafe {
        if IsWindowVisible(hwnd as HWND) == 0 || hwnd as HWND != GetAncestor(hwnd as HWND, GA_ROOT) {
            return false;
        }
    }
    if style(hwnd) & WS_CHILD != 0 {
        return false;
    }
    let ex = ex_style(hwnd);
    if ex & WS_EX_TOOLWINDOW != 0 {
        return false;
    }
    let looks_like_app = ex & (WS_EX_APPWINDOW | WS_EX_WINDOWEDGE | WS_EX_ACCEPTFILES) != 0 || ex == WS_EX_TOPMOST || ex == 0;
    looks_like_app
        && match cloaked(hwnd) {
            0 => true,
            // Cloaked by the shell: still "visible" if that is only because it lives on another virtual desktop.
            DWM_CLOAKED_SHELL => !vd.is_on_current(hwnd),
            _ => false,
        }
}

/// A window that belongs to another one and has no taskbar button of its own: a dialog, a tool
/// palette, a "Save as" box. The system's own test for what is an application window.
pub fn is_dialog(hwnd: WindowId) -> bool {
    unsafe { !GetWindow(hwnd as HWND, GW_OWNER).is_null() && ex_style(hwnd) & WS_EX_APPWINDOW == 0 }
}

/// Position, state and topmost flag as the window manager sees them.
pub fn configuration(hwnd: WindowId, displays: &[Display]) -> Option<(Rect, WinState, bool)> {
    let mut placement: WINDOWPLACEMENT = unsafe { std::mem::zeroed() };
    placement.length = size_of::<WINDOWPLACEMENT>() as u32;
    if unsafe { GetWindowPlacement(hwnd as HWND, &mut placement) } == 0 {
        return None;
    }
    let position = rect(hwnd)?;
    let mut state = match placement.showCmd as i32 {
        x if x == SW_SHOWMAXIMIZED => WinState::Maximized,
        x if x == SW_SHOWMINIMIZED => WinState::Minimized,
        _ => WinState::Restored,
    };
    // E.g. a browser in fullscreen
    let close = |a: Rect, b: Rect| {
        (a.left - b.left).abs() <= 2 && (a.top - b.top).abs() <= 2 && (a.right - b.right).abs() <= 2 && (a.bottom - b.bottom).abs() <= 2
    };
    if state == WinState::Restored && displays.iter().any(|d| close(d.bounds, position)) {
        state = WinState::Maximized;
    }
    Some((position, state, ex_style(hwnd) & WS_EX_TOPMOST != 0))
}

/// The invisible resize borders around the visible frame.
pub fn frame_margins(hwnd: WindowId) -> Rect {
    cached(hwnd, |c| &mut c.margins, || {
        let mut frame = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        let hr = unsafe { DwmGetWindowAttribute(hwnd as HWND, DWMWA_EXTENDED_FRAME_BOUNDS as u32, &mut frame as *mut _ as *mut _, size_of::<RECT>() as u32) };
        match rect(hwnd) {
            Some(r) if hr == 0 => Rect::new(frame.left - r.left, frame.top - r.top, r.right - frame.right, r.bottom - frame.bottom),
            _ => Rect::default(),
        }
    })
}

/// The radius of the window's corners in unscaled pixels: 8, 4 or 0. Windows 11 rounds what has a
/// frame, unless it is maximised or its application asked for something else; before that, every
/// corner is square.
pub fn corner_radius(hwnd: WindowId) -> i32 {
    cached(hwnd, |c| &mut c.radius, || {
        if !has_rounded_corners() || unsafe { IsZoomed(hwnd as HWND) } != 0 {
            return 0;
        }
        // Documented for setting only, but answered; without an answer the system's own rule stands.
        let mut preference = DWMWCP_DEFAULT;
        unsafe { DwmGetWindowAttribute(hwnd as HWND, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &mut preference as *mut _ as *mut _, 4) };
        match preference {
            DWMWCP_DONOTROUND => 0,
            DWMWCP_ROUNDSMALL => 4,
            DWMWCP_ROUND => 8,
            _ if style(hwnd) & (WS_CAPTION | WS_THICKFRAME) != 0 => 8,
            _ => 0,
        }
    })
}

// ---- per-window facts that are expensive to query; dropped whenever the window changes ----

#[derive(Default)]
pub(super) struct Cached {
    style: Option<u32>,
    /// Asked of the window itself, which has to answer: by far the dearest.
    min_max: Option<(Option<Point>, Option<Point>)>,
    pub(super) pinned: Option<bool>,
    margins: Option<Rect>,
    radius: Option<i32>,
    title: Option<String>,
    // These never change during a window's life:
    can_access: Option<bool>,
    process_name: Option<String>,
    icon: Option<isize>,
}

thread_local! {
    static CACHE: RefCell<HashMap<WindowId, Cached>> = RefCell::new(HashMap::new());
}

pub(super) fn cached<T: Clone>(hwnd: WindowId, slot: fn(&mut Cached) -> &mut Option<T>, compute: impl FnOnce() -> T) -> T {
    if let Some(v) = CACHE.with_borrow_mut(|c| c.get_mut(&hwnd).and_then(|e| slot(e).clone())) {
        return v;
    }
    let v = compute(); // may pump messages; the cache must not be borrowed here
    CACHE.with_borrow_mut(|c| {
        if let Some(e) = c.get_mut(&hwnd) {
            *slot(e) = Some(v.clone());
        }
    });
    v
}

/// Starts caching facts about a window; its move and rename events are reported from now on.
pub fn track(hwnd: WindowId) {
    CACHE.with_borrow_mut(|c| _ = c.entry(hwnd).or_default());
}

pub(super) fn is_tracked(hwnd: WindowId) -> bool {
    // Assume yes in the (never observed) case that the cache is busy.
    CACHE.with(|c| c.try_borrow().map_or(true, |c| c.contains_key(&hwnd)))
}

impl Cached {
    /// Everything but what lasts a window's life.
    fn clear(&mut self) {
        (self.style, self.min_max, self.pinned, self.margins, self.title) = (None, None, None, None, None);
    }
}

/// Call when the window has changed (it was shown, restored, dropped somewhere, something else moved
/// it): everything about it is queried afresh.
pub fn invalidate(hwnd: WindowId) {
    CACHE.with_borrow_mut(|c| {
        if let Some(e) = c.get_mut(&hwnd) {
            e.clear();
        }
    });
}

/// The displays changed, and with them possibly the scale of every window.
pub fn invalidate_all() {
    CACHE.with_borrow_mut(|c| c.values_mut().for_each(Cached::clear));
}

/// The periodic check, for what changes without an event. The style is read again, which costs
/// nothing; the size limits, which the window itself has to be asked for, only if the style changed.
/// Asking every window every time made each of them answer several times a second for nothing.
/// Whether it is pinned takes two calls into the shell (0.15 ms a window): only when `pins` says so.
pub fn revalidate(hwnd: WindowId, pins: bool) {
    CACHE.with_borrow_mut(|c| {
        if let Some(e) = c.get_mut(&hwnd) {
            let now = style(hwnd);
            if e.style.is_some_and(|before| before != now) {
                e.clear();
            }
            (e.style, e.margins, e.title) = (Some(now), None, None);
            if pins {
                e.pinned = None;
            }
        }
    });
}

/// The window was given a new title.
pub(super) fn retitled(hwnd: WindowId) {
    CACHE.with(|c| {
        if let Ok(mut c) = c.try_borrow_mut() {
            if let Some(e) = c.get_mut(&hwnd) {
                e.title = None;
            }
        }
    });
}

pub fn forget(hwnd: WindowId) {
    CACHE.with_borrow_mut(|c| c.remove(&hwnd));
}

/// Whether the window is one of ours.
pub(super) fn is_own(hwnd: WindowId) -> bool {
    process_id(hwnd) == unsafe { GetCurrentProcessId() }
}

fn process_id(hwnd: WindowId) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd as HWND, &mut pid) };
    pid
}

/// False for windows of elevated processes when we are not elevated: those cannot be moved.
fn can_access(hwnd: WindowId) -> bool {
    cached(hwnd, |c| &mut c.can_access, || unsafe {
        let process = OpenProcess(PROCESS_QUERY_INFORMATION, 0, process_id(hwnd));
        !process.is_null() && CloseHandle(process) != 0
    })
}

fn has_style(hwnd: WindowId, flag: u32) -> bool {
    cached(hwnd, |c| &mut c.style, || style(hwnd)) & flag != 0 && can_access(hwnd)
}

pub fn can_resize(hwnd: WindowId) -> bool {
    has_style(hwnd, WS_SIZEBOX)
}

pub fn can_move(hwnd: WindowId) -> bool {
    can_access(hwnd)
}

pub fn can_minimize(hwnd: WindowId) -> bool {
    has_style(hwnd, WS_MINIMIZEBOX)
}

fn min_max_size(hwnd: WindowId) -> (Option<Point>, Option<Point>) {
    cached(hwnd, |c| &mut c.min_max, || {
        if !can_resize(hwnd) {
            let size = rect(hwnd).map(|r| r.size());
            return (size, size);
        }
        let mut info: MINMAXINFO = unsafe { std::mem::zeroed() };
        info.ptMaxTrackSize = POINT { x: i32::MAX, y: i32::MAX };
        let mut result = 1usize;
        let sent = unsafe {
            SendMessageTimeoutW(hwnd as HWND, WM_GETMINMAXINFO, 0, &mut info as *mut _ as LPARAM, SMTO_NORMAL | SMTO_ABORTIFHUNG, 200, &mut result)
        };
        // An application that processes WM_GETMINMAXINFO returns 0.
        if sent == 0 || result != 0 {
            return (None, None);
        }
        let (min, max) = (info.ptMinTrackSize, info.ptMaxTrackSize);
        (
            (min.x != 0 && min.y != 0).then(|| Point::new(min.x, min.y)),
            (max.x != i32::MAX && max.y != i32::MAX).then(|| Point::new(max.x, max.y)),
        )
    })
}

pub fn min_size(hwnd: WindowId) -> Option<Point> {
    min_max_size(hwnd).0
}

pub fn max_size(hwnd: WindowId) -> Option<Point> {
    min_max_size(hwnd).1
}

/// Executable name without extension, e.g. `notepad`.
pub fn process_name(hwnd: WindowId) -> String {
    cached(hwnd, |c| &mut c.process_name, || {
        let name = exe_name(hwnd);
        if name == "ApplicationFrameHost" && class_name(hwnd) == "ApplicationFrameWindow" {
            // UWP apps are hosted; the real process owns the CoreWindow child.
            let child = unsafe { FindWindowExW(hwnd as HWND, null_mut(), wide("Windows.UI.Core.CoreWindow").as_ptr(), null()) };
            if !child.is_null() {
                return exe_name(child as WindowId);
            }
        }
        name
    })
}

fn exe_name(hwnd: WindowId) -> String {
    std::path::Path::new(&exe_path(hwnd)).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Window classes of game engines (Unity, Unreal, Godot's "Engine", Source, CryEngine), of the
/// libraries games open their windows with (SDL, GLFW, LWJGL) and of Blender.
const GAME_CLASSES: &[&str] = &["UnityWndClass", "UnrealWindow", "Engine", "Valve001", "CryENGINE", "SDL_app", "GLFW30", "LWJGL", "GHOST_WindowClass"];
/// Where the game stores install to, in lower case.
const GAME_FOLDERS: &[&str] = &["\\steamapps\\common\\", "\\epic games\\", "\\xboxgames\\", "\\gog games\\", "\\gog galaxy\\games\\", "\\riot games\\", "\\ubisoft game launcher\\games\\", "\\origin games\\", "\\ea games\\"];
/// What is in those folders, or on Windows' list of games, without being one: the launchers, parts
/// of Windows, and Java, which runs much besides games.
const NOT_GAMES: &[&str] = &["\\epic games\\launcher\\", "\\riot games\\riot client\\", "\\windows\\system32\\", "\\windows\\syswow64\\", "\\java.exe", "\\javaw.exe"];

/// Steam's own window is made with a library games use (its class is SDL_app), and is no game.
const LAUNCHERS: &[&str] = &["\\steamwebhelper.exe", "\\steam.exe"];

/// A game or a program that renders in 3D, as far as can be told from outside: by the class of its
/// window, by the folder its executable is in, or because Windows itself has it down as a game.
pub fn is_game(hwnd: WindowId) -> bool {
    looks_like_game(&class_name(hwnd), &exe_path(hwnd), &known_games())
}

fn looks_like_game(class: &str, path: &str, known: &[String]) -> bool {
    let path = path.to_lowercase();
    // The class of a window is proof on its own: Java opens a game's window with LWJGL or GLFW.
    let game = GAME_CLASSES.contains(&class) || !NOT_GAMES.iter().any(|part| path.contains(part)) && (GAME_FOLDERS.iter().any(|folder| path.contains(folder)) || known.contains(&path));
    game && !LAUNCHERS.iter().any(|exe| path.ends_with(exe))
}

/// The executables Windows has noted as games, for the Game Bar and Game Mode: full paths in lower case.
fn known_games() -> Vec<String> {
    let mut games = Vec::new();
    unsafe {
        let mut children = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, wide("System\\GameConfigStore\\Children").as_ptr(), 0, KEY_READ, &mut children) != 0 {
            return games;
        }
        for index in 0.. {
            let (mut name, mut length) = ([0u16; 64], 64u32);
            if RegEnumKeyExW(children, index, name.as_mut_ptr(), &mut length, null(), null_mut(), null_mut(), null_mut()) != 0 {
                break;
            }
            let (mut path, mut size) = ([0u16; 1024], 2048u32);
            if RegGetValueW(children, name.as_ptr(), wide("MatchedExeFullPath").as_ptr(), RRF_RT_REG_SZ, null_mut(), path.as_mut_ptr() as *mut _, &mut size) == 0 {
                let end = path.iter().position(|&c| c == 0).unwrap_or(path.len());
                games.push(String::from_utf16_lossy(&path[..end]).to_lowercase());
            }
        }
        RegCloseKey(children);
    }
    games
}

fn exe_path(hwnd: WindowId) -> String {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id(hwnd));
        if process.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len) != 0;
        CloseHandle(process);
        if !ok {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

/// The window's small icon (an HICON), or 0. Asked once: windows that are busy get none.
pub(super) fn icon(hwnd: WindowId) -> isize {
    cached(hwnd, |c| &mut c.icon, || unsafe {
        let mut icon = 0usize;
        // ICON_SMALL2 = 2: the icon the taskbar shows
        SendMessageTimeoutW(hwnd as HWND, WM_GETICON, 2, 0, SMTO_ABORTIFHUNG, 50, &mut icon);
        if icon == 0 {
            icon = GetClassLongPtrW(hwnd as HWND, GCLP_HICONSM);
        }
        if icon == 0 {
            icon = GetClassLongPtrW(hwnd as HWND, GCLP_HICON);
        }
        icon as isize
    })
}

pub fn title(hwnd: WindowId) -> String {
    cached(hwnd, |c| &mut c.title, || {
        let mut buf = [0u16; 256];
        let len = unsafe { GetWindowTextW(hwnd as HWND, buf.as_mut_ptr(), buf.len() as i32) };
        String::from_utf16_lossy(&buf[..len.max(0) as usize])
    })
}

/// The system accent colour as 0xRRGGBB, if the system tells.
pub fn accent_color() -> Option<u32> {
    // The colour chosen in Settings (stored as 0xAABBGGRR); the colorization colour is only a blend of it.
    if let Some(abgr) = registry_flag("Software\\Microsoft\\Windows\\DWM", "AccentColor") {
        return Some((abgr & 0xFF) << 16 | abgr & 0xFF00 | abgr >> 16 & 0xFF);
    }
    let (mut color, mut opaque) = (0u32, 0);
    (unsafe { DwmGetColorizationColor(&mut color, &mut opaque) } == 0).then_some(color & 0xFFFFFF)
}

/// Whether the user's profile has windows snap to the edges of the screen (Settings, Multitasking):
/// it does unless it says otherwise.
pub fn wants_snap() -> bool {
    let (mut text, mut size) = ([0u16; 8], 16u32);
    let status = unsafe { RegGetValueW(HKEY_CURRENT_USER, wide("Control Panel\\Desktop").as_ptr(), wide("WindowArrangementActive").as_ptr(), RRF_RT_REG_SZ, null_mut(), text.as_mut_ptr() as *mut _, &mut size) };
    !(status == 0 && text[0] == b'0' as u16)
}

fn registry_flag(key: &str, value: &str) -> Option<u32> {
    let (mut data, mut size) = (0u32, 4u32);
    let status = unsafe { RegGetValueW(HKEY_CURRENT_USER, wide(key).as_ptr(), wide(value).as_ptr(), RRF_RT_REG_DWORD, null_mut(), &mut data as *mut _ as *mut _, &mut size) };
    (status == 0).then_some(data)
}

/// The system's text size setting (Accessibility > Text size), 1.0 to 2.25.
pub fn text_scale() -> f64 {
    registry_flag("Software\\Microsoft\\Accessibility", "TextScaleFactor").map_or(1.0, |percent| percent.clamp(100, 225) as f64 / 100.0)
}

/// Windows 11 rounds window corners.
pub fn has_rounded_corners() -> bool {
    super::desktops::os_build() >= 22000
}

/// Whether the taskbar is light: it follows the system's mode, not that of applications.
pub fn is_taskbar_light() -> bool {
    registry_flag("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize", "SystemUsesLightTheme") == Some(1)
}

pub fn is_dark_mode() -> bool {
    registry_flag("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize", "AppsUseLightTheme") == Some(0)
}

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

/// Whether we start with Windows.
pub fn is_autostart_enabled() -> bool {
    let mut size = 0u32;
    unsafe { RegGetValueW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), wide("Tiler").as_ptr(), RRF_RT_REG_SZ, null_mut(), null_mut(), &mut size) == 0 }
}

pub fn set_autostart(enable: bool) {
    let (key, name) = (wide(RUN_KEY), wide("Tiler"));
    unsafe {
        if enable {
            let exe = wide(&format!("\"{}\"", std::env::current_exe().unwrap_or_default().display()));
            RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_SZ, exe.as_ptr() as *const _, (exe.len() * 2) as u32);
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr());
        }
    }
}

// ---- actions ----

pub fn close(hwnd: WindowId) {
    unsafe { PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0) };
}


pub fn set_position(hwnd: WindowId, r: Rect) -> bool {
    let mut flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
    if !can_resize(hwnd) {
        flags |= SWP_NOSIZE;
    }
    if !can_move(hwnd) {
        flags |= SWP_NOMOVE;
    }
    unsafe { SetWindowPos(hwnd as HWND, null_mut(), r.left, r.top, r.width(), r.height(), flags) != 0 }
}

pub fn set_state(hwnd: WindowId, state: WinState) {
    let cmd = match state {
        WinState::Minimized => SW_SHOWMINNOACTIVE,
        WinState::Maximized => SW_MAXIMIZE,
        WinState::Restored => SW_SHOWNOACTIVATE,
    };
    unsafe { ShowWindow(hwnd as HWND, cmd) };
}

pub fn send_to_back(hwnd: WindowId) {
    unsafe { SetWindowPos(hwnd as HWND, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE) };
}

pub fn foreground() -> WindowId {
    unsafe { GetAncestor(GetForegroundWindow(), GA_ROOT) as WindowId }
}

/// Marks the key presses we inject, so that our own keyboard hook can tell them from the user's.
pub(super) const OWN_INPUT: usize = 0x7469_6C72;

/// SetForegroundWindow, working around the foreground lock when necessary.
pub fn force_activate(hwnd: WindowId) -> bool {
    if unsafe { SetForegroundWindow(hwnd as HWND) } != 0 {
        return true;
    }
    // On a helper thread, so that our own input queue is never attached to another application's;
    // and not waited for forever, because that application may hang.
    let (done, result) = std::sync::mpsc::channel();
    std::thread::spawn(move || unsafe {
        let mut msg: MSG = std::mem::zeroed();
        PeekMessageW(&mut msg, -1isize as HWND, 0, 0, PM_NOREMOVE); // creates the message queue
        let (thread, foreground) = (GetCurrentThreadId(), GetWindowThreadProcessId(GetForegroundWindow(), null_mut()));
        if AttachThreadInput(thread, foreground, 1) == 0 {
            return;
        }
        let mut focused = SetForegroundWindow(hwnd as HWND) != 0;
        if !focused {
            // Simulate two Alt keypresses to disable the lock.
            let key = |flags| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_MENU, wScan: 0, dwFlags: KEYEVENTF_EXTENDEDKEY | flags, time: 0, dwExtraInfo: OWN_INPUT } },
            };
            let inputs = [key(0), key(KEYEVENTF_KEYUP), key(0), key(KEYEVENTF_KEYUP)];
            SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32);
            focused = SetForegroundWindow(hwnd as HWND) != 0;
        }
        AttachThreadInput(thread, foreground, 0);
        let _ = done.send(focused);
    });
    result.recv_timeout(std::time::Duration::from_millis(500)).unwrap_or(false)
}

pub fn cursor() -> Point {
    let mut pt = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut pt) };
    Point::new(pt.x, pt.y)
}

/// Confines the cursor to `area`, or frees it.
pub fn clip_cursor(area: Option<Rect>) {
    let rect = area.map(|r| RECT { left: r.left, top: r.top, right: r.right, bottom: r.bottom });
    unsafe { ClipCursor(rect.as_ref().map_or(null(), |r| r as *const RECT)) };
}

pub fn is_shift_down() -> bool {
    unsafe { GetAsyncKeyState(VK_SHIFT as i32) < 0 }
}

pub fn is_left_button_down() -> bool {
    // The physical button that does the left button's work: the right one, where they are swapped.
    unsafe { GetAsyncKeyState(if GetSystemMetrics(SM_SWAPBUTTON) != 0 { VK_RBUTTON } else { VK_LBUTTON } as i32) < 0 }
}

pub fn is_ctrl_down() -> bool {
    unsafe { GetAsyncKeyState(VK_CONTROL as i32) < 0 }
}

pub fn beep() {
    unsafe { MessageBeep(MB_OK) };
}

#[cfg(test)]
mod tests {
    use super::looks_like_game;

    #[test]
    fn games_are_told_by_window_class_folder_or_windows() {
        let known = [r"d:\elsewhere\game.exe".to_string(), r"c:\windows\system32\perfmon.exe".to_string(), r"c:\java\bin\javaw.exe".to_string()];
        assert!(looks_like_game("UnityWndClass", r"C:\Tools\thing.exe", &[]));
        assert!(looks_like_game("SomeClassOfItsOwn", r"D:\SteamLibrary\steamapps\common\Game\bin\game.exe", &[]));
        assert!(looks_like_game("SomeClassOfItsOwn", r"D:\Elsewhere\Game.exe", &known));
        // A launcher is not a game, nor is everything Windows took for one; a Java game is told by its window.
        assert!(!looks_like_game("Chrome_WidgetWin_1", r"C:\Program Files\Epic Games\Launcher\Portal\Binaries\Win64\EpicGamesLauncher.exe", &[]));
        assert!(!looks_like_game("MMCMainFrame", r"C:\Windows\System32\perfmon.exe", &known));
        assert!(!looks_like_game("SunAwtFrame", r"C:\Java\bin\javaw.exe", &known) && looks_like_game("GLFW30", r"C:\Java\bin\javaw.exe", &known));
        assert!(!looks_like_game("Chrome_WidgetWin_1", r"C:\Program Files\Google\Chrome\Application\chrome.exe", &known));
        assert!(!looks_like_game("", "", &known));
        // Steam itself: its window is of a class that games have.
        assert!(!looks_like_game("SDL_app", r"C:\Program Files (x86)\Steam\bin\cef\cef.win7x64\steamwebhelper.exe", &[]) && looks_like_game("SDL_app", r"D:\Games\thing.exe", &[]));
    }
}
