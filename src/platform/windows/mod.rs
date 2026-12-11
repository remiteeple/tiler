//! The Windows backend: event loop, tray icon, timers and process-level helpers.

mod config;
mod desktops;
mod input;
mod overlay;
pub mod window;

pub use config::NativeConfigHost;
pub use desktops::Desktops;
pub use overlay::Overlay;

use super::{Capabilities, Handler, Msg, OsInfo, Timer, WindowEvent};

pub const CAPABILITIES: Capabilities = Capabilities {
    elevation: true,
    native_snap: true,
    autostart: true,
    window_picker: true,
};

pub const SUPER_KEY: &str = "Win";
pub const ALT_KEY: &str = "Alt";
pub const CTRL_KEY: &str = "Ctrl";
pub const PRIMARY_MOD: &str = "Ctrl";

pub fn os_info() -> OsInfo {
    let build = desktops::os_build();
    OsInfo {
        name: format!("Windows {} (build {build})", if build >= 22000 { 11 } else { 10 }),
        elevated: Some(unsafe { IsUserAnAdmin() != 0 }),
    }
}

pub fn default_never_tiled() -> (&'static [&'static str], &'static [&'static str]) {
    (&["Taskmgr"], &["OperationStatusWindow", "RAIL_WINDOW"])
}

pub fn built_with_platform() -> &'static [(&'static str, &'static str)] {
    &[("windows-sys", "MIT or Apache-2.0")]
}

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::DwmFlush;
use windows_sys::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows_sys::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows_sys::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::tree::WindowId;
use crate::ui::MenuItem;
use window::wide;

const CLASS_NAME: &str = "TilerMessageWindow";
pub(super) const WM_INPUT_EVENT: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;
const WM_FRAME: u32 = WM_APP + 4;
const WM_DWMCOLORIZATIONCOLORCHANGED: u32 = 0x0320;

/// The hidden window that owns timers, the tray icon and menus.
static MAIN: AtomicIsize = AtomicIsize::new(0);

fn main_window() -> HWND {
    MAIN.load(Ordering::Relaxed) as HWND
}

thread_local! {
    /// What the window procedures and hooks saw. They only take notes: the application reacts
    /// from the message loop, so that it is never re-entered while it calls into Windows.
    static QUEUE: RefCell<VecDeque<Msg>> = const { RefCell::new(VecDeque::new()) };
}

/// Returns whether the queue was empty.
pub(super) fn post(msg: Msg) -> bool {
    QUEUE.with_borrow_mut(|q| {
        // These say "look again", and one of each is enough however many arrive: system changes come in
        // bursts, timers keep firing while a menu or a dialog of ours holds up the loop, and a dragged
        // window reports every move of the mouse.
        let waiting = match &msg {
            Msg::SystemChanged | Msg::Tick | Msg::Frame => q.iter().any(|queued| std::mem::discriminant(queued) == std::mem::discriminant(&msg)),
            Msg::Window(event @ WindowEvent::Moved(_)) => q.iter().any(|queued| matches!(queued, Msg::Window(other) if other == event)),
            _ => false,
        };
        if !waiting {
            q.push_back(msg);
        }
        q.len() == 1
    })
}

/// Posts a message to the main window; callable from any thread. False if that failed.
pub(super) fn wake(message: u32) -> bool {
    unsafe { PostMessageW(main_window(), message, 0, 0) != 0 }
}

