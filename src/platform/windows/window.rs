//! Windows, displays and input state via Win32.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ptr::{null, null_mut};
use std::rc::Rc;
use std::time::{Duration, Instant};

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

use tiny_skia::{IntSize, Pixmap};

use crate::geom::{Point, Rect};
use crate::tree::WindowId;
use super::overlay::Bitmap;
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
        let (out, names) = &mut *(data as *mut (Vec<Display>, HashMap<String, String>));
        let mut info: MONITORINFOEXW = std::mem::zeroed();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // 8 = mirroring pseudo-display
        if GetMonitorInfoW(monitor, &mut info as *mut _ as *mut MONITORINFO) != 0 && info.monitorInfo.dwFlags & 8 == 0 {
            let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
            let mut mode: DEVMODEW = std::mem::zeroed();
            mode.dmSize = size_of::<DEVMODEW>() as u16;
            let has_mode = EnumDisplaySettingsW(info.szDevice.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode) != 0;
            // The monitor on this output, by its device interface path, which outlasts restarts and
            // reconnecting as the device name does not.
            let mut device: DISPLAY_DEVICEW = std::mem::zeroed();
            device.cb = size_of::<DISPLAY_DEVICEW>() as u32;
            let path = (EnumDisplayDevicesW(info.szDevice.as_ptr(), 0, &mut device, EDD_GET_DEVICE_INTERFACE_NAME) != 0).then(|| from_wide(&device.DeviceID));
            let id = path.filter(|path| !path.is_empty()).unwrap_or_else(|| from_wide(&info.szDevice));
            out.push(Display {
                label: names.get(&id.to_lowercase()).cloned().unwrap_or_default(),
                id,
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
    let mut out = (Vec::new(), monitor_names());
    unsafe { EnumDisplayMonitors(null_mut(), null(), Some(callback), &mut out as *mut _ as LPARAM) };
    out.0
}

/// The monitors' own names, as they report them, by their device interface paths in lower case.
fn monitor_names() -> HashMap<String, String> {
    use windows_sys::Win32::Devices::Display::*;
    let mut names = HashMap::new();
    unsafe {
        let (mut paths, mut modes) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) != 0 {
            return names;
        }
        let (mut path_info, mut mode_info) = (vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize], vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize]);
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths, path_info.as_mut_ptr(), &mut modes, mode_info.as_mut_ptr(), null_mut()) != 0 {
            return names;
        }
        for path in path_info.iter().take(paths as usize) {
            let mut target: DISPLAYCONFIG_TARGET_DEVICE_NAME = std::mem::zeroed();
            target.header = DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32, adapterId: path.targetInfo.adapterId, id: path.targetInfo.id };
            if DisplayConfigGetDeviceInfo(&mut target.header) == 0 {
                names.insert(from_wide(&target.monitorDevicePath).to_lowercase(), from_wide(&target.monitorFriendlyDeviceName));
            }
        }
    }
    names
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
    cached(hwnd, |c| &mut c.class_name, || raw_class_name(hwnd))
}

fn raw_class_name(hwnd: WindowId) -> String {
    let mut buf = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd as HWND, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..len.max(0) as usize])
}

