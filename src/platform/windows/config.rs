//! Thin Win32 host for the portable settings window (`crate::config::ConfigController`).
//!
//! Owns the native window, 4 `EDIT` controls, a persistent reusable GDI back-buffer for
//! flicker-free zero-allocation repaints, native Win32 Unicode clipboard, colour dialog,
//! context menu and screen-wide eyedropper window picker.

use std::cell::{Cell, RefCell};
use std::ptr::{null, null_mut};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::Graphics::Gdi::*;
#[cfg(not(test))]
use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData};
use windows_sys::Win32::UI::Controls::Dialogs::{ChooseColorW, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW};
use windows_sys::Win32::UI::Controls::{SetWindowTheme, EM_SETCUEBANNER};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::overlay::{colorref, Bitmap};
use super::window::wide;
use super::{post, Msg};
use crate::geom::Point;
#[cfg(test)]
use crate::geom::Rect;
use crate::platform::{ConfigHost, FieldLayout, TextField};
use crate::render::settings::{
    paint, Field, Grab, Hit, Tool, View, ABOUT, BOX_LEFT, BOX_RIGHT, EDITOR_BOTTOM, EDITOR_TOP,
    EDIT_TOPS, GRID, HEIGHT, HOME, LEFT, PAGES, RIGHT, RULES, SEARCH, SEARCH_BOX, WIDTH,
};
use crate::render::Canvas;
use crate::theme::{self, Palette};
use crate::tree::WindowId;
use crate::ui::{ConfigEvent, MenuItem, UiEvent};

pub(super) const CLASS_NAME: &str = "TilerSettings";

const ID_SEARCH: usize = 1;
const ID_APP: usize = 2;
const ID_CLASS: usize = 3;
const ID_SOURCE: usize = 4;

#[cfg(not(test))]
const CF_UNICODETEXT: u32 = 13;
#[cfg(not(test))]
const GMEM_MOVEABLE: u32 = 0x0002;
const EM_SETSEL: u32 = 0x00B1;
const EM_GETSEL: u32 = 0x00B0;
const EM_GETMODIFY: u32 = 0x00B8;
const EM_SETREADONLY: u32 = 0x00CF;
const EM_REPLACESEL: u32 = 0x00C2;

#[cfg(not(test))]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalAlloc(flags: u32, bytes: usize) -> HGLOBAL;
    fn GlobalLock(mem: HGLOBAL) -> *mut std::ffi::c_void;
    fn GlobalUnlock(mem: HGLOBAL) -> windows_sys::core::BOOL;
    fn GlobalFree(mem: HGLOBAL) -> HGLOBAL;
}

/// Guards `picker_proc` against re-entering when hiding the picker window triggers `WM_ACTIVATE`.
static PICKING: AtomicBool = AtomicBool::new(false);

/// Heap-pinned per-window state stored in `GWLP_USERDATA` for `config_proc`.
struct WindowState {
    view: Rc<RefCell<View>>,
    /// Persistent back-buffer reused across frames; resized only when client dimensions change.
    back_buffer: RefCell<Option<(Canvas, Bitmap)>>,
}

unsafe fn state_of<'a>(hwnd: HWND) -> Option<&'a WindowState> {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WindowState;
    (!ptr.is_null()).then(|| &*ptr)
}

fn cursor_field(view: &View) -> Option<Field> {
    view.rows.get(view.cursor?).map(|row| row.field)
}