unsafe extern "system" fn win_event_proc(_: HWINEVENTHOOK, event: u32, hwnd: HWND, id_object: i32, id_child: i32, _: u32, _: u32) {
    if id_object != OBJID_WINDOW || id_child != 0 || hwnd.is_null() {
        return;
    }
    let id = hwnd as WindowId;
    // Most events concern child windows or windows we do not track: drop those right here,
    // without waking the application.
    let tracked = || window::is_tracked(id);
    let top_level = || GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CHILD == 0 && GetAncestor(hwnd, GA_ROOT) == hwnd;
    let translated = match event {
        EVENT_SYSTEM_FOREGROUND => Some(WindowEvent::Foreground),
        EVENT_SYSTEM_DESKTOPSWITCH => Some(WindowEvent::DesktopSwitched),
        EVENT_OBJECT_LOCATIONCHANGE => tracked().then_some(WindowEvent::Moved(id)),
        EVENT_OBJECT_DESTROY => tracked().then_some(WindowEvent::Destroyed(id)),
        EVENT_SYSTEM_MOVESIZESTART => tracked().then_some(WindowEvent::MoveSizeStart(id)),
        EVENT_SYSTEM_MOVESIZEEND => tracked().then_some(WindowEvent::MoveSizeEnd(id)),
        EVENT_OBJECT_CLOAKED | EVENT_OBJECT_UNCLOAKED => (tracked() || top_level()).then_some(WindowEvent::Cloaked(id)),
        EVENT_OBJECT_CREATE | EVENT_OBJECT_SHOW | EVENT_OBJECT_HIDE | EVENT_SYSTEM_MINIMIZESTART | EVENT_SYSTEM_MINIMIZEEND | EVENT_OBJECT_STATECHANGE => {
            (tracked() || top_level()).then_some(WindowEvent::Changed(id))
        }
        _ => None,
    };
    if let Some(event) = translated {
        if post(Msg::Window(event)) {
            // WinEvents are delivered inside GetMessage without making it return: wake the loop up.
            PostThreadMessageW(GetCurrentThreadId(), WM_NULL, 0, 0);
        }
    }
}

const TIMERS: [Timer; 3] = [Timer::Tick, Timer::Frame, Timer::Toast];

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let msg = match msg {
        WM_TIMER => match TIMERS.get(wparam.wrapping_sub(1)) {
            Some(Timer::Tick) => Msg::Tick,
            _ => Msg::ToastTimeout,
        },
        WM_FRAME => {
            FRAME_QUEUED.store(false, Ordering::Relaxed);
            Msg::Frame
        }
        WM_INPUT_EVENT => Msg::Input,
        WM_TRAY if lparam as u32 == WM_LBUTTONUP => Msg::TrayClick,
        WM_TRAY if lparam as u32 == WM_RBUTTONUP => Msg::TrayMenu,
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_THEMECHANGED | WM_DWMCOLORIZATIONCOLORCHANGED | WM_DPICHANGED => Msg::SystemChanged,
        // Explorer started again: it has forgotten our tray icon.
        _ if msg != WM_NULL && msg == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            tray_icon(NIM_ADD, Some("tiler"));
            Msg::ShellRestarted
        }
        WM_COPYDATA => {
            // `tiler --action NAME` from another process
            let data = &*(lparam as *const COPYDATASTRUCT);
            if !data.lpData.is_null() && data.cbData < 256 {
                let bytes = std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize);
                woken(hwnd, post(Msg::Action(String::from_utf8_lossy(bytes).into_owned())));
            }
            return 1;
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            return 0;
        }
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    };
    woken(hwnd, post(msg));
    0
}

/// A message that was sent (not posted) is handled inside GetMessage without making it return:
/// if it put the first entry into the queue, make the loop come round to look.
unsafe fn woken(hwnd: HWND, first: bool) {
    if first && InSendMessage() != 0 {
        PostMessageW(hwnd, WM_NULL, 0, 0);
    }
}

/// The message Explorer broadcasts when the taskbar is (re)created.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

/// Frames follow the compositor, one per display refresh: timers tick in 15.6 ms steps and cannot.
static FRAMES: AtomicBool = AtomicBool::new(false);
/// A frame is waiting to be handled; no point in queueing another.
static FRAME_QUEUED: AtomicBool = AtomicBool::new(false);
static FRAME_THREAD: OnceLock<std::thread::Thread> = OnceLock::new();