/// Windows shell surfaces and tiler's own UI windows that should never be tracked or tiled.
const IGNORED_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Windows.UI.Core.CoreWindow",
    "XamlExplorerHostIslandWindow",
    "ForegroundStaging",
    "MultitaskingViewFrame",
    "TaskListThumbnailWnd",
    "TilerSettings",
    "TilerOverlay",
    "TilerMessageWindow",
    "TilerPicker",
];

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
    if ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0 {
        return false;
    }
    let looks_like_app = ex & (WS_EX_APPWINDOW | WS_EX_WINDOWEDGE | WS_EX_ACCEPTFILES) != 0 || ex == WS_EX_TOPMOST || ex == 0;
    if !looks_like_app {
        return false;
    }
    if IGNORED_CLASSES.contains(&class_name(hwnd).as_str()) {
        return false;
    }
    // Skip zero-sized invisible helper windows (unless minimized, where GetWindowRect may be offscreen).
    if unsafe { IsIconic(hwnd as HWND) } == 0 && rect(hwnd).is_some_and(|r| r.width() <= 0 || r.height() <= 0) {
        return false;
    }
    match cloaked(hwnd) {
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
    // E.g. a browser or game in fullscreen. When the taskbar is auto-hidden (`work_area == bounds`),
    // a normal titled window tiled full-screen with 0px padding must not be mistaken for fullscreen.
    let close = |a: Rect, b: Rect| {
        (a.left - b.left).abs() <= 2 && (a.top - b.top).abs() <= 2 && (a.right - b.right).abs() <= 2 && (a.bottom - b.bottom).abs() <= 2
    };
    let borderless = style(hwnd) & WS_CAPTION == 0;
    if state == WinState::Restored && displays.iter().any(|d| close(d.bounds, position) && (borderless || !close(d.work_area, d.bounds))) {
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

/// The property a window carries while tiler keeps its corners square: the preference it had, plus one.
const HAD_CORNERS: &str = "TilerCorners";

thread_local! {
    static SQUARED: RefCell<HashSet<WindowId>> = RefCell::new(HashSet::new());
}

/// These windows get square corners, as the system gives the windows it snaps, and those that had
/// them from here before and are not among them get back what they had. Each keeps that in a property
/// of its own, so that it gets it back also after a run that was ended without the chance to.
pub fn square_corners(tiled: &HashSet<WindowId>) {
    // Before Windows 11, every corner is square already.
    if !has_rounded_corners() {
        return;
    }
    SQUARED.with_borrow_mut(|squared| {
        if squared != tiled {
            // Then the outline is drawn round the corners the window has now (see `corner_radius`).
            for (from, to, square) in [(&*squared, tiled, false), (tiled, &*squared, true)] {
                for &hwnd in from.difference(to) {
                    set_square(hwnd, square);
                    invalidate(hwnd);
                }
            }
            squared.clone_from(tiled);
        }
    });
}

/// Gives every window tiler squared what it had: at the end, and at the start for a run that ended
/// without the chance to.
pub(super) fn unsquare_all() {
    top_level_windows().into_iter().for_each(|hwnd| set_square(hwnd, false));
}

fn set_square(hwnd: WindowId, square: bool) {
    let name = wide(HAD_CORNERS);
    let set = |preference: DWM_WINDOW_CORNER_PREFERENCE| unsafe { DwmSetWindowAttribute(hwnd as HWND, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &preference as *const _ as *const _, 4) };
    unsafe {
        let had = GetPropW(hwnd as HWND, name.as_ptr()) as isize as i32;
        if square && had == 0 {
            let mut preference = DWMWCP_DEFAULT;
            DwmGetWindowAttribute(hwnd as HWND, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &mut preference as *mut _ as *mut _, 4);
            // Only once what it had is kept: what is not kept cannot be given back.
            if SetPropW(hwnd as HWND, name.as_ptr(), (preference + 1) as isize as HANDLE) != 0 {
                set(DWMWCP_DONOTROUND);
            }
        } else if !square && had != 0 {
            set(had - 1);
            RemovePropW(hwnd as HWND, name.as_ptr());
        }
    }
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
    // These never change during a window's life:
    can_access: Option<bool>,
    process_name: Option<String>,
    class_name: Option<String>,
    is_game: Option<bool>,
    /// The small icon and the large one, as pictures.
    icon: Option<Option<Rc<Pixmap>>>,
    big_icon: Option<Option<Rc<Pixmap>>>,
}

thread_local! {
    static CACHE: RefCell<HashMap<WindowId, Cached>> = RefCell::new(HashMap::new());
}

pub(super) fn cached<T: Clone>(hwnd: WindowId, field: fn(&mut Cached) -> &mut Option<T>, compute: impl FnOnce() -> T) -> T {
    if let Some(v) = CACHE.with_borrow_mut(|c| c.get_mut(&hwnd).and_then(|e| field(e).clone())) {
        return v;
    }
    let v = compute(); // may pump messages; the cache must not be borrowed here
    CACHE.with_borrow_mut(|c| {
        if let Some(e) = c.get_mut(&hwnd) {
            *field(e) = Some(v.clone());
        }
    });
    v
}

/// Starts caching facts about a window; its move events are reported from now on.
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
        (self.style, self.min_max, self.pinned, self.margins, self.radius) = (None, None, None, None, None);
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
            e.style = Some(now);
            if pins {
                e.pinned = None;
            }
        }
    });
}