/// Deletes the word immediately before the caret in a single-line Win32 `EDIT` control (fixing
/// Win32's default `Ctrl+Backspace` behaviour of inserting a `0x7F` box glyph).
pub(super) unsafe fn delete_prev_word(edit: HWND) {
    let mut start: u32 = 0;
    let mut end: u32 = 0;
    SendMessageW(edit, EM_GETSEL, &mut start as *mut u32 as WPARAM, &mut end as *mut u32 as LPARAM);
    if start != end {
        SendMessageW(edit, EM_REPLACESEL, 1, wide("").as_ptr() as LPARAM);
        return;
    }
    let len = GetWindowTextLengthW(edit).max(0) as usize;
    let mut buf = vec![0u16; len + 1];
    let got = GetWindowTextW(edit, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
    let pos = (start as usize).min(got);
    if pos == 0 {
        return;
    }
    let mut cut = pos;
    let is_sep = |c: u16| c <= 0x20 || matches!(c as u8 as char, '.' | '_' | '-' | '/' | '\\' | ':' | ',');
    while cut > 0 && is_sep(buf[cut - 1]) {
        cut -= 1;
    }
    while cut > 0 && !is_sep(buf[cut - 1]) {
        cut -= 1;
    }
    SendMessageW(edit, EM_SETSEL, cut as WPARAM, pos as LPARAM);
    SendMessageW(edit, EM_REPLACESEL, 1, wide("").as_ptr() as LPARAM);
}

unsafe extern "system" fn config_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(state) = state_of(hwnd) else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };
    let (x, y) = ((lparam & 0xFFFF) as i16 as i32, (lparam >> 16 & 0xFFFF) as i16 as i32);
    let event = |ev: ConfigEvent| _ = post(Msg::Ui(UiEvent::Config(ev)));
    let redraw = || {
        InvalidateRect(hwnd, null(), 0);
        if let Ok(mut view) = state.view.try_borrow_mut() {
            let _ = view.clock.tick();
        }
        post(Msg::Frame);
    };
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut client = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetClientRect(hwnd, &mut client);
            if let (Ok(mut view), Ok(mut buf)) = (state.view.try_borrow_mut(), state.back_buffer.try_borrow_mut()) {
                let needs_new = !matches!(buf.as_ref(), Some((c, _)) if c.width() == client.right && c.height() == client.bottom);
                if needs_new {
                    *buf = Canvas::new(client.right, client.bottom).and_then(|c| Bitmap::new(c.width(), c.height()).map(|b| (c, b)));
                }
                if let Some((canvas, bitmap)) = buf.as_mut() {
                    paint(&mut view, canvas);
                    bitmap.upload(canvas);
                    BitBlt(dc, 0, 0, client.right, client.bottom, bitmap.dc, 0, 0, SRCCOPY);
                }
            }
            EndPaint(hwnd, &ps);
        }
        WM_ERASEBKGND => return 1,
        WM_MOUSEMOVE if state.view.borrow_mut().carry(x, y) => {
            InvalidateRect(hwnd, null(), 0);
        }
        WM_MOUSEMOVE => {
            let changed = {
                let mut view = state.view.borrow_mut();
                let before = view.hit(view.mouse.0, view.mouse.1);
                view.mouse = (x, y);
                let (now, cursor) = (view.hit(x, y), view.cursor);
                view.hover();
                // Moving over a grid tool, thumbnail, cell or line clears stale status notices.
                view.notice &= before == now || !matches!(now, Some(Hit::Tool(..) | Hit::Grid(_) | Hit::Cell(..) | Hit::Line(..)));
                before != now || cursor != view.cursor
            };
            if changed {
                redraw();
                let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                TrackMouseEvent(&mut track);
            }
        }
        0x02A3 /* WM_MOUSELEAVE */ => {
            state.view.borrow_mut().mouse = (-1, -1);
            redraw();
        }
        WM_LBUTTONDOWN => {
            SetFocus(hwnd);
            let held = {
                let mut view = state.view.borrow_mut();
                match view.hit(x, y) {
                    Some(hit @ (Hit::ScrollThumb | Hit::ScrollTrack)) => view.grab_scrollbar(y, hit),
                    Some(Hit::Line(column, row)) => {
                        view.grab = Some(Grab::Line(column, row));
                        true
                    }
                    Some(Hit::Cell(column, row)) => {
                        view.grab = Some(Grab::Cell(column, row, (x, y), false));
                        true
                    }
                    _ => false,
                }
            };
            if held {
                SetCapture(hwnd);
                redraw();
            }
        }
        WM_LBUTTONUP if state.view.borrow().grab.is_some() => {
            let was_grid = state.view.borrow_mut().let_go(x, y);
            ReleaseCapture();
            if was_grid {
                event(ConfigEvent::GridChanged);
            } else {
                InvalidateRect(hwnd, null(), 0);
            }
        }
        0x0215 /* WM_CAPTURECHANGED */ => {
            let was = state.view.borrow_mut().grab.take();
            if matches!(was, Some(Grab::Line(..) | Grab::Cell(..))) {
                event(ConfigEvent::GridChanged);
            } else if was.is_some() {
                InvalidateRect(hwnd, null(), 0);
            }
        }
        WM_SETCURSOR if lparam & 0xFFFF == HTCLIENT as isize => {
            let mut at = POINT { x: 0, y: 0 };
            GetCursorPos(&mut at);
            ScreenToClient(hwnd, &mut at);
            let shape = {
                let view = state.view.borrow();
                match (view.grab, view.hit(at.x, at.y)) {
                    (Some(Grab::Line(_, row)), _) | (None, Some(Hit::Line(_, row))) => Some(if row.is_none() == view.sideways { IDC_SIZEWE } else { IDC_SIZENS }),
                    (Some(Grab::Cell(.., true)), _) => Some(IDC_SIZEALL),
                    (None, _) if view.is_link_hit(at.x, at.y) => Some(IDC_HAND),
                    _ => None,
                }
            };
            match shape {
                Some(shape) => _ = SetCursor(LoadCursorW(null_mut(), shape)),
                None => return DefWindowProcW(hwnd, msg, wparam, lparam),
            }
            return 1;
        }
        WM_LBUTTONUP => {
            let hit = state.view.borrow().hit(x, y);
            match hit {
                Some(Hit::Nav(page)) => event(ConfigEvent::Nav(page)),
                Some(Hit::Row(row)) => event(ConfigEvent::Primary(row)),
                Some(Hit::Back(row)) => event(ConfigEvent::Back(row)),
                Some(Hit::On(row)) => event(ConfigEvent::Forward(row)),
                Some(Hit::Clear(row)) => event(ConfigEvent::Clear(row)),
                Some(Hit::Direct(row)) => event(ConfigEvent::Direct(row)),
                Some(Hit::Reset) => event(ConfigEvent::Reset),
                Some(Hit::Order(row, down)) => event(ConfigEvent::Order { row, down }),
                Some(Hit::Edit(which)) => event(ConfigEvent::Edit(which as u8)),
                Some(Hit::File) => event(ConfigEvent::RevealFile),
                Some(Hit::Display(display)) => event(ConfigEvent::Display(display)),
                Some(Hit::Grid(number)) => event(ConfigEvent::ChooseGrid(number)),
                Some(Hit::Tool(tool, cell)) => {
                    if let Some(cell) = cell {
                        state.view.borrow_mut().selected = Some(cell);
                    }
                    event(ConfigEvent::Tool(tool as usize));
                }
                Some(Hit::Cell(..) | Hit::Line(..) | Hit::ScrollTrack | Hit::ScrollThumb) | None => {}
            }
        }
        WM_CONTEXTMENU => {
            let which = {
                let mut view = state.view.borrow_mut();
                let mut at = POINT { x, y };
                ScreenToClient(hwnd, &mut at);
                let picture = view.picture;
                match view.hit(at.x, at.y) {
                    _ if view.page != GRID => None,
                    _ if lparam == -1 => Some(2u8 | (!view.cells.is_empty() && cursor_field(&view) != Some(Field::Grid)) as u8),
                    Some(Hit::Cell(column, row) | Hit::Tool(_, Some((column, row)))) => {
                        view.selected = Some((column, row));
                        Some(1)
                    }
                    Some(Hit::Grid(number)) => (number == view.in_use).then_some(0),
                    _ => ((picture.left..picture.right).contains(&at.x) && (picture.top..picture.bottom).contains(&at.y)).then_some(0),
                }
            };
            match which {
                Some(which) => {
                    InvalidateRect(hwnd, null(), 0);
                    event(ConfigEvent::Menu(which));
                }
                None => return DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }
        WM_MOUSEWHEEL => {
            let changed = {
                let mut view = state.view.borrow_mut();
                let before = view.scroll;
                // A notch of the wheel (120) is three rows. A touchpad sends it in small parts, which add up.
                view.wheel += (wparam >> 16) as i16 as i32;
                let rows = view.wheel / 40;
                view.wheel -= rows * 40;
                let last = view.rows.len().saturating_sub(view.visible());
                view.scroll = view.scroll.saturating_add_signed(-rows as isize).min(last);
                if view.scroll != before {
                    view.hover();
                    true
                } else {
                    false
                }
            };
            if changed {
                redraw();
            }
        }
        WM_KEYDOWN => {
            let (key, focus, ctrl) = (wparam as u16, GetFocus(), GetKeyState(VK_CONTROL as i32) < 0);
            let typing = !focus.is_null() && GetParent(focus) == hwnd;
            if typing && matches!(key, VK_UP | VK_DOWN | VK_RETURN | VK_TAB) {
                let box_row = Field::Pattern((GetDlgCtrlID(focus) as usize).wrapping_sub(ID_APP));
                let mut view = state.view.borrow_mut();
                view.cursor = view.rows.iter().position(|row| row.field == box_row).or(view.cursor);
                SetFocus(hwnd);
            }
            let (page, cursor, open, editing, field) = {
                let view = state.view.borrow();
                (view.page, view.cursor, view.rule.is_some(), view.editor(), cursor_field(&view))
            };
            match (key, cursor) {
                (VK_ESCAPE, _) if state.view.borrow_mut().grab.take().is_some() => {
                    ReleaseCapture();
                    event(ConfigEvent::GridChanged);
                }
                (VK_ESCAPE, _) if open || page == SEARCH || editing => event(ConfigEvent::Edit(0)),
                (VK_ESCAPE, _) => event(ConfigEvent::Close),
                // Ctrl+S inside the theme/layout text editor applies immediately.
                (0x53 /* S */, _) if ctrl && editing && page != ABOUT => event(ConfigEvent::Edit(2)),
                // Ctrl+F focuses the search box and selects its text.
                (0x46 /* F */, _) if ctrl => {
                    let search = GetDlgItem(hwnd, ID_SEARCH as i32);
                    SetFocus(search);
                    SendMessageW(search, EM_SETSEL, 0, -1);
                }
                (VK_RETURN, _) if typing && GetDlgCtrlID(focus) as usize != ID_SEARCH => {}
                (VK_TAB, _) => {
                    let order: Vec<usize> = [HOME].into_iter().chain(0..PAGES.len()).chain([ABOUT]).collect();
                    let at = order.iter().position(|&shown| shown == page).unwrap_or(0);
                    event(ConfigEvent::Nav(order[(at + if GetKeyState(VK_SHIFT as i32) < 0 { order.len() - 1 } else { 1 }) % order.len()]));
                }
                (key @ 0x31..=0x39, _) if page == GRID => event(ConfigEvent::Display((key - 0x31) as usize)),
                (VK_DELETE | VK_BACK, _) if page == GRID => event(ConfigEvent::Tool(Tool::DeleteCell as usize)),
                (VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN, _) if page == GRID && ctrl => {
                    event(ConfigEvent::Tool([Tool::AddLeft, Tool::AddAbove, Tool::AddRight, Tool::AddBelow][(key - VK_LEFT) as usize] as usize));
                }
                (VK_SPACE | VK_RETURN, Some(_)) if matches!(field, Some(Field::Grid | Field::Cell)) => {
                    event(ConfigEvent::Menu(2 | (field == Some(Field::Cell)) as u8));
                }
                (0x5A /* Z */, _) if (page == GRID || page == RULES) && ctrl => {
                    event(ConfigEvent::Undo { redo: GetKeyState(VK_SHIFT as i32) < 0 });
                }
                (0x59 /* Y */, _) if page == GRID && ctrl => event(ConfigEvent::Undo { redo: true }),
                (VK_UP | VK_DOWN, Some(row)) if page == RULES && ctrl => {
                    event(ConfigEvent::Order { row, down: key == VK_DOWN });
                }
                (VK_SPACE, Some(row)) if matches!(field, Some(Field::Rule(_))) => event(ConfigEvent::Direct(row)),
                // Up from the topmost search result returns keyboard focus to the search box.
                (VK_UP, Some(cur)) if page == SEARCH && !state.view.borrow().rows[..cur].iter().any(|r| !matches!(r.field, Field::Heading(_))) => {
                    let search = GetDlgItem(hwnd, ID_SEARCH as i32);
                    state.view.borrow_mut().cursor = None;
                    SetFocus(search);
                    SendMessageW(search, EM_SETSEL, i32::MAX as WPARAM, i32::MAX as LPARAM);
                    redraw();
                }
                (VK_PRIOR, _) => {
                    state.view.borrow_mut().page_step(-1);
                    redraw();
                }
                (VK_NEXT, _) => {
                    state.view.borrow_mut().page_step(1);
                    redraw();
                }
                (VK_HOME, _) => {
                    state.view.borrow_mut().jump_edge(false);
                    redraw();
                }
                (VK_END, _) => {
                    state.view.borrow_mut().jump_edge(true);
                    redraw();
                }
                (VK_UP | VK_DOWN, _) | (VK_RETURN, None) => {
                    state.view.borrow_mut().move_cursor(if key == VK_UP { -1 } else { 1 });
                    redraw();
                }
                (VK_LEFT, Some(row)) => event(ConfigEvent::Back(row)),
                (VK_RIGHT, Some(row)) => event(ConfigEvent::Forward(row)),
                (VK_SPACE | VK_RETURN, Some(row)) => event(ConfigEvent::Primary(row)),
                (VK_DELETE, Some(row)) => event(ConfigEvent::Clear(row)),
                _ => {}
            }
        }
        WM_COMMAND => match (wparam & 0xFFFF, (wparam >> 16) as u32) {
            (ID_SEARCH, 0x0300 /* EN_CHANGE */ | 0x0100 /* EN_SETFOCUS */) => event(ConfigEvent::Search),
            (ID_APP | ID_CLASS, 0x0300 /* EN_CHANGE */) => event(ConfigEvent::RuleTyped { commit: false }),
            (ID_APP | ID_CLASS, 0x0200 /* EN_KILLFOCUS */) => event(ConfigEvent::RuleTyped { commit: true }),
            _ => {}
        },
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
            let dc = wparam as HDC;
            let palette = state.view.borrow().palette;
            SetTextColor(dc, colorref(palette.text));
            SetBkColor(dc, colorref(palette.surface));
            SetDCBrushColor(dc, colorref(palette.surface));
            return GetStockObject(DC_BRUSH) as LRESULT;
        }
        WM_DPICHANGED => {
            let dpi = (wparam & 0xFFFF) as f64;
            if dpi > 0.0 && lparam != 0 {
                let suggested = &*(lparam as *const RECT);
                SetWindowPos(hwnd, null_mut(), suggested.left, suggested.top, suggested.right - suggested.left, suggested.bottom - suggested.top, SWP_NOZORDER | SWP_NOACTIVATE);
                event(ConfigEvent::DpiChanged(((dpi / 96.0) * 1000.0).round() as u32));
            }
        }
        WM_CLOSE => event(ConfigEvent::Close),
        WM_ACTIVATE => {
            if wparam & 0xFFFF != WA_INACTIVE as usize {
                event(ConfigEvent::Activated);
            } else {
                event(ConfigEvent::Deactivated);
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    0
}

/// The window behind the eyedropper (see `NativeConfigHost::start_window_picker`).
unsafe extern "system" fn picker_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let over = matches!(msg, WM_LBUTTONUP | WM_RBUTTONUP | WM_KEYDOWN) || msg == WM_ACTIVATE && wparam & 0xFFFF == WA_INACTIVE as usize;
    if !over {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    if PICKING.swap(false, Ordering::SeqCst) {
        ShowWindow(hwnd, SW_HIDE); // what was clicked is underneath
        let mut point = POINT { x: 0, y: 0 };
        GetCursorPos(&mut point);
        let picked = if msg == WM_LBUTTONUP { GetAncestor(WindowFromPoint(point), GA_ROOT) } else { null_mut() };
        _ = post(Msg::Ui(UiEvent::Config(ConfigEvent::Picked(picked as WindowId))));
        DestroyWindow(hwnd);
    }
    0
}

pub struct NativeConfigHost {
    pub(super) hwnd: HWND,
    /// Search, RuleApp, RuleClass, Source.
    edits: [HWND; 4],
    scale: f64,
    custom_colors: [u32; 16],
    font: Cell<isize>,
    /// Heap-pinned window state referenced via `GWLP_USERDATA`; detached in `Drop` before `DestroyWindow`.
    #[allow(dead_code)]
    state: Box<WindowState>,
    #[cfg(test)]
    test_clipboard: RefCell<String>,
}

impl Drop for NativeConfigHost {
    fn drop(&mut self) {
        unsafe {
            // Detach GWLP_USERDATA before DestroyWindow so WM_DESTROY/WM_NCDESTROY never dereferences `self.state`.
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            DestroyWindow(self.hwnd);
            if self.font.get() != 0 {
                DeleteObject(self.font.get() as _);
            }
        }
    }
}

impl NativeConfigHost {
    pub fn open(view: Rc<RefCell<View>>, scale: f64) -> Self {
        let class_name = wide(CLASS_NAME);
        let s = |v: i32| (v as f64 * scale).round() as i32;
        let hwnd = unsafe {
            let mut class: WNDCLASSW = std::mem::zeroed();
            class.lpfnWndProc = Some(config_proc);
            class.lpszClassName = class_name.as_ptr();
            class.hbrBackground = GetStockObject(BLACK_BRUSH);
            class.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
            RegisterClassW(&class);
            let mut frame = RECT { left: 0, top: 0, right: s(WIDTH), bottom: s(HEIGHT) };
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
            AdjustWindowRectEx(&mut frame, style, 0, 0);
            let (width, height) = (frame.right - frame.left, frame.bottom - frame.top);
            let (x, y) = ((GetSystemMetrics(SM_CXSCREEN) - width) / 2, (GetSystemMetrics(SM_CYSCREEN) - height) / 2);
            let hwnd = CreateWindowExW(if cfg!(test) { WS_EX_TOOLWINDOW } else { 0 }, class_name.as_ptr(), wide("tiler").as_ptr(), style, x.max(0), y.max(0), width, height, null_mut(), null_mut(), null_mut(), null());
            super::set_window_icon(hwnd);
            hwnd
        };
        let edit = |style: u32, x: i32, y: i32, width: i32, height: i32, id: usize| unsafe {
            CreateWindowExW(0, wide("EDIT").as_ptr(), null(), WS_CHILD | WS_TABSTOP | style, s(x), s(y), s(width), s(height), hwnd, id as HMENU, null_mut(), null())
        };
        const LINES: u32 = WS_VSCROLL | (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32;
        let edits = [
            edit(ES_AUTOHSCROLL as u32, SEARCH_BOX.0, EDIT_TOPS[0], SEARCH_BOX.1, 18, ID_SEARCH),
            edit(ES_AUTOHSCROLL as u32, BOX_LEFT, 0, BOX_RIGHT - BOX_LEFT, 18, ID_APP),
            edit(ES_AUTOHSCROLL as u32, BOX_LEFT, 0, BOX_RIGHT - BOX_LEFT, 18, ID_CLASS),
            edit(LINES, LEFT, EDIT_TOPS[1], RIGHT - LEFT + 8, EDITOR_BOTTOM - EDITOR_TOP - 16, ID_SOURCE),
        ];
        for (edit, cue) in [(edits[0], "search\u{2026}"), (edits[1], "any app"), (edits[2], "any window class")] {
            unsafe { SendMessageW(edit, EM_SETCUEBANNER, 1, wide(cue).as_ptr() as LPARAM) };
        }
        let state = Box::new(WindowState { view, back_buffer: RefCell::new(None) });
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, &*state as *const WindowState as isize) };
        NativeConfigHost {
            hwnd,
            edits,
            scale,
            custom_colors: [0xFFFFFF; 16],
            font: Cell::new(0),
            state,
            #[cfg(test)]
            test_clipboard: RefCell::new(String::new()),
        }
    }

    fn edit_hwnd(&self, field: TextField) -> HWND {
        match field {
            TextField::Search => self.edits[0],
            TextField::RuleApp => self.edits[1],
            TextField::RuleClass => self.edits[2],
            TextField::Source => self.edits[3],
        }
    }

    #[cfg(test)]
    pub(super) fn picture(&self) -> Option<Bitmap> {
        let mut client = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe { GetClientRect(self.hwnd, &mut client) };
        let mut canvas = Canvas::new(client.right, client.bottom)?;
        paint(&mut self.state.view.borrow_mut(), &mut canvas);
        let canvas = Bitmap::of(&canvas)?;
        for &edit in self.edits.iter().filter(|&&edit| unsafe { GetWindowLongW(edit, GWL_STYLE) } as u32 & WS_VISIBLE != 0) {
            unsafe {
                let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                GetWindowRect(edit, &mut r);
                MapWindowPoints(null_mut(), self.hwnd, &mut r as *mut RECT as *mut POINT, 2);
                SetViewportOrgEx(canvas.dc, r.left, r.top, null_mut());
                SendMessageW(edit, WM_PRINT, canvas.dc as WPARAM, (PRF_CLIENT | PRF_NONCLIENT | PRF_ERASEBKGND) as LPARAM);
                SetViewportOrgEx(canvas.dc, 0, 0, null_mut());
            }
        }
        Some(canvas)
    }

    #[cfg(test)]
    pub(super) fn spot(&self, column: usize, row: Option<usize>) -> LPARAM {
        self.spot_of(row.map_or(Hit::Line(column, None), |row| Hit::Cell(column, row)))
    }

    #[cfg(test)]
    pub(super) fn spot_of(&self, wanted: Hit) -> LPARAM {
        let r = self.place_of(wanted);
        ((((r.top + r.bottom) / 2) << 16) | ((r.left + r.right) / 2)) as LPARAM
    }

    #[cfg(test)]
    pub(super) fn place_of(&self, wanted: Hit) -> Rect {
        self.state.view.borrow().hits.iter().find(|hit| hit.1 == wanted).map(|hit| hit.0).expect("it is in the window")
    }
}