fn set_frames(on: bool) {
    FRAMES.store(on, Ordering::Relaxed);
    if !on {
        return;
    }
    let pace = || loop {
        if !FRAMES.load(Ordering::Relaxed) {
            std::thread::park();
            continue;
        }
        // Blocks until the next composition pass; without a compositor (remote session) just sleep.
        if unsafe { DwmFlush() } != 0 {
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        if !FRAME_QUEUED.swap(true, Ordering::Relaxed) && !wake(WM_FRAME) {
            FRAME_QUEUED.store(false, Ordering::Relaxed);
        }
    };
    FRAME_THREAD.get_or_init(|| std::thread::spawn(pace).thread().clone()).unpark();
}

/// Starts (`Some(milliseconds)`), restarts or stops a timer; it delivers its `Msg` until stopped.
/// `Timer::Frame` ignores the interval and fires once per display refresh.
pub fn set_timer(timer: Timer, interval: Option<u32>) {
    if timer == Timer::Frame {
        return set_frames(interval.is_some());
    }
    let id = 1 + TIMERS.iter().position(|&t| t == timer).unwrap_or(0);
    unsafe {
        match interval {
            Some(ms) => _ = SetTimer(main_window(), id, ms, None),
            None => _ = KillTimer(main_window(), id),
        }
    }
}

/// Aero Snap fights with tiling, so it is off while tiling is active: for this session only, never
/// in the user's profile. When tiling is paused (or tiler exits/crashes), Windows' own snap setting
/// is restored immediately so tiler never fights the user while paused.
fn disable_snap() {
    unsafe { SystemParametersInfoW(SPI_SETWINARRANGING, 0, null_mut(), SPIF_SENDCHANGE) };
}

fn restore_snap() {
    if window::wants_snap() {
        unsafe { SystemParametersInfoW(SPI_SETWINARRANGING, 1, null_mut(), SPIF_SENDCHANGE) };
    }
}

/// Syncs OS snap suppression with whether tiling is currently active (not paused).
pub fn set_tiling_active(active: bool) {
    if active {
        disable_snap();
    } else {
        restore_snap();
    }
}

/// Wakes the low-level input hook thread when `keys::wants_mouse()` changes.
pub fn wake_input() {
    input::wake();
}

/// Whether tiling is currently paused (changes the tray icon to the outlined paused variant).
static PAUSED: AtomicBool = AtomicBool::new(false);

pub fn set_tray_paused(paused: bool) {
    if PAUSED.swap(paused, Ordering::Relaxed) != paused {
        refresh_icon();
    }
}

/// The icon is drawn in code, in the accent colour: large and small for the taskbar and the
/// notification area, which may be light, and small for the title bar of our windows, which is in
/// the palette's background (see `ink::set`).
static ICONS: [AtomicIsize; 3] = [AtomicIsize::new(0), AtomicIsize::new(0), AtomicIsize::new(0)];

fn icon(which: usize) -> HICON {
    if ICONS[which].load(Ordering::Relaxed) == 0 {
        let accent = crate::theme::ink::accent();
        let on_taskbar = if window::is_taskbar_light() { crate::theme::ink::on_light(accent) } else { crate::theme::ink::legible(accent) };
        let small = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
        let (size, color) = [(32, on_taskbar), (small, on_taskbar), (small, accent)][which];
        let drawn = if which == 1 && PAUSED.load(Ordering::Relaxed) {
            overlay::logo_paused(size, color)
        } else {
            overlay::logo(size, color)
        };
        ICONS[which].store(drawn as isize, Ordering::Relaxed);
    }
    ICONS[which].load(Ordering::Relaxed) as HICON
}

/// The icon at the size the notification area shows it, so that it is not scaled into a blur.
fn tray_image() -> HICON {
    icon(1)
}

/// Gives a window of ours the icon, in both its sizes.
pub(super) fn set_window_icon(hwnd: HWND) {
    unsafe {
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as WPARAM, icon(0) as LPARAM);
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as WPARAM, icon(2) as LPARAM);
    }
}