pub fn forget(hwnd: WindowId) {
    CACHE.with_borrow_mut(|c| c.remove(&hwnd));
}

/// Whether the window is one of ours.
pub fn is_own(hwnd: WindowId) -> bool {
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

thread_local! {
    /// Cached Windows GameConfigStore executable paths, refreshed at most once a minute.
    static KNOWN_GAMES: RefCell<Option<(Instant, HashSet<String>)>> = const { RefCell::new(None) };
}

/// A game or a program that renders in 3D, as far as can be told from outside: by the class of its
/// window, by the folder its executable is in, or because Windows itself has it down as a game.
pub fn is_game(hwnd: WindowId) -> bool {
    cached(hwnd, |c| &mut c.is_game, || {
        let class = class_name(hwnd);
        let path = exe_path(hwnd);
        KNOWN_GAMES.with_borrow_mut(|slot| {
            let stale = slot.as_ref().is_none_or(|(at, _)| at.elapsed() >= Duration::from_secs(60));
            if stale {
                *slot = Some((Instant::now(), known_games()));
            }
            looks_like_game(&class, &path, &slot.as_ref().unwrap().1)
        })
    })
}

fn looks_like_game(class: &str, path: &str, known: &HashSet<String>) -> bool {
    let path = path.to_lowercase();
    // The class of a window is proof on its own: Java opens a game's window with LWJGL or GLFW.
    let game = GAME_CLASSES.contains(&class) || !NOT_GAMES.iter().any(|part| path.contains(part)) && (GAME_FOLDERS.iter().any(|folder| path.contains(folder)) || known.contains(&path));
    game && !LAUNCHERS.iter().any(|exe| path.ends_with(exe))
}

/// The executables Windows has noted as games, for the Game Bar and Game Mode: full paths in lower case.
fn known_games() -> HashSet<String> {
    let mut games = HashSet::new();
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
                games.insert(String::from_utf16_lossy(&path[..end]).to_lowercase());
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

/// The window's small icon (an HICON), or 0: windows that are busy get none.
fn icon(hwnd: WindowId) -> isize {
    unsafe {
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
    }
}

/// The window's large icon, or its small one if it has none.
fn big_icon(hwnd: WindowId) -> isize {
    let big = unsafe {
        let mut icon = 0usize;
        // ICON_BIG = 1
        SendMessageTimeoutW(hwnd as HWND, WM_GETICON, 1, 0, SMTO_ABORTIFHUNG, 50, &mut icon);
        if icon == 0 {
            icon = GetClassLongPtrW(hwnd as HWND, GCLP_HICON);
        }
        icon as isize
    };
    if big != 0 { big } else { icon(hwnd) }
}

/// The window's small icon or its large one, as a picture at the icon's own size (premultiplied
/// RGBA). Made once: the icon is asked of the window, and a window that is busy gets none.
pub fn icon_image(hwnd: WindowId, big: bool) -> Option<Rc<Pixmap>> {
    if big { cached(hwnd, |c| &mut c.big_icon, || picture(big_icon(hwnd))) } else { cached(hwnd, |c| &mut c.icon, || picture(icon(hwnd))) }
}

/// What an icon draws, at its own size.
fn picture(icon: isize) -> Option<Rc<Pixmap>> {
    let own = unsafe {
        let mut info: ICONINFO = std::mem::zeroed();
        if icon == 0 || GetIconInfo(icon as HICON, &mut info) == 0 {
            return None;
        }
        let mut bitmap: BITMAP = std::mem::zeroed();
        GetObjectW(if info.hbmColor.is_null() { info.hbmMask } else { info.hbmColor } as HGDIOBJ, size_of::<BITMAP>() as i32, &mut bitmap as *mut BITMAP as *mut _);
        DeleteObject(info.hbmColor as HGDIOBJ);
        DeleteObject(info.hbmMask as HGDIOBJ);
        bitmap.bmWidth.clamp(1, 256)
    };
    let mut side = Bitmap::new(own, own)?;
    unsafe {
        DrawIconEx(side.dc, 0, 0, icon as HICON, own, own, 0, null_mut(), DI_NORMAL);
        GdiFlush();
    }
    // Blue comes first in the system's bitmaps. Icons without an alpha channel leave alpha at zero:
    // what they drew is opaque.
    let rgba = side.pixels().as_chunks::<4>().0.iter().flat_map(|&[blue, green, red, alpha]| [red, green, blue, if alpha == 0 && [red, green, blue] != [0; 3] { 255 } else { alpha }]).collect();
    Pixmap::from_vec(rgba, IntSize::from_wh(own as u32, own as u32)?).map(Rc::new)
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

/// Windows 11 rounds window corners.
pub fn has_rounded_corners() -> bool {
    super::desktops::os_build() >= 22000
}

/// The system's font for text, or its monospaced one: what a look uses where the theme names none.
pub fn font_family(mono: bool) -> &'static str {
    match (mono, has_rounded_corners()) {
        (true, true) => "Cascadia Mono",
        (true, false) => "Consolas",
        (false, true) => "Segoe UI Variable Text",
        (false, false) => "Segoe UI",
    }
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

/// How tiler places a window: not raised, not activated, and its size or place left as they are where
/// it cannot be given others.
fn placing(hwnd: WindowId) -> u32 {
    let mut flags = SWP_NOZORDER | SWP_NOACTIVATE;
    if !can_resize(hwnd) {
        flags |= SWP_NOSIZE;
    }
    if !can_move(hwnd) {
        flags |= SWP_NOMOVE;
    }
    flags
}

pub fn set_position(hwnd: WindowId, r: Rect) -> bool {
    unsafe { SetWindowPos(hwnd as HWND, null_mut(), r.left, r.top, r.width(), r.height(), placing(hwnd) | SWP_ASYNCWINDOWPOS) != 0 }
}

/// Moves windows all at once, as one change of the screen: the window manager gives them their new
/// rectangles together, once every one of them has agreed to its own, so that no seam between two of
/// them ever opens or overlaps. That waits for their programs to answer. One that does not answer
/// within 30 ms (hung, or just busy) is moved as `set_position` moves it, so that it holds up neither
/// the others nor the drag, and so is every one if the system will not batch them.
pub fn set_positions(moves: &[(WindowId, Rect)]) {
    let busy = |hwnd: WindowId| unsafe { SendMessageTimeoutW(hwnd as HWND, WM_NULL, 0, 0, SMTO_ABORTIFHUNG, 30, null_mut()) } == 0;
    let (slow, answering): (Vec<_>, Vec<_>) = moves.iter().partition(|&&(hwnd, _)| busy(hwnd));
    slow.into_iter().for_each(|&(hwnd, r)| _ = set_position(hwnd, r));
    unsafe {
        let mut batch = BeginDeferWindowPos(answering.len() as i32);
        for &&(hwnd, r) in &answering {
            if !batch.is_null() {
                batch = DeferWindowPos(batch, hwnd as HWND, null_mut(), r.left, r.top, r.width(), r.height(), placing(hwnd));
            }
        }
        if batch.is_null() || EndDeferWindowPos(batch) == 0 {
            answering.into_iter().for_each(|&(hwnd, r)| _ = set_position(hwnd, r));
        }
    }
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
            BringWindowToTop(hwnd as HWND);
            focused = SetForegroundWindow(hwnd as HWND) != 0;
        }
        if !focused {
            // Left Alt masked with unassigned VK 0xE8 unlocks SetForegroundWindow without triggering
            // app menu bars or synthesizing Right Alt / AltGr on European keyboard layouts.
            let key = |vk: u16, flags: u32| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: OWN_INPUT } },
            };
            let inputs = [key(VK_MENU, 0), key(0xE8, 0), key(0xE8, KEYEVENTF_KEYUP), key(VK_MENU, KEYEVENTF_KEYUP)];
            SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32);
            focused = SetForegroundWindow(hwnd as HWND) != 0;
        }
        AttachThreadInput(thread, foreground, 0);
        let _ = done.send(focused);
    });
    result.recv_timeout(std::time::Duration::from_millis(500)).unwrap_or(false)
}

