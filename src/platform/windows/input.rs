//! Low-level keyboard and mouse hooks, on a thread of their own so that they stay responsive
//! whatever the main thread does. All decisions are made by `crate::keys`.

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::keys;
use crate::tree::WindowId;

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let next = CallNextHookEx(null_mut(), code, wparam, lparam);
    if code < 0 {
        return next;
    }
    let info = &*(lparam as *const KBDLLHOOKSTRUCT);
    if info.dwExtraInfo == super::window::OWN_INPUT {
        return next;
    }
    let (handled, has_events) = keys::key_event(info.vkCode, info.flags & LLKHF_UP == 0);
    if has_events {
        super::wake(super::WM_INPUT_EVENT);
    }
    if handled { next | 1 } else { next }
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let next = CallNextHookEx(null_mut(), code, wparam, lparam);
    let message = wparam as u32;
    if code < 0 || (message != WM_LBUTTONDOWN && message != WM_LBUTTONUP) {
        return next;
    }
    let info = &*(lparam as *const MSLLHOOKSTRUCT);
    let alt_down = GetAsyncKeyState(0x12) < 0;
    // A seam between tiles is taken hold of only on a tiled window, not on one that lies over it.
    let under = if message == WM_LBUTTONDOWN { GetAncestor(WindowFromPoint(info.pt), GA_ROOT) as WindowId } else { 0 };
    if !keys::left_button_event(message == WM_LBUTTONDOWN, alt_down, info.pt.x, info.pt.y, under) {
        return next;
    }
    super::wake(super::WM_INPUT_EVENT);
    next | 1
}

pub fn start() {
    std::thread::spawn(|| unsafe {
        // A low-level mouse hook sits in the path of every mouse move of the whole system: it is
        // there only while tiling is on (a press on a seam between tiles is tiler's) or Alt-drag needs it.
        let install = || {
            let module = GetModuleHandleW(null());
            let mouse = if keys::wants_mouse() { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), module, 0) } else { null_mut() };
            [SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), module, 0), mouse]
        };
        let mut hooks = install();
        SetTimer(null_mut(), 0, 1000, None);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if msg.message != WM_TIMER {
                DispatchMessageW(&msg);
            } else if keys::should_rehook() || keys::wants_mouse() == hooks[1].is_null() {
                // Windows silently drops hooks that were too slow once: re-register when idle. And
                // the setting that asks for the mouse hook may have changed.
                for old in std::mem::replace(&mut hooks, install()) {
                    UnhookWindowsHookEx(old);
                }
                keys::resync(|key| GetAsyncKeyState(key as i32) < 0);
            }
        }
    });
}