/// The accent colour or the colour of the taskbar changed, and the icon is drawn to suit them: draws
/// it again, for the notification area and for the settings window if that is open.
pub fn refresh_icon() {
    let old = [0, 1, 2].map(|which| ICONS[which].swap(0, Ordering::Relaxed));
    tray_icon(NIM_MODIFY, None);
    unsafe {
        // Our own settings window, not that of another tiler (one that is being tested beside it).
        let mut settings = null_mut();
        loop {
            settings = FindWindowExW(null_mut(), settings, wide(config::CLASS_NAME).as_ptr(), null());
            if settings.is_null() || window::is_own(settings as isize) {
                break;
            }
        }
        if !settings.is_null() {
            set_window_icon(settings);
        }
        old.iter().filter(|&&icon| icon != 0).for_each(|&icon| _ = DestroyIcon(icon as HICON));
    }
}

/// Sets native Win32 popup menus (tray and grid context menus) to dark or light mode to match
/// the active tiler theme (and the OS theme when using System look). Uses uxtheme ordinals 135
/// (`SetPreferredAppMode`: 2 = ForceDark, 3 = ForceLight) and 136 (`FlushMenuThemes`) on Windows 10 1903+.
pub fn set_menu_dark(dark: bool) {
    if desktops::os_build() < 18362 {
        return;
    }
    unsafe {
        let uxtheme = windows_sys::Win32::System::LibraryLoader::LoadLibraryW(wide("uxtheme.dll").as_ptr());
        if uxtheme.is_null() {
            return;
        }
        if let Some(set_preferred_app_mode) = windows_sys::Win32::System::LibraryLoader::GetProcAddress(uxtheme, 135 as *const u8) {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, unsafe extern "system" fn(i32) -> i32>(set_preferred_app_mode)(if dark { 2 } else { 3 });
        }
        if let Some(flush_menu_themes) = windows_sys::Win32::System::LibraryLoader::GetProcAddress(uxtheme, 136 as *const u8) {
            flush_menu_themes();
        }
    }
}

/// Adds, changes or removes the tray icon; without a tooltip, the one it has stays.
fn tray_icon(message: u32, tooltip: Option<&str>) {
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = main_window();
    data.uID = 1;
    data.uFlags = NIF_MESSAGE | NIF_ICON | if tooltip.is_some() { NIF_TIP } else { 0 };
    data.uCallbackMessage = WM_TRAY;
    data.hIcon = tray_image();
    for (target, c) in data.szTip.iter_mut().zip(wide(tooltip.unwrap_or_default())) {
        *target = c;
    }
    unsafe { Shell_NotifyIconW(message, &data) };
}

/// Sets the tray icon's tooltip.
pub fn set_tray_tooltip(tooltip: &str) {
    tray_icon(NIM_MODIFY, Some(tooltip));
}

/// Shows a pop-up menu at the cursor and returns the chosen id (0 for none).
pub fn popup_menu(items: &[MenuItem]) -> usize {
    let mut pt = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut pt) };
    menu(main_window(), items, pt)
}

/// Shows a pop-up menu of `owner`'s at `at` (on the screen) and returns the chosen id (0 for none).
pub(super) fn menu(owner: HWND, items: &[MenuItem], at: POINT) -> usize {
    unsafe {
        let menu = CreatePopupMenu();
        for item in items {
            match item {
                Some((id, label, checked, enabled)) => AppendMenuW(menu, MF_STRING | if *checked { MF_CHECKED } else { 0 } | if *enabled { 0 } else { MF_GRAYED }, *id, wide(label).as_ptr()),
                None => AppendMenuW(menu, MF_SEPARATOR, 0, null()),
            };
        }
        SetForegroundWindow(owner); // or the menu would not close when clicking elsewhere
        let command = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, at.x, at.y, 0, owner, null());
        DestroyMenu(menu);
        command as usize
    }
}