impl ConfigHost for NativeConfigHost {
    fn focus(&self) {
        unsafe {
            ShowWindow(self.hwnd, SW_SHOWNORMAL);
            SetForegroundWindow(self.hwnd);
        }
    }

    fn invalidate(&self) {
        unsafe { InvalidateRect(self.hwnd, null(), 0) };
    }

    fn dress(&self, palette: Palette, font_family: &str, scale: f64) {
        let dark = !theme::ink::light(palette.background);
        unsafe {
            // Greyscale smoothing (4), matching painted cosmic-text output.
            let font = CreateFontW(-((13.0 * scale).round() as i32), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 4, 0, wide(font_family).as_ptr()) as isize;
            for (attribute, value) in [
                (DWMWA_USE_IMMERSIVE_DARK_MODE, dark as u32),
                (DWMWA_CAPTION_COLOR, colorref(palette.background)),
                (DWMWA_TEXT_COLOR, colorref(palette.muted)),
                (DWMWA_BORDER_COLOR, colorref(palette.border)),
            ] {
                DwmSetWindowAttribute(self.hwnd, attribute as u32, &value as *const u32 as *const _, 4);
            }
            for edit in self.edits {
                SendMessageW(edit, WM_SETFONT, font as WPARAM, 1);
                SetWindowTheme(edit, wide(if dark { "DarkMode_Explorer" } else { "Explorer" }).as_ptr(), null());
            }
            let old = self.font.replace(font);
            if old != 0 {
                DeleteObject(old as _);
            }
        }
    }

