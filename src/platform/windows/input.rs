//! Low-level keyboard and mouse hooks, on a thread of their own so that they stay responsive
//! whatever the main thread does. All decisions are made by `crate::keys`.

use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::keys;
use crate::tree::WindowId;

/// Thread ID of the low-level input hook loop so `wake()` can toggle the mouse hook immediately.
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);
const WM_SYNC_HOOKS: u32 = WM_APP + 10;

/// Wakes the hook thread to install or remove the mouse hook immediately when `keys::wants_mouse()` changes.
pub fn wake() {
    let id = HOOK_THREAD.load(Ordering::Relaxed);
    if id != 0 {
        unsafe { PostThreadMessageW(id, WM_SYNC_HOOKS, 0, 0) };
    }
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 {
        return CallNextHookEx(null_mut(), code, wparam, lparam);
    }
    let info = &*(lparam as *const KBDLLHOOKSTRUCT);
    if info.dwExtraInfo == super::window::OWN_INPUT {
        return CallNextHookEx(null_mut(), code, wparam, lparam);
    }
    let (handled, has_events) = keys::key_event(info.vkCode, info.flags & LLKHF_UP == 0);
    if has_events {
        super::wake(super::WM_INPUT_EVENT);
    }
    if handled {
        if info.flags & LLKHF_UP == 0 {
            mask_modifiers();
        }
        return 1;
    }
    CallNextHookEx(null_mut(), code, wparam, lparam)
}

/// With a press swallowed, Alt or the super key goes down and up with nothing in between for the system,
/// and that opens the window's menu or the start menu. A key that means nothing (0xE8 is unassigned)
/// goes in between instead, while one of them is down.
unsafe fn mask_modifiers() {
    let down = |key: u16| GetAsyncKeyState(key as i32) < 0;
    if down(VK_MENU) || down(VK_LWIN) || down(VK_RWIN) {
        let key = |flags| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: 0xE8, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: super::window::OWN_INPUT } } };
        let inputs = [key(0), key(KEYEVENTF_KEYUP)];
        SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32);
    }
}

/// Returns true when `hwnd` is the desktop background (clicking the gap between tiles hits it).
unsafe fn is_desktop_surface(hwnd: HWND) -> bool {
    if hwnd.is_null() {
        return true;
    }
    let mut buf = [0u16; 32];
    let len = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
    let class = String::from_utf16_lossy(&buf[..len]);
    matches!(class.as_str(), "Progman" | "WorkerW" | "SHELLDLL_DefView")
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 {
        return CallNextHookEx(null_mut(), code, wparam, lparam);
    }
    let message = wparam as u32;
    if message == WM_RBUTTONDOWN || message == WM_MBUTTONDOWN {
        if keys::other_button_down() {
            super::wake(super::WM_INPUT_EVENT);
        }
        return CallNextHookEx(null_mut(), code, wparam, lparam);
    }
    if message != WM_LBUTTONDOWN && message != WM_LBUTTONUP {
        return CallNextHookEx(null_mut(), code, wparam, lparam);
    }
    let info = &*(lparam as *const MSLLHOOKSTRUCT);
    // A modifier on either side: the codes of Shift, Ctrl and Alt are both sides already.
    let down = |key: u16| GetAsyncKeyState(key as i32) < 0;
    let held = |key: keys::Key| match key {
        keys::LWIN => down(VK_LWIN) || down(VK_RWIN),
        keys::LALT => down(VK_MENU),
        keys::LCTRL => down(VK_CONTROL),
        keys::LSHIFT => down(VK_SHIFT),
        key => down(key as u16),
    };
    // A seam between tiles is taken hold of on a tiled window or on the desktop gap between tiles,
    // never stealing clicks from a floating or unrelated window lying over the seam.
    let under = if message == WM_LBUTTONDOWN {
        let root = GetAncestor(WindowFromPoint(info.pt), GA_ROOT);
        if is_desktop_surface(root) { 0 } else { root as WindowId }
    } else {
        0
    };
    let (swallow, has_events) = keys::left_button_event(message == WM_LBUTTONDOWN, held, info.pt.x, info.pt.y, under);
    if has_events {
        super::wake(super::WM_INPUT_EVENT);
    }
    if swallow {
        if message == WM_LBUTTONDOWN {
            mask_modifiers();
        }
        return 1;
    }
    CallNextHookEx(null_mut(), code, wparam, lparam)
}

pub fn start() {
    std::thread::spawn(|| unsafe {
        HOOK_THREAD.store(GetCurrentThreadId(), Ordering::Relaxed);
        // A low-level mouse hook sits in the path of every mouse move of the whole system: it is
        // there only while tiling is on (a press on a seam between tiles is tiler's), command mode
        // is listening for cancellation, or dragging from anywhere needs it.
        let module = GetModuleHandleW(null());
        let install_mouse = || if keys::wants_mouse() { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), module, 0) } else { null_mut() };
        let mut kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), module, 0);
        let mut mouse = install_mouse();
        SetTimer(null_mut(), 0, 1000, None);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if msg.message == WM_SYNC_HOOKS {
                let want = keys::wants_mouse();
                if want && mouse.is_null() {
                    mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), module, 0);
                } else if !want && !mouse.is_null() {
                    UnhookWindowsHookEx(mouse);
                    mouse = null_mut();
                }
            } else if msg.message != WM_TIMER {
                DispatchMessageW(&msg);
            } else if keys::should_rehook() {
                // Windows silently drops hooks that were too slow once: re-register periodically when idle.
                let new_kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), module, 0);
                let new_mouse = install_mouse();
                if !kb.is_null() {
                    UnhookWindowsHookEx(kb);
                }
                if !mouse.is_null() {
                    UnhookWindowsHookEx(mouse);
                }
                (kb, mouse) = (new_kb, new_mouse);
                keys::resync(|key| GetAsyncKeyState(key as i32) < 0);
            } else if keys::wants_mouse() == mouse.is_null() {
                if keys::wants_mouse() {
                    mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), module, 0);
                } else if !mouse.is_null() {
                    UnhookWindowsHookEx(mouse);
                    mouse = null_mut();
                }
            }
        }
    });
}