/// Where settings.json, themes and the log live.
pub fn config_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("tiler")
}

/// Opens a file or folder with whatever the user has associated with it.
pub fn open_path(path: &Path) {
    unsafe {
        ShellExecuteW(null_mut(), wide("open").as_ptr(), wide(&path.to_string_lossy()).as_ptr(), null(), null(), SW_SHOWNORMAL);
    }
}

/// Opens a URL in the user's default web browser.
pub fn open_url(url: &str) {
    unsafe {
        ShellExecuteW(null_mut(), wide("open").as_ptr(), wide(url).as_ptr(), null(), null(), SW_SHOWNORMAL);
    }
}

/// Restarts tiler (launched via explorer.exe so an elevated instance drops back to standard user privileges if desired).
pub fn restart_self() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new("explorer").arg(exe).spawn();
    }
}

/// Shows a file in the file browser, selected; where there is no such file yet, the folder it would be in.
pub fn reveal(path: &Path) {
    use std::os::windows::process::CommandExt;
    if path.exists() {
        // Explorer wants the path in quotes of its own, right after the comma.
        let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
    } else if let Some(folder) = path.parent() {
        let _ = std::fs::create_dir_all(folder);
        open_path(folder);
    }
}

pub fn message_box(text: &str) {
    unsafe { MessageBoxW(null_mut(), wide(text).as_ptr(), wide("Tiler").as_ptr(), MB_OK | MB_ICONINFORMATION) };
}

/// Makes `println!` reach the terminal we were started from (GUI programs have no console).
pub fn attach_console() {
    unsafe { windows_sys::Win32::System::Console::AttachConsole(u32::MAX) };
}

fn running_instance() -> HWND {
    unsafe { FindWindowW(wide(CLASS_NAME).as_ptr(), null()) }
}

pub fn is_already_running() -> bool {
    !running_instance().is_null()
}

/// Hands an action name to the running instance. False if there is none.
pub fn send_action(action: &str) -> bool {
    let running = running_instance();
    let data = COPYDATASTRUCT { dwData: 0, cbData: action.len() as u32, lpData: action.as_ptr() as *mut _ };
    // The user started us, so we may come to the front; the instance that acts for us may have to.
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    !running.is_null() && unsafe { SendMessageW(running, WM_COPYDATA, 0, &data as *const _ as LPARAM) } != 0
}

/// Restarts with administrator rights unless we already have them. True if a new instance was
/// started; needed to tile the windows of elevated programs.
pub fn elevate() -> bool {
    let exe = wide(&std::env::current_exe().unwrap_or_default().to_string_lossy());
    unsafe { IsUserAnAdmin() == 0 && ShellExecuteW(null_mut(), wide("runas").as_ptr(), exe.as_ptr(), null(), null(), SW_SHOWNORMAL) as isize > 32 }
}