    fn place_fields(&self, layout: &FieldLayout, scale: f64) {
        let s = |v: f64| (v * scale).round() as i32;
        let place = |edit: HWND, (x, y, w, h, visible): (f64, f64, f64, f64, bool)| unsafe {
            SetWindowPos(edit, null_mut(), s(x), s(y), s(w), s(h), SWP_NOZORDER | SWP_NOACTIVATE);
            ShowWindow(edit, if visible { SW_SHOW } else { SW_HIDE });
        };
        place(self.edits[0], layout.search);
        place(self.edits[1], layout.rule_app);
        place(self.edits[2], layout.rule_class);
        let (sx, sy, sw, sh, svis, sro) = layout.source;
        unsafe { SendMessageW(self.edits[3], EM_SETREADONLY, sro as WPARAM, 0) };
        place(self.edits[3], (sx, sy, sw, sh, svis));
    }

    fn field_text(&self, field: TextField) -> String {
        let edit = self.edit_hwnd(field);
        let mut buf = vec![0u16; unsafe { GetWindowTextLengthW(edit) }.max(0) as usize + 1];
        let len = unsafe { GetWindowTextW(edit, buf.as_mut_ptr(), buf.len() as i32) };
        let text = String::from_utf16_lossy(&buf[..len.max(0) as usize]);
        if field == TextField::Source { text.replace("\r\n", "\n") } else { text }
    }