/// Where the cursor is; while another desktop has the input (see `has_input`), where it was last.
pub fn cursor() -> Point {
    thread_local!(static LAST: std::cell::Cell<Point> = std::cell::Cell::default());
    let mut pt = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut pt) } != 0 {
        LAST.set(Point::new(pt.x, pt.y));
    }
    LAST.get()
}

/// Whether this desktop has the input: not while the lock screen or a secure desktop has it, and then
/// the cursor cannot be read.
pub fn has_input() -> bool {
    unsafe { GetCursorPos(&mut POINT { x: 0, y: 0 }) != 0 }
}

/// Confines the cursor to `area`, or frees it.
pub fn clip_cursor(area: Option<Rect>) {
    let rect = area.map(|r| RECT { left: r.left, top: r.top, right: r.right, bottom: r.bottom });
    unsafe { ClipCursor(rect.as_ref().map_or(null(), |r| r as *const RECT)) };
}

pub fn is_shift_down() -> bool {
    unsafe { GetAsyncKeyState(VK_SHIFT as i32) < 0 }
}

pub fn is_ctrl_down() -> bool {
    unsafe { GetAsyncKeyState(VK_CONTROL as i32) < 0 }
}

pub fn beep() {
    unsafe { MessageBeep(MB_OK) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    #[test]
    fn games_are_told_by_window_class_folder_or_windows() {
        let empty = HashSet::new();
        let known: HashSet<String> = [r"d:\elsewhere\game.exe".to_string(), r"c:\windows\system32\perfmon.exe".to_string(), r"c:\java\bin\javaw.exe".to_string()].into_iter().collect();
        assert!(looks_like_game("UnityWndClass", r"C:\Tools\thing.exe", &empty));
        assert!(looks_like_game("SomeClassOfItsOwn", r"D:\SteamLibrary\steamapps\common\Game\bin\game.exe", &empty));
        assert!(looks_like_game("SomeClassOfItsOwn", r"D:\Elsewhere\Game.exe", &known));
        // A launcher is not a game, nor is everything Windows took for one; a Java game is told by its window.
        assert!(!looks_like_game("Chrome_WidgetWin_1", r"C:\Program Files\Epic Games\Launcher\Portal\Binaries\Win64\EpicGamesLauncher.exe", &empty));
        assert!(!looks_like_game("MMCMainFrame", r"C:\Windows\System32\perfmon.exe", &known));
        assert!(!looks_like_game("SunAwtFrame", r"C:\Java\bin\javaw.exe", &known) && looks_like_game("GLFW30", r"C:\Java\bin\javaw.exe", &known));
        assert!(!looks_like_game("Chrome_WidgetWin_1", r"C:\Program Files\Google\Chrome\Application\chrome.exe", &known));
        assert!(!looks_like_game("", "", &known));
        // Steam itself: its window is of a class that games have.
        assert!(!looks_like_game("SDL_app", r"C:\Program Files (x86)\Steam\bin\cef\cef.win7x64\steamwebhelper.exe", &empty) && looks_like_game("SDL_app", r"D:\Games\thing.exe", &empty));
    }
    /// A window whose program is busy for a while (here half a second, far short of what makes the
    /// system call it hung) holds up neither the update nor the windows that answer: it is moved by
    /// itself, once its program gets round to it.
    #[test]
    fn a_busy_program_holds_up_no_update() {
        let window = || unsafe { CreateWindowExW(WS_EX_TOOLWINDOW, wide("Static").as_ptr(), null(), WS_POPUP | WS_THICKFRAME, 0, 0, 100, 100, null_mut(), null_mut(), null_mut(), null()) as WindowId };
        let (sender, receiver) = std::sync::mpsc::channel();
        let busy = std::thread::spawn(move || unsafe {
            sender.send((GetCurrentThreadId(), window())).unwrap();
            std::thread::sleep(Duration::from_millis(500));
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                DispatchMessageW(&msg);
            }
        });
        let ((thread, slow), quick) = (receiver.recv().unwrap(), window());
        let (to_slow, to_quick) = (Rect::new(200, 100, 500, 400), Rect::new(500, 100, 800, 400));
        let began = Instant::now();
        set_positions(&[(slow, to_slow), (quick, to_quick)]);
        let took = began.elapsed();
        let answered = rect(quick);
        let placed = (0..100).any(|_| rect(slow) == Some(to_slow) || { std::thread::sleep(Duration::from_millis(20)); false });
        unsafe { PostThreadMessageW(thread, WM_QUIT, 0, 0) };
        busy.join().unwrap();
        unsafe { DestroyWindow(quick as HWND) };
        assert!(took < Duration::from_millis(250), "the update waited {took:?} for a busy program");
        assert_eq!((Some(to_quick), true), (answered, placed));
    }

    /// Run by `live_seam_between_three_programs` as a program of its own (and nothing otherwise): a tool
    /// window, which a running tiler leaves alone, in the colour it is given, that takes 10 ms to paint
    /// as real programs take their time. It says which window it is and lives until it is closed.
    #[test]
    #[ignore = "a helper of live_seam_between_three_programs"]
    fn live_seam_helper() {
        let Ok(color) = std::env::var("TILER_SEAM_HELPER") else { return };
        unsafe extern "system" fn slow(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
            match msg {
                WM_ERASEBKGND => 1,
                WM_PAINT => {
                    let mut ps: PAINTSTRUCT = std::mem::zeroed();
                    let dc = BeginPaint(hwnd, &mut ps);
                    std::thread::sleep(Duration::from_millis(10));
                    FillRect(dc, &ps.rcPaint, GetClassLongPtrW(hwnd, GCLP_HBRBACKGROUND) as HBRUSH);
                    EndPaint(hwnd, &ps);
                    0
                }
                WM_DESTROY => {
                    PostQuitMessage(0);
                    0
                }
                _ => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }
        unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let class = wide(&format!("TilerSeamHelper{color}"));
            let mut wc: WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(slow);
            (wc.lpszClassName, wc.hbrBackground) = (class.as_ptr(), CreateSolidBrush(color.parse().unwrap()));
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class.as_ptr(), null(), WS_POPUP | WS_THICKFRAME, 0, 0, 100, 100, null_mut(), null_mut(), null_mut(), null());
            println!("hwnd {}", hwnd as isize);
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                DispatchMessageW(&msg);
            }
        }
    }

    /// `cargo test -- --ignored --nocapture live_seam_between`: windows of three other programs (see
    /// `live_seam_helper`) side by side, and the seams between them moved back and forth for 2 s as tiler
    /// moves the tiles in a resize: by `set_positions`, and then, to compare, by `set_position` one
    /// window after the other, as it used to. After every frame the rectangles are read and how far
    /// apart (or over each other) two neighbours are is noted: moved all at once, they never are. Says
    /// what one update takes.
    #[test]
    #[ignore = "opens windows of two other programs on the live desktop"]
    fn live_seam_between_three_programs() {
        use std::io::BufRead;
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        struct Helper(std::process::Child, WindowId);
        impl Drop for Helper {
            fn drop(&mut self) {
                unsafe { PostMessageW(self.1 as HWND, WM_CLOSE, 0, 0) };
                if !(0..50).any(|_| matches!(self.0.try_wait(), Ok(Some(_))) || { std::thread::sleep(Duration::from_millis(20)); false }) {
                    let _ = self.0.kill();
                }
                let _ = self.0.wait();
            }
        }
        let helper = |color: u32| {
            let exe = std::env::current_exe().unwrap();
            let args = ["--ignored", "--exact", "platform::windows::window::tests::live_seam_helper", "--nocapture"];
            let mut child = Command::new(exe).args(args).env("TILER_SEAM_HELPER", color.to_string()).stdout(Stdio::piped()).spawn().unwrap();
            let mut lines = std::io::BufReader::new(child.stdout.take().unwrap()).lines();
            let hwnd = lines.by_ref().map_while(Result::ok).find_map(|line| line.strip_prefix("hwnd ").and_then(|h| h.parse().ok())).unwrap();
            // What it prints after that is read until it is gone: it must not find its output closed.
            std::thread::spawn(move || lines.for_each(drop));
            Helper(child, hwnd)
        };
        let helpers = [helper(0x4060C0), helper(0xC06040), helper(0x40C060)];
        let [a, b, c] = [helpers[0].1, helpers[1].1, helpers[2].1];
        let ids = [a, b, c].map(process_id);
        assert!(!ids.contains(&std::process::id()) && ids[0] != ids[1] && ids[1] != ids[2] && ids[0] != ids[2], "not three other programs");
        let area = displays().into_iter().find(|d| d.primary).unwrap().work_area;
        let (top, bottom, left, right) = (area.top + 100, area.top + 700, area.left + 100, area.left + 1300);
        for hwnd in [a, b, c] {
            unsafe { ShowWindow(hwnd as HWND, SW_SHOWNOACTIVATE) };
        }
        // Asked once: asked while the window moves, the answer may be off.
        let margins = [a, b, c].map(frame_margins);
        let window = |i: usize, r: Rect| {
            let m = margins[i];
            ([a, b, c][i], Rect::new(r.left - m.left, r.top - m.top, r.right + m.right, r.bottom + m.bottom))
        };
        let mut together = true;
        for sync in [true, false] {
            let (start, mut apart, mut times) = (Instant::now(), Vec::new(), Vec::new());
            for step in 0.. {
                if start.elapsed() > Duration::from_secs(2) {
                    break;
                }
                // 7 pixels a frame, back and forth over 400; the middle one keeps its width.
                let t = step * 7 % 800;
                let seam = left + 300 + if t < 400 { t } else { 800 - t };
                let moves = [window(0, Rect::new(left, top, seam, bottom)), window(1, Rect::new(seam, top, seam + 300, bottom)), window(2, Rect::new(seam + 300, top, right, bottom))];
                let began = Instant::now();
                if sync {
                    set_positions(&moves);
                } else {
                    moves.iter().for_each(|&(hwnd, r)| _ = set_position(hwnd, r));
                }
                times.push(began.elapsed().as_secs_f64() * 1000.0);
                unsafe { DwmFlush() };
                // How far apart the visible frames of two neighbours are at worst, as the window rectangles say.
                let gap = |i: usize| (rect([a, b, c][i + 1]).unwrap().left + margins[i + 1].left - (rect([a, b, c][i]).unwrap().right - margins[i].right)).abs();
                apart.push(gap(0).max(gap(1)));
            }
            let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
            let name = if sync { "all at once (set_positions)" } else { "one by one (set_position)" };
            println!("{name}: seam off by {:.2} px on average, {} px at worst, in {} of {} frames; an update takes {:.3} ms on average, {:.3} ms at worst",
                mean(&apart.iter().map(|&d| d as f64).collect::<Vec<_>>()), apart.iter().max().unwrap(), apart.iter().filter(|&&d| d != 0).count(), apart.len(), mean(&times), times.iter().cloned().fold(0.0, f64::max));
            together &= !sync || apart.iter().all(|&d| d == 0);
            std::thread::sleep(Duration::from_millis(100)); // the last of the moves that were posted
        }
        drop(helpers);
        assert!(together, "moved all at once, the windows were apart");
    }
}