/// Runs the event loop until the handler asks to exit. `make` is called once the platform is ready.
pub fn run<H: Handler>(make: impl FnOnce() -> H) {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // Multithreaded, so that COM calls never pump messages behind our back.
        CoInitializeEx(null(), COINIT_MULTITHREADED as u32);

        let (class_name, instance) = (wide(CLASS_NAME), GetModuleHandleW(null()));
        let mut class: WNDCLASSW = std::mem::zeroed();
        class.lpfnWndProc = Some(window_proc);
        class.hInstance = instance;
        class.lpszClassName = class_name.as_ptr();
        RegisterClassW(&class);
        // Top-level (not message-only), so that it receives display and settings broadcasts.
        let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, class_name.as_ptr(), class_name.as_ptr(), WS_POPUP, 0, 0, 0, 0, null_mut(), null_mut(), instance, null());
        if hwnd.is_null() {
            return;
        }
        MAIN.store(hwnd as isize, Ordering::Relaxed);
        // `--action` comes from programs without administrator rights, also when we have them.
        ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA, MSGFLT_ALLOW, null_mut());

        // Leave the system as we found it, even when we crash.
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore_snap();
            window::unsquare_all();
            tray_icon(NIM_DELETE, None);
            ClipCursor(null()); // a resize drag may have confined the cursor
            crate::info!("PANIC: {info}");
            default_hook(info);
        }));
        disable_snap();
        window::unsquare_all(); // corners an earlier run had no chance to give back
        set_menu_dark(true);

        let mut handler = make();
        TASKBAR_CREATED.store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()), Ordering::Relaxed);
        // Only the events `win_event_proc` uses: the ranges in between (focus, selection, value changes of
        // every control of every application) would wake this thread for nothing.
        let ranges = [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_SYSTEM_DESKTOPSWITCH, EVENT_SYSTEM_DESKTOPSWITCH),
            (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_STATECHANGE, EVENT_OBJECT_LOCATIONCHANGE),
            (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
        ];
        for (first, last) in ranges {
            SetWinEventHook(first, last, null_mut(), Some(win_event_proc), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        }
        input::start();
        tray_icon(NIM_ADD, Some("tiler"));
        handler.settle();

        let mut msg: MSG = std::mem::zeroed();
        'running: while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            // Native keyboard shortcuts inside child EDIT controls of the settings window:
            // - Ctrl+A selects all (Win32 EDIT omits it by default)
            // - Ctrl+Backspace deletes the previous word instead of inserting a 0x7F box character
            // - Ctrl+F focuses search, Ctrl+S applies in the multiline editor
            // - Esc (and single-line Up/Down/Return/Tab) return control to the settings window.
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_BACK, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_TAB, VK_UP};
            let style = GetWindowLongW(msg.hwnd, GWL_STYLE) as u32;
            if style & WS_CHILD != 0 {
                if msg.message == WM_CHAR && msg.wParam == 0x7F {
                    continue; // swallow Ctrl+Backspace DEL control character
                }
                if msg.message == WM_KEYDOWN {
                    let key = msg.wParam as u16;
                    let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
                    let multiline = style & ES_MULTILINE as u32 != 0;
                    if ctrl && key == 0x41 /* A */ {
                        SendMessageW(msg.hwnd, 0x00B1 /* EM_SETSEL */, 0, -1);
                        continue;
                    }
                    if ctrl && key == VK_BACK && !multiline {
                        config::delete_prev_word(msg.hwnd);
                        continue;
                    }
                    let leaves = key == VK_ESCAPE
                        || (ctrl && key == 0x46 /* F */)
                        || (ctrl && multiline && key == 0x53 /* S */)
                        || (!multiline && [VK_UP, VK_DOWN, VK_RETURN, VK_TAB].contains(&key));
                    if leaves {
                        msg.hwnd = GetParent(msg.hwnd);
                    }
                }
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
            while let Some(queued) = QUEUE.with_borrow_mut(|q| q.pop_front()) {
                if !handler.handle(queued) {
                    break 'running;
                }
            }
            handler.settle();
        }

        handler.shutdown();
        tray_icon(NIM_DELETE, None);
        restore_snap();
        window::unsquare_all();
        // Before `main` can start us again: the new instance must not find this one.
        DestroyWindow(hwnd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "measures the live compositor"]
    fn live_frames_follow_the_display() {
        let rates: Vec<u32> = window::displays().iter().map(|d| d.refresh_rate).collect();
        let start = std::time::Instant::now();
        for _ in 0..60 {
            assert_eq!(0, unsafe { DwmFlush() });
        }
        let per_frame = start.elapsed().as_secs_f64() * 1000.0 / 60.0;
        println!("{per_frame:.2} ms per frame; displays run at {rates:?} Hz");
        let fastest = 1000.0 / rates.iter().copied().max().unwrap_or(60) as f64;
        assert!(per_frame > fastest * 0.7 && per_frame < 20.0);
    }
}