    fn set_field_text(&self, field: TextField, text: &str) {
        let edit = self.edit_hwnd(field);
        let converted;
        let out = if field == TextField::Source {
            converted = text.replace("\r\n", "\n").replace('\n', "\r\n");
            &converted
        } else {
            text
        };
        unsafe { SetWindowTextW(edit, wide(out).as_ptr()) };
    }

    fn field_modified(&self, field: TextField) -> bool {
        unsafe { SendMessageW(self.edit_hwnd(field), EM_GETMODIFY, 0, 0) != 0 }
    }

    fn focus_field(&self, field: Option<TextField>, select_all: bool, caret_end: bool) {
        unsafe {
            match field {
                None => _ = SetFocus(self.hwnd),
                Some(field) => {
                    let edit = self.edit_hwnd(field);
                    SetFocus(edit);
                    if select_all {
                        SendMessageW(edit, EM_SETSEL, 0, -1);
                    } else if caret_end {
                        SendMessageW(edit, EM_SETSEL, i32::MAX as WPARAM, i32::MAX as LPARAM);
                    }
                }
            }
        }
    }

    fn clipboard_get(&self) -> String {
        #[cfg(test)]
        {
            return self.test_clipboard.borrow().clone();
        }
        #[cfg(not(test))]
        unsafe {
            if OpenClipboard(self.hwnd) == 0 {
                return String::new();
            }
            let handle = GetClipboardData(CF_UNICODETEXT);
            let text = if !handle.is_null() {
                let ptr = GlobalLock(handle as HGLOBAL) as *const u16;
                if !ptr.is_null() {
                    let mut len = 0usize;
                    while *ptr.add(len) != 0 {
                        len += 1;
                    }
                    let slice = std::slice::from_raw_parts(ptr, len);
                    let s = String::from_utf16_lossy(slice);
                    GlobalUnlock(handle as HGLOBAL);
                    s
                } else {
                    String::new()
                }
            } else {
                String::new()
            };
            CloseClipboard();
            text
        }
    }

    fn clipboard_set(&self, text: &str) {
        #[cfg(test)]
        {
            *self.test_clipboard.borrow_mut() = text.to_string();
            return;
        }
        #[cfg(not(test))]
        unsafe {
            if OpenClipboard(self.hwnd) == 0 {
                return;
            }
            EmptyClipboard();
            let utf16 = wide(text);
            let bytes = utf16.len() * size_of::<u16>();
            let mem = GlobalAlloc(GMEM_MOVEABLE, bytes);
            if !mem.is_null() {
                let dst = GlobalLock(mem) as *mut u16;
                if !dst.is_null() {
                    std::ptr::copy_nonoverlapping(utf16.as_ptr(), dst, utf16.len());
                    GlobalUnlock(mem);
                    if SetClipboardData(CF_UNICODETEXT, mem as HANDLE).is_null() {
                        GlobalFree(mem);
                    }
                } else {
                    GlobalFree(mem);
                }
            }
            CloseClipboard();
        }
    }

    fn pick_color(&mut self, current: u32) -> Option<u32> {
        let swap = |c: u32| (c & 0xFF) << 16 | c & 0xFF00 | c >> 16;
        let mut choice: CHOOSECOLORW = unsafe { std::mem::zeroed() };
        choice.lStructSize = size_of::<CHOOSECOLORW>() as u32;
        choice.hwndOwner = self.hwnd;
        choice.rgbResult = swap(current);
        choice.lpCustColors = self.custom_colors.as_mut_ptr();
        choice.Flags = CC_FULLOPEN | CC_RGBINIT;
        (unsafe { ChooseColorW(&mut choice) } != 0).then(|| swap(choice.rgbResult))
    }

    fn popup_menu(&self, items: &[MenuItem], client_pos: Option<Point>) -> usize {
        let mut at = POINT { x: 0, y: 0 };
        unsafe {
            if let Some(pos) = client_pos {
                at = POINT { x: pos.x, y: pos.y };
                ClientToScreen(self.hwnd, &mut at);
            } else {
                GetCursorPos(&mut at);
            }
        }
        super::menu(self.hwnd, items, at)
    }

