//! Low-level keyboard and mouse hooks, on a thread of their own so that they stay responsive
//! whatever the main thread does. All decisions are made by `crate::keys`.

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT};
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
    if handled && info.flags & LLKHF_UP == 0 {
        mask_modifiers();
    }
    if handled { next | 1 } else { next }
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

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let next = CallNextHookEx(null_mut(), code, wparam, lparam);
    let message = wparam as u32;
    if code < 0 || (message != WM_LBUTTONDOWN && message != WM_LBUTTONUP) {
        return next;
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
    // A seam between tiles is taken hold of only on a tiled window, not on one that lies over it.
    let under = if message == WM_LBUTTONDOWN { GetAncestor(WindowFromPoint(info.pt), GA_ROOT) as WindowId } else { 0 };
    if !keys::left_button_event(message == WM_LBUTTONDOWN, held, info.pt.x, info.pt.y, under) {
        return next;
    }
    if message == WM_LBUTTONDOWN {
        mask_modifiers();
    }
    super::wake(super::WM_INPUT_EVENT);
    next | 1
}

pub fn start() {
    std::thread::spawn(|| unsafe {
        // A low-level mouse hook sits in the path of every mouse move of the whole system: it is
        // there only while tiling is on (a press on a seam between tiles is tiler's) or dragging from anywhere needs it.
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