    fn start_window_picker(&self) {
        let class_name = wide("TilerPicker");
        unsafe {
            let mut class: WNDCLASSW = std::mem::zeroed();
            class.lpfnWndProc = Some(picker_proc);
            class.lpszClassName = class_name.as_ptr();
            class.hCursor = LoadCursorW(null_mut(), IDC_CROSS);
            RegisterClassW(&class);
            let [x, y, width, height] = [SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN].map(|metric| GetSystemMetrics(metric));
            let picker = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW, class_name.as_ptr(), null(), WS_POPUP, x, y, width, height, self.hwnd, null_mut(), null_mut(), null());
            SetLayeredWindowAttributes(picker, 0, 1, LWA_ALPHA);
            PICKING.store(true, Ordering::SeqCst);
            ShowWindow(picker, SW_SHOW);
            SetForegroundWindow(picker);
        }
    }

    fn window_center(&self) -> Option<Point> {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe { GetWindowRect(self.hwnd, &mut r) };
        Some(Point::new((r.left + r.right) / 2, (r.top + r.bottom) / 2))
    }

    fn scale(&self) -> f64 {
        self.scale
    }

    fn set_scale(&mut self, scale: f64) {
        self.scale = scale;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ConfigWindow, ADDED, DELETED_CELL, FIRST_RULE, REMOVED, RESTORED};
    use crate::grid::{Grid, Wide};
    use crate::platform::Display;
    use crate::render::settings::{legend, KEYS, LAYOUTS_PAGE, REORDER, SHARING, THEME, WELCOME};
    use crate::settings::{Does, Rule, Settings};
    use crate::ui::ConfigOutcome;

    const WIDE: Rect = Rect::new(0, 0, 1920, 1080);
    const UPRIGHT: Rect = Rect::new(1920, 0, 3000, 1920);

    fn displays(bounds: &[Rect]) -> Vec<Display> {
        let display = |(at, &bounds): (usize, &Rect)| Display { name: format!("\\\\.\\DISPLAY{}", at + 1), id: format!("display {}", at + 1), label: String::new(), bounds, work_area: bounds, scaling: 1.0, refresh_rate: 60, primary: at == 0 };
        bounds.iter().enumerate().map(display).collect()
    }

    fn grid_page(settings: &Settings, bounds: &[Rect]) -> ConfigWindow {
        let mut config = ConfigWindow::hidden(settings, 1.0);
        config.set_displays(displays(bounds));
        config.on_event(ConfigEvent::Nav(GRID));
        config.on_event(ConfigEvent::Display(0));
        config
    }

    fn ctrl(down: bool) {
        unsafe {
            let mut keyboard = [0u8; 256];
            GetKeyboardState(keyboard.as_mut_ptr());
            keyboard[VK_CONTROL as usize] = if down { 0x80 } else { 0 };
            SetKeyboardState(keyboard.as_ptr());
        }
    }

    fn drain_events() -> Vec<ConfigEvent> {
        super::super::QUEUE.with_borrow_mut(|queue| {
            queue
                .drain(..)
                .filter_map(|msg| match msg {
                    Msg::Ui(UiEvent::Config(ev)) => Some(ev),
                    _ => None,
                })
                .collect()
        })
    }

    fn keyed(config: &ConfigWindow, key: u16) -> Vec<ConfigEvent> {
        unsafe { SendMessageW(config.host().hwnd, WM_KEYDOWN, key as WPARAM, 0) };
        drain_events()
    }

    fn clicked(config: &mut ConfigWindow, moves: &[(u32, LPARAM)]) {
        moves.iter().for_each(|&(message, at)| _ = unsafe { SendMessageW(config.host().hwnd, message, 0, at) });
        for ev in drain_events() {
            config.on_event(ev);
        }
        let _ = config.host().picture();
    }

    #[test]
    fn the_grid_tools_do_what_they_say() {
        let settings = Settings { grid: 1, grids: vec![Grid::regular(2, 1, Wide::None, 50)], ..Settings::default() };
        let mut config = grid_page(&settings, &[WIDE, UPRIGHT]);
        let columns = |config: &ConfigWindow, display: &str| config.draft.grid_for(display).map(|grid| grid.columns().iter().map(|column| column.rows().len()).collect::<Vec<_>>());
        let labels = |items: Vec<(usize, String, bool)>| items.into_iter().map(|item| item.1).collect::<Vec<_>>();
        let usable = |config: &ConfigWindow| config.view().borrow().buttons.iter().map(|button| button.why.is_empty()).collect::<Vec<_>>();
        let selected = |config: &ConfigWindow| config.view().borrow().selected;
        let menu = config.menu_items(true);
        assert_eq!((usable(&config), (1..=8).collect::<Vec<_>>()), (menu.iter().map(|item| item.2).collect(), menu.iter().map(|item| item.0).collect()));
        assert_eq!(["Add a column to the left\tCtrl+Left", "Add a column to the right\tCtrl+Right", "Add a cell above\tCtrl+Up", "Add a cell below\tCtrl+Down", "Delete cell\tDel"], labels(menu)[..5]);
        assert_eq!(vec!["New grid", "Even out", "Delete grid"], labels(config.menu_items(false)));
        config.view().borrow_mut().selected = Some((0, 0));
        let mut done = Vec::new();
        for tool in [Tool::AddLeft, Tool::AddBelow, Tool::AddAbove, Tool::AddRight] {
            config.on_event(ConfigEvent::Tool(tool as usize));
            done.push((columns(&config, "display 1").unwrap(), selected(&config).unwrap()));
        }
        assert_eq!(vec![(vec![1, 1, 1], (0, 0)), (vec![2, 1, 1], (0, 1)), (vec![3, 1, 1], (0, 1)), (vec![3, 1, 1, 1], (1, 0))], done);
        let _ = config.host().picture();
        let fourth = config.host().spot(3, Some(0));
        clicked(&mut config, &[(WM_MOUSEMOVE, fourth)]);
        let below = config.host().spot_of(Hit::Tool(Tool::AddBelow, Some((3, 0))));
        clicked(&mut config, &[(WM_MOUSEMOVE, below), (WM_LBUTTONDOWN, below), (WM_LBUTTONUP, below)]);
        assert_eq!((Some(vec![3, 1, 1, 2]), Some((3, 1))), (columns(&config, "display 1"), selected(&config)));
        unsafe { SendMessageW(config.host().hwnd, WM_KEYDOWN, VK_DELETE as WPARAM, 0) };
        clicked(&mut config, &[]);
        assert_eq!((Some(vec![3, 1, 1, 1]), format!("{DELETED_CELL} Also used on display 2.")), (columns(&config, "display 1"), config.said()));
        config.on_event(ConfigEvent::Tool(Tool::EvenOut as usize));
        let grid = config.draft.grid_for("display 1").unwrap();
        assert_eq!([25, 25, 25, 25, 33], [grid.share(0, None), grid.share(1, None), grid.share(2, None), grid.share(3, None), grid.share(0, Some(0))]);
        config.on_event(ConfigEvent::Tool(Tool::NewGrid as usize));
        assert_eq!((2, 2, 2, Some(grid)), (config.draft.grids.len(), config.draft.grid_number("display 1"), config.draft.grid, config.draft.grid_for("display 1")));
        assert_eq!((1, 2), (config.draft.grid_number("display 2"), config.draft.grid_number("not seen yet")));
        config.on_event(ConfigEvent::Tool(Tool::DeleteGrid as usize));
        assert_eq!((1, 0, 0), (config.draft.grids.len(), config.draft.grid_number("display 1"), config.draft.grid));
        assert_eq!(vec![false, false, false, false, false, true, false, false], usable(&config));
        config.on_event(ConfigEvent::Display(1));
        config.view().borrow_mut().selected = Some((0, 0));
        assert_eq!(["Add a cell to the left\tCtrl+Left", "Add a cell to the right\tCtrl+Right", "Add a row above\tCtrl+Up", "Add a row below\tCtrl+Down"], labels(config.menu_items(true))[..4]);
        config.on_event(ConfigEvent::Tool(Tool::AddRight as usize));
        assert_eq!((Some(vec![4, 1, 1, 1]), Some((0, 1))), (columns(&config, "display 2"), selected(&config)));
    }

    #[test]
    fn the_gallery_chooses_for_one_display() {
        let mut config = grid_page(&Settings { grid: 1, ..Settings::default() }, &[WIDE, UPRIGHT, Rect::new(0, -1080, 1920, 0)]);
        let numbers = |config: &ConfigWindow| ["display 1", "display 2", "display 3", "not seen yet"].map(|display| config.draft.grid_number(display));
        let gallery = |config: &ConfigWindow| {
            let view = config.view().borrow();
            (view.in_use, view.gallery.iter().map(|thumb| thumb.others.clone()).collect::<Vec<_>>())
        };
        config.on_event(ConfigEvent::Display(1));
        let _ = config.host().picture();
        let third = config.host().spot_of(Hit::Grid(3));
        clicked(&mut config, &[(WM_LBUTTONDOWN, third), (WM_LBUTTONUP, third)]);
        assert_eq!(([1, 3, 1, 1], (3, vec![vec![], vec![1, 3], vec![], vec![], vec![]])), (numbers(&config), gallery(&config)));
        config.on_event(ConfigEvent::Display(2));
        let none = config.host().spot_of(Hit::Grid(0));
        clicked(&mut config, &[(WM_LBUTTONDOWN, none), (WM_LBUTTONUP, none)]);
        config.on_event(ConfigEvent::Display(0));
        let fourth = config.host().spot_of(Hit::Grid(4));
        clicked(&mut config, &[(WM_LBUTTONDOWN, fourth), (WM_LBUTTONUP, fourth)]);
        assert_eq!(([4, 3, 0, 4], (4, vec![vec![3], vec![], vec![], vec![2], vec![]])), (numbers(&config), gallery(&config)));
        config.draft.grids = vec![Grid::regular(6, 4, Wide::None, 50); crate::settings::MOST_GRIDS];
        for display in [0, 1] {
            config.on_event(ConfigEvent::Display(display));
            let _ = config.host().picture();
            let drawn = config.view().borrow().hits.iter().filter(|hit| matches!(hit.1, Hit::Grid(_) | Hit::Tool(Tool::NewGrid, None))).map(|hit| hit.0).collect::<Vec<_>>();
            assert_eq!(crate::settings::MOST_GRIDS + 2, drawn.len());
            assert!(drawn.windows(2).all(|pair| pair[0].right < pair[1].left && pair[0].top == pair[1].top) && drawn[0].left >= LEFT && drawn.last().unwrap().right <= RIGHT, "{drawn:?}");
        }
    }

    #[test]
    fn the_grid_page_works_with_keys() {
        let mut config = grid_page(&Settings { grid: 1, ..Settings::default() }, &[WIDE, UPRIGHT]);
        let press = |config: &mut ConfigWindow, key: u16| {
            unsafe { SendMessageW(config.host().hwnd, WM_KEYDOWN, key as WPARAM, 0) };
            clicked(config, &[]);
        };
        let labels = |config: &ConfigWindow| config.view().borrow().rows.iter().map(|row| row.label.clone()).collect::<Vec<_>>();
        let columns = |config: &ConfigWindow| config.draft.grid_for("display 1").map(|grid| grid.columns().iter().map(|column| column.rows().len()).collect::<Vec<_>>());
        assert_eq!(vec!["display", "tile on every display", "grid", "cell", "width of cell 1"], labels(&config));
        press(&mut config, VK_DOWN);
        press(&mut config, VK_RIGHT);
        assert_eq!("display 2", config.shown());
        press(&mut config, VK_LEFT);
        press(&mut config, VK_DOWN);
        press(&mut config, VK_DOWN);
        press(&mut config, VK_RIGHT);
        assert_eq!(2, config.draft.grid_number("display 1"));
        press(&mut config, VK_DOWN);
        press(&mut config, VK_RIGHT);
        let second = {
            let v = config.view().borrow();
            (v.cells[1].column, v.cells[1].row)
        };
        assert_eq!(Some(second), config.view().borrow().selected);
        assert!(matches!(keyed(&config, VK_RETURN)[..], [ConfigEvent::Menu(3)]));
        ctrl(true);
        press(&mut config, VK_DOWN);
        ctrl(false);
        let mut two = vec![1, 1, 1];
        two[second.0] = 2;
        assert_eq!((Some(two), Some((second.0, 1))), (columns(&config), config.view().borrow().selected));
        press(&mut config, VK_DELETE);
        assert_eq!(Some(vec![1, 1, 1]), columns(&config));
        let width = |config: &ConfigWindow| config.draft.grid_for("display 1").unwrap().share(second.0, None);
        let before = width(&config);
        press(&mut config, VK_DOWN);
        press(&mut config, VK_RIGHT);
        assert_eq!(before + 1, width(&config));
        ctrl(true);
        press(&mut config, 0x5A);
        let undone = width(&config);
        press(&mut config, 0x59);
        ctrl(false);
        assert_eq!((before, before + 1), (undone, width(&config)));
        press(&mut config, VK_UP);
        press(&mut config, VK_UP);
        assert!(matches!(keyed(&config, VK_RETURN)[..], [ConfigEvent::Menu(2)]));
        let grid = config.draft.grid_for("display 1");
        let line = config.host().place_of(Hit::Line(0, None));
        let at = |x: i32| ((line.top + line.height() / 4) << 16 | x) as LPARAM;
        clicked(&mut config, &[(WM_LBUTTONDOWN, at(line.center().x)), (WM_MOUSEMOVE, at(line.center().x + 60))]);
        assert!(config.view().borrow().grid != grid);
        press(&mut config, VK_ESCAPE);
        assert!((config.view().borrow().grab.is_none(), config.view().borrow().grid) == (true, grid) && config.draft.grid_for("display 1") == grid);
    }

    #[test]
    fn the_rules_page_works_with_keys() {
        let mut config = ConfigWindow::hidden(&Settings::default(), 1.0);
        config.on_event(ConfigEvent::Nav(RULES));
        let initial = config.draft.window_rules.len();
        let count = |config: &ConfigWindow| config.draft.window_rules.len();
        let pressed = |config: &mut ConfigWindow, key| keyed(config, key).into_iter().map(|ev| config.on_event(ev)).last();
        pressed(&mut config, VK_DOWN);
        pressed(&mut config, VK_DOWN);
        pressed(&mut config, VK_RETURN);
        assert_eq!((initial + 1, Some(0), ADDED), (count(&config), config.view().borrow().rule, config.said().as_str()));
        assert_eq!(config.host().edits[1], unsafe { GetFocus() });
        config.host().set_field_text(TextField::RuleApp, "notepad");
        pressed(&mut config, VK_DOWN);
        assert_eq!(("notepad", Some(1)), (config.draft.window_rules[0].app.as_str(), config.view().borrow().cursor));
        pressed(&mut config, VK_DOWN);
        pressed(&mut config, VK_RIGHT);
        assert_eq!(Does::OpenFloating, config.draft.window_rules[0].does);
        pressed(&mut config, VK_DOWN);
        pressed(&mut config, VK_RETURN);
        assert!(!config.draft.window_rules[0].on);
        pressed(&mut config, VK_DOWN);
        pressed(&mut config, VK_RIGHT);
        assert_eq!((Some(1), "notepad"), (config.view().borrow().rule, config.draft.window_rules[1].app.as_str()));
        pressed(&mut config, VK_ESCAPE);
        assert_eq!((None, Some(FIRST_RULE + 1)), (config.view().borrow().rule, config.view().borrow().cursor));
        let Some(ConfigOutcome::Saved { settings, .. }) = pressed(&mut config, VK_SPACE) else { panic!("not saved") };
        assert!(settings.window_rules[1].on);
        config.on_event(ConfigEvent::Order { row: FIRST_RULE + 1, down: false });
        assert_eq!(("notepad", Some(FIRST_RULE)), (config.draft.window_rules[0].app.as_str(), config.view().borrow().cursor));
        pressed(&mut config, VK_DELETE);
        assert_eq!((initial, REMOVED), (count(&config), config.said().as_str()));
        config.on_event(ConfigEvent::Undo { redo: false });
        assert_eq!((initial + 1, "notepad", RESTORED), (count(&config), config.draft.window_rules[0].app.as_str(), config.said().as_str()));
        config.on_event(ConfigEvent::Undo { redo: false });
        assert_eq!("Nothing to undo.", config.said());
    }

    #[test]
    fn every_legend_line_does_what_it_says() {
        let rules = vec![Rule { app: "a".into(), class: String::new(), does: Does::NeverTile, on: true }, Rule { app: "b".into(), class: String::new(), does: Does::NeverTile, on: true }];
        let mut config = ConfigWindow::hidden(&Settings { window_rules: rules, grid: 1, ..Settings::default() }, 1.0);
        config.set_displays(displays(&[WIDE, UPRIGHT]));
        let kind = |ev: &ConfigEvent| std::mem::discriminant(ev);
        let states: [(usize, &str); 16] = [(SEARCH, "found"), (WELCOME, ""), (HOME, ""), (0, ""), (LAYOUTS_PAGE, ""), (LAYOUTS_PAGE, "editor"), (GRID, ""), (THEME, ""), (KEYS, ""), (RULES, ""), (RULES, "open"), (crate::render::settings::EXPERIMENTS, ""), (SHARING, ""), (ABOUT, ""), (ABOUT, "editor"), (THEME, "editor")];
        for (page, state) in states {
            config.on_event(ConfigEvent::Nav(HOME));
            config.on_event(ConfigEvent::Nav(page));
            match state {
                "open" => config.on_event(ConfigEvent::Primary(FIRST_RULE)),
                "found" => {
                    config.host().set_field_text(TextField::Search, "gap");
                    config.on_event(ConfigEvent::Search)
                }
                "editor" => {
                    let row = config.view().borrow().rows.iter().position(|row| matches!(row.field, crate::render::settings::Field::Edit(_)) || row.label == "license").unwrap();
                    config.on_event(ConfigEvent::Primary(row))
                }
                _ => ConfigOutcome::Nothing,
            };
            let first = {
                let view = config.view().borrow();
                view.rows
                    .iter()
                    .position(|row| row.enabled && !matches!(row.field, Field::Heading(_) | Field::Pattern(_)) && (page != RULES || state == "open" || matches!(row.field, Field::Rule(_))) && (page != GRID || row.field == Field::Cell))
            };
            {
                let mut view = config.view().borrow_mut();
                view.cursor = first.filter(|_| !view.editor());
            }
            let items = legend(&config.view().borrow());
            for (key, does) in items {
                let what = format!("{page} {state}: {key} {does}");
                keyed(&config, 0);
                let sent: Vec<ConfigEvent> = match key {
                    "\u{2191}\u{2193}" => {
                        let (before, rows) = {
                            let view = config.view().borrow();
                            (view.cursor, view.rows.iter().filter(|row| row.enabled && !matches!(row.field, Field::Heading(_))).count())
                        };
                        keyed(&config, VK_DOWN);
                        assert!(rows < 2 || before != config.view().borrow().cursor, "{what}");
                        keyed(&config, VK_UP);
                        continue;
                    }
                    "\u{2190}\u{2192}" => [keyed(&config, VK_LEFT), keyed(&config, VK_RIGHT)].concat(),
                    "enter" => keyed(&config, VK_RETURN),
                    "space" => keyed(&config, VK_SPACE),
                    "tab" => keyed(&config, VK_TAB),
                    "esc" => keyed(&config, VK_ESCAPE),
                    "del" => keyed(&config, VK_DELETE),
                    "1\u{2013}9" => keyed(&config, 0x32),
                    "ctrl+z" | "ctrl+y" | REORDER => {
                        ctrl(true);
                        let sent = keyed(&config, match key { "ctrl+z" => 0x5A, "ctrl+y" => 0x59, _ => VK_DOWN });
                        ctrl(false);
                        sent
                    }
                    _ => panic!("{what}: no such key"),
                };
                let wanted: Vec<ConfigEvent> = match (key, does) {
                    ("\u{2190}\u{2192}", _) => vec![ConfigEvent::Back(0), ConfigEvent::Forward(0)],
                    ("enter", "menu") => vec![ConfigEvent::Menu(0)],
                    ("enter", _) => vec![ConfigEvent::Primary(0)],
                    ("space", _) => vec![ConfigEvent::Direct(0)],
                    ("tab", _) => vec![ConfigEvent::Nav(0)],
                    ("esc", "back") => vec![ConfigEvent::Edit(0)],
                    ("esc", _) => vec![ConfigEvent::Close],
                    ("del", _) if page == GRID => vec![ConfigEvent::Tool(0)],
                    ("del", _) => vec![ConfigEvent::Clear(0)],
                    ("1\u{2013}9", _) => vec![ConfigEvent::Display(0)],
                    ("ctrl+z" | "ctrl+y", _) => vec![ConfigEvent::Undo { redo: false }],
                    _ => vec![ConfigEvent::Order { row: 0, down: false }],
                };
                assert_eq!(wanted.iter().map(kind).collect::<Vec<_>>(), sent.iter().map(kind).collect::<Vec<_>>(), "{what}");
            }
            if config.view().borrow().editor() {
                config.on_event(ConfigEvent::Edit(0));
            }
        }
    }

    #[test]
    fn home_and_about_are_found_both_ways() {
        let mut config = ConfigWindow::hidden(&Settings::default(), 1.0);
        config.on_event(ConfigEvent::Nav(HOME));
        let page = |config: &ConfigWindow| config.view().borrow().page;
        assert_eq!(HOME, page(&config));
        let mut seen = vec![page(&config)];
        for _ in 0..PAGES.len() + 2 {
            let [ConfigEvent::Nav(next)] = keyed(&config, VK_TAB)[..] else { panic!() };
            config.on_event(ConfigEvent::Nav(next));
            seen.push(page(&config));
        }
        assert_eq!([vec![HOME], (0..PAGES.len()).collect(), vec![ABOUT, HOME]].concat(), seen);
        config.animate(false);
        let _ = config.host().picture();
        assert!(config.view().borrow().hits.iter().any(|hit| hit.1 == Hit::Nav(ABOUT) && hit.0.top > 400), "the credit");
        let door = config.row_of("shape a grid");
        config.on_event(ConfigEvent::Primary(door));
        assert_eq!(GRID, page(&config));
        config.on_event(ConfigEvent::Nav(ABOUT));
        let license = config.row_of("license");
        config.on_event(ConfigEvent::Primary(license));
        assert!(config.view().borrow().editor() && config.source().starts_with("MIT License"));
        assert_ne!(0, unsafe { GetWindowLongW(config.host().edits[3], GWL_STYLE) } as u32 & ES_READONLY as u32);
        assert!(matches!(config.on_event(ConfigEvent::Edit(0)), ConfigOutcome::Nothing));
        drop(config);
        let config = ConfigWindow::hidden(&Settings::default(), 1.0);
        assert_eq!(ABOUT, page(&config));
    }

    #[test]
    fn page_keys_and_scrollbar_drag_navigate_long_lists() {
        let mut config = ConfigWindow::hidden(&Settings::default(), 1.0);
        config.on_event(ConfigEvent::Nav(KEYS));
        config.animate(false);
        let _ = config.host().picture();
        // PageDown advances cursor and scroll; End jumps to last row; Home jumps back to top.
        keyed(&config, VK_NEXT);
        let after_pgdn = config.view().borrow().cursor.unwrap();
        assert!(after_pgdn > 5);
        keyed(&config, VK_END);
        let at_end = config.view().borrow().scroll;
        assert!(at_end > 0);
        keyed(&config, VK_HOME);
        assert_eq!(0, config.view().borrow().scroll);
        // Dragging the scrollbar thumb moves scroll directly.
        let _ = config.host().picture();
        let thumb = config.host().place_of(Hit::ScrollThumb);
        let track = config.host().place_of(Hit::ScrollTrack);
        let from = ((thumb.center().y) << 16 | thumb.center().x) as LPARAM;
        let to = ((track.bottom - 10) << 16 | thumb.center().x) as LPARAM;
        clicked(&mut config, &[(WM_LBUTTONDOWN, from), (WM_MOUSEMOVE, to), (WM_LBUTTONUP, to)]);
        assert!(config.view().borrow().scroll > 0);
    }
}
