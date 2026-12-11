//! The overlay: outlines and toasts.
//!
//! What they show is painted by `render::overlay`; here it goes on screen: the outlines as translucent
//! click-through layered windows, the toast as a layered window whose edge (border and corners) is in
//! the picture itself.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::window::wide;
use super::{post, Msg};
use crate::geom::{Point, Rect};
use crate::render::overlay::{icon_rect, paint_card, paint_icon, paint_toast, strips, toast_size};
use crate::render::{Canvas, OPAQUE};
use crate::theme::Theme;
use crate::ui::{approach, Clock, Frame, ToastRow};

/// What the window procedures need to paint.
#[derive(Default)]
struct Shared {
    theme: Option<Theme>,
    /// The colour of each outline's inside window.
    insides: HashMap<isize, u32>,
    /// The cursor over the cover (see `Overlay::cover`).
    cover: isize,
    /// How visible the toast is, 0 to 255.
    toast_level: f64,
}

thread_local! {
    static SHARED: RefCell<Shared> = RefCell::new(Shared::default());
}

/// 0xRRGGBB to a GDI COLORREF.
pub(super) fn colorref(rgb: u32) -> u32 {
    (rgb & 0xFF) << 16 | rgb & 0xFF00 | rgb >> 16
}

/// A finished picture as the system's bitmaps hold it (blue, green, red and alpha, premultiplied), in
/// a device context to be copied to a window or to update a layered one with.
pub(super) struct Bitmap {
    pub(super) dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u8,
    pub(super) width: i32,
    pub(super) height: i32,
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

impl Bitmap {
    /// A transparent bitmap; `None` for an empty size or when the system has run out of memory.
    pub(super) fn new(width: i32, height: i32) -> Option<Bitmap> {
        if width <= 0 || height <= 0 {
            return None;
        }
        unsafe {
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: width, biHeight: -height, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
            let mut bits = null_mut();
            let dc = CreateCompatibleDC(null_mut());
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            let previous = SelectObject(dc, bitmap);
            Some(Bitmap { dc, bitmap, previous, bits: bits as *mut u8, width, height })
        }
    }

    /// The canvas in the system's order of colours: the one place they are put in it.
    pub(super) fn of(canvas: &Canvas) -> Option<Bitmap> {
        let mut bitmap = Bitmap::new(canvas.width(), canvas.height())?;
        for (to, &[red, green, blue, alpha]) in bitmap.pixels().as_chunks_mut::<4>().0.iter_mut().zip(canvas.pixmap().data().as_chunks::<4>().0) {
            *to = [blue, green, red, alpha];
        }
        Some(bitmap)
    }

    /// Four bytes a pixel, top row first. What GDI drew is there once it is flushed (`GdiFlush`).
    pub(super) fn pixels(&mut self) -> &mut [u8] {
        // The DIB section holds exactly width * height pixels for as long as the bitmap lives.
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.width * self.height * 4) as usize) }
    }

    /// An icon with this picture. The system takes an icon's colours as they are, not multiplied by its alpha.
    fn icon(mut self) -> HICON {
        for pixel in self.pixels().as_chunks_mut::<4>().0.iter_mut().filter(|pixel| pixel[3] != 0) {
            let alpha = pixel[3] as u32;
            pixel[..3].iter_mut().for_each(|channel| *channel = ((*channel as u32 * 255 + alpha / 2) / alpha).min(255) as u8);
        }
        unsafe {
            let mask = CreateBitmap(self.width, self.height, 1, 1, null());
            // A bitmap cannot be handed over while it is selected into a device context.
            SelectObject(self.dc, self.previous);
            let icon = CreateIconIndirect(&ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: self.bitmap });
            self.previous = SelectObject(self.dc, self.bitmap);
            DeleteObject(mask);
            icon
        }
    }
}

/// The application's icon (see `render::overlay::logo`) in this colour, `size` pixels square.
pub(super) fn logo(size: i32, color: u32) -> HICON {
    crate::render::overlay::logo(size, color).as_ref().and_then(Bitmap::of).map_or(null_mut(), Bitmap::icon)
}

/// Shows a finished canvas in the client area `r` of a window, stretched to it where it is smaller.
pub(super) fn show(dc: HDC, canvas: &Canvas, r: RECT) {
    let Some(bitmap) = Bitmap::of(canvas) else { return };
    unsafe {
        if (bitmap.width, bitmap.height) == (r.right, r.bottom) {
            BitBlt(dc, 0, 0, r.right, r.bottom, bitmap.dc, 0, 0, SRCCOPY);
        } else {
            StretchBlt(dc, 0, 0, r.right, r.bottom, bitmap.dc, 0, 0, bitmap.width, bitmap.height, SRCCOPY);
        }
    }
}

fn client_rect(hwnd: HWND) -> RECT {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetClientRect(hwnd, &mut r) };
    r
}

unsafe extern "system" fn overlay_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let (key, kind) = (hwnd as isize, GetWindowLongPtrW(hwnd, GWLP_USERDATA));
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            let r = client_rect(hwnd);
            SHARED.with(|shared| {
                // Never painted while the state is being changed; skip the frame if it ever happens.
                let Ok(shared) = shared.try_borrow() else { return };
                let canvas = match kind {
                    // One colour throughout, however large: a pixel of it, stretched.
                    KIND_INSIDE => Canvas::new(1, 1).map(|mut canvas| {
                        canvas.rounded(Rect::new(0, 0, 1, 1), 0, 0, 0, OPAQUE | shared.insides.get(&key).copied().unwrap_or(0));
                        canvas
                    }),
                    _ => None, // the strips of an outline are drawn by `show_frame`, the toast by `show_toast`
                };
                if let Some(canvas) = canvas {
                    show(dc, &canvas, r);
                }
            });
            EndPaint(hwnd, &ps);
        }
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_SETCURSOR if kind == KIND_COVER => {
            SetCursor(SHARED.with_borrow(|s| s.cover) as HCURSOR);
            return 1;
        }
        // A release that reaches the cover is one the mouse hook did not take (the system drops hooks
        // that were slow): it ends the seam drag all the same.
        WM_LBUTTONUP if kind == KIND_COVER => {
            if crate::keys::left_button_event(false, |_| false, 0, 0, 0) {
                post(Msg::Input);
            }
        }
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    0
}

const OVERLAY_CLASS: &str = "TilerOverlay";
const KIND_FRAME: isize = 2;
const KIND_TOAST: isize = 3;
const KIND_INSIDE: isize = 4;
const KIND_COVER: isize = 5;

fn create_overlay(kind: isize) -> HWND {
    let (class, ex_style) = match kind {
        KIND_FRAME | KIND_INSIDE => (OVERLAY_CLASS, WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT),
        // Over everything, and drawn nowhere: it has no surface to show.
        KIND_COVER => (OVERLAY_CLASS, WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP),
        // Without the system's drop shadow, which is square and would show past round corners.
        _ => (OVERLAY_CLASS, WS_EX_TOPMOST | WS_EX_LAYERED),
    };
    unsafe {
        let hwnd = CreateWindowExW(ex_style | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, wide(class).as_ptr(), null(), WS_POPUP, 0, 0, 0, 0, null_mut(), null_mut(), null_mut(), null());
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, kind);
        // These fail harmlessly where the system does not know them (Windows 10, early Windows 11).
        let attribute = |id: i32, value: i32| DwmSetWindowAttribute(hwnd, id as u32, &value as *const i32 as *const _, 4) == 0;
        // The toast's picture has the pop-up's corners and border, whatever their size: the system
        // rounds and edges it no further, which would cut into them.
        if kind == KIND_TOAST {
            attribute(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND);
            attribute(DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE as i32);
        }
        hwnd
    }
}

fn place(hwnd: HWND, r: Rect, raise: bool) {
    let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW | if raise { 0 } else { SWP_NOZORDER };
    unsafe {
        SetWindowPos(hwnd, HWND_TOP, r.left, r.top, r.width(), r.height(), flags);
        InvalidateRect(hwnd, null(), 0);
    }
}

fn hide(hwnd: HWND) {
    unsafe { ShowWindow(hwnd, SW_HIDE) };
}

/// The click-through windows of one outline: four strips along its edges, which hold the ring and its
/// corners, one for the inside and one for the icon in its middle. However large the outline,
/// redrawing it touches only the strips, and that is what makes it cheap enough to animate.
type FrameWindows = [HWND; 6];

/// Shows the icon of an outline in the last of its windows, above the others (`raised`: one of
/// those was just put on top). It fades and travels with it, and is drawn again only when it changes.
fn show_icon(hwnd: HWND, frame: &Frame, before: Option<&Frame>, scale: f64, raised: bool) {
    let was = before.and_then(|b| icon_rect(b, scale));
    let Some(r) = icon_rect(frame, scale) else {
        if was.is_some() {
            hide(hwnd);
        }
        return;
    };
    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: frame.opacity, AlphaFormat: AC_SRC_ALPHA as u8 };
    let at = POINT { x: r.left, y: r.top };
    unsafe {
        if was.is_some() && before.is_some_and(|b| b.icon == frame.icon) {
            // Position and alpha alone: the picture stays.
            if was != Some(r) || before.is_some_and(|b| b.opacity != frame.opacity) {
                UpdateLayeredWindow(hwnd, null_mut(), &at, null(), null_mut(), null(), 0, &blend, ULW_ALPHA);
            }
        } else if let Some(bitmap) = paint_icon(frame, scale).as_ref().and_then(Bitmap::of) {
            UpdateLayeredWindow(hwnd, null_mut(), &at, &SIZE { cx: r.width(), cy: r.height() }, bitmap.dc, &POINT { x: 0, y: 0 }, 0, &blend, ULW_ALPHA);
        }
        if was.is_none() || raised {
            SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }
}

/// Shows an outline where `before` was shown in the same windows (none: they are hidden). Only what
/// changed is done: an outline that merely moves or fades, which is most of what outlines do, is not
/// drawn again. True if one of its windows was put on top.
fn show_frame(windows: &FrameWindows, frame: &Frame, before: Option<&Frame>, scale: f64) -> bool {
    let (left, top, width, height) = (frame.rect.left, frame.rect.top, frame.rect.width(), frame.rect.height());
    let (band, strips) = strips(frame, scale);
    let mut raised = false;
    let same_shape = before.is_some_and(|b| (b.rect.size(), b.color, b.width, b.radius, b.fill) == (frame.rect.size(), frame.color, frame.width, frame.radius, frame.fill));
    let moved = before.is_none_or(|b| (b.rect.left, b.rect.top) != (left, top));
    let faded = before.is_none_or(|b| b.opacity != frame.opacity);
    // The strips are drawn at full strength; how visible the outline is as a whole is the windows' own alpha.
    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: frame.opacity, AlphaFormat: AC_SRC_ALPHA as u8 };
    let was_shown = |i: usize| before.is_some_and(|b| { let s = self::strips(b, scale).1[i]; s.2 > 0 && s.3 > 0 });
    for (i, (&hwnd, (x, y, w, h))) in windows.iter().zip(strips).enumerate() {
        let at = POINT { x: left + x, y: top + y };
        unsafe {
            if same_shape {
                // Position and alpha alone: the picture stays.
                if (moved || faded) && w > 0 && h > 0 {
                    UpdateLayeredWindow(hwnd, null_mut(), if moved { &at } else { null() }, null(), null_mut(), null(), 0, if faded { &blend } else { null() }, if faded { ULW_ALPHA } else { 0 });
                }
                continue;
            }
            // The whole outline, seen from this strip.
            let painted = Canvas::new(w, h).and_then(|mut canvas| {
                paint_card(&mut canvas, frame, scale, -x, -y);
                Bitmap::of(&canvas)
            });
            let Some(bitmap) = painted else {
                hide(hwnd);
                continue;
            };
            UpdateLayeredWindow(hwnd, null_mut(), &at, &SIZE { cx: w, cy: h }, bitmap.dc, &POINT { x: 0, y: 0 }, 0, &blend, ULW_ALPHA);
            if !was_shown(i) {
                SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
                raised = true;
            }
        }
    }
    // The inside is one colour throughout: a plain window with constant alpha, however large.
    let inside = windows[4];
    let alpha = |f: &Frame| (f.fill as u32 * f.opacity as u32 / 255) as u8;
    let has_inside = |f: &Frame, band: i32| alpha(f) != 0 && f.rect.width() > 2 * band && f.rect.height() > 2 * band;
    let had_inside = before.is_some_and(|b| has_inside(b, self::strips(b, scale).0));
    if !has_inside(frame, band) {
        if had_inside {
            hide(inside);
        }
        return raised;
    }
    let repaint = SHARED.with_borrow_mut(|s| s.insides.insert(inside as isize, frame.color) != Some(frame.color));
    unsafe {
        if !had_inside || before.is_none_or(|b| alpha(b) != alpha(frame)) {
            SetLayeredWindowAttributes(inside, 0, alpha(frame), LWA_ALPHA);
        }
        if !had_inside || !same_shape || moved {
            let flags = SWP_NOACTIVATE | if had_inside { SWP_NOZORDER } else { SWP_SHOWWINDOW } | if same_shape && had_inside { SWP_NOSIZE } else { 0 };
            SetWindowPos(inside, HWND_TOPMOST, left + band, top + band, width - 2 * band, height - 2 * band, flags);
        }
        if repaint || !had_inside || !same_shape {
            // At once, so that a grown window never shows an unpainted edge.
            RedrawWindow(inside, null(), null_mut(), RDW_UPDATENOW | if repaint { RDW_INVALIDATE } else { 0 });
        }
    }
    raised || !had_inside
}

pub struct Overlay {
    frames: Vec<FrameWindows>,
    shown_frames: Vec<Frame>,
    toast: HWND,
    /// Where the toast rests, how far it slides in, and whether it is wanted.
    toast_rect: Rect,
    toast_slide: i32,
    toast_wanted: bool,
    /// The window that takes the mouse while seams are held, and which (see `cover`).
    cover: HWND,
    covering: Option<Point>,
    clock: Clock,
}

impl Overlay {
    pub fn new() -> Self {
        unsafe {
            let class_name = wide(OVERLAY_CLASS);
            let mut class: WNDCLASSW = std::mem::zeroed();
            class.lpfnWndProc = Some(overlay_proc);
            class.lpszClassName = class_name.as_ptr();
            class.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
            RegisterClassW(&class);
        }
        Overlay {
            frames: Vec::new(),
            shown_frames: Vec::new(),
            toast: null_mut(),
            toast_rect: Rect::default(),
            toast_slide: 0,
            toast_wanted: false,
            cover: null_mut(),
            covering: None,
            clock: Clock::default(),
        }
    }

    /// Destroys the windows; they are recreated on demand. Needed after switching virtual desktops,
    /// because windows stay on the desktop they were created on.
    pub fn reset(&mut self) {
        for hwnd in self.frames.drain(..).flatten().chain([self.toast, self.cover]) {
            if !hwnd.is_null() {
                unsafe { DestroyWindow(hwnd) };
            }
        }
        (self.toast, self.cover, self.covering) = (null_mut(), null_mut(), None);
        self.toast_wanted = false;
        self.shown_frames.clear();
        SHARED.with_borrow_mut(|s| (s.insides.clear(), s.toast_level = 0.0));
    }

    pub fn set_theme(&mut self, theme: Theme) {
        // What they show was painted in the theme before: start over.
        self.reset();
        SHARED.with_borrow_mut(|s| s.theme = Some(theme));
    }

    /// The toast fades and rises into place, and sinks away again.
    fn step_toast(&mut self, seconds: f64) -> bool {
        if self.toast.is_null() {
            return true;
        }
        let goal = if self.toast_wanted { 255.0 } else { 0.0 };
        let (before, level) = SHARED.with_borrow_mut(|s| {
            let before = s.toast_level;
            s.toast_level = approach(before, goal, seconds);
            (before, s.toast_level)
        });
        if level == before && before == goal {
            return true;
        }
        unsafe {
            if level == 0.0 {
                ShowWindow(self.toast, SW_HIDE);
            } else {
                self.place_toast(level, None);
                SetWindowPos(self.toast, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
        }
        level == goal
    }

    /// Puts the toast where it is at this level of visibility, as visible as that; with a picture,
    /// shows that from now on. Its pixels carry their own alpha: what is clear outside its corners
    /// shows what is under it.
    fn place_toast(&self, level: f64, picture: Option<&Bitmap>) {
        let lower = (self.toast_slide as f64 * (255.0 - level) / 255.0).round() as i32;
        let at = POINT { x: self.toast_rect.left, y: self.toast_rect.top + lower };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: level as u8, AlphaFormat: AC_SRC_ALPHA as u8 };
        unsafe {
            match picture {
                Some(b) => UpdateLayeredWindow(self.toast, null_mut(), &at, &SIZE { cx: b.width, cy: b.height }, b.dc, &POINT { x: 0, y: 0 }, 0, &blend, ULW_ALPHA),
                None => UpdateLayeredWindow(self.toast, null_mut(), &at, null(), null_mut(), null(), 0, &blend, ULW_ALPHA),
            };
        }
    }

    /// Moves the toast a frame further along; `enabled` false takes it all the way at once.
    pub fn animate(&mut self, enabled: bool) {
        if !self.clock.is_running() {
            return;
        }
        let seconds = if enabled { self.clock.tick() } else { f64::INFINITY };
        if self.step_toast(seconds) {
            self.clock.stop();
        }
    }

    pub fn is_animating(&self) -> bool {
        self.clock.is_running()
    }

    /// Shows these outlines (and no others). `scale` converts their widths to pixels.
    pub fn set_frames(&mut self, frames: Vec<Frame>, scale: f64) {
        if frames == self.shown_frames {
            return;
        }
        while self.frames.len() < frames.len() {
            self.frames.push([KIND_FRAME, KIND_FRAME, KIND_FRAME, KIND_FRAME, KIND_INSIDE, KIND_FRAME].map(create_overlay));
        }
        for (i, windows) in self.frames.iter().enumerate() {
            match (frames.get(i), self.shown_frames.get(i)) {
                (Some(frame), before) if before != Some(frame) => {
                    let raised = show_frame(windows, frame, before, scale);
                    show_icon(windows[5], frame, before, scale, raised);
                }
                (None, Some(_)) => windows.iter().for_each(|&hwnd| hide(hwnd)),
                _ => {}
            }
        }
        self.shown_frames = frames;
    }

    /// While seams are held (`edges`, see `keys::Grip`), an invisible window over all displays takes the
    /// mouse, so that what is under it sees nothing of the drag, and shows the cursor that says which
    /// way they move. `None` takes it away.
    pub fn cover(&mut self, edges: Option<Point>) {
        if edges == self.covering {
            return;
        }
        self.covering = edges;
        let Some(edges) = edges else {
            hide(self.cover);
            return;
        };
        let cursor = match (edges.x, edges.y) {
            (_, 0) => IDC_SIZEWE,
            (0, _) => IDC_SIZENS,
            (x, y) if x == y => IDC_SIZENWSE,
            _ => IDC_SIZENESW,
        };
        if self.cover.is_null() {
            self.cover = create_overlay(KIND_COVER);
        }
        unsafe {
            let cursor = LoadCursorW(null_mut(), cursor);
            SHARED.with_borrow_mut(|s| s.cover = cursor as isize);
            let metric = |index| GetSystemMetrics(index);
            place(self.cover, Rect::offset_and_size(metric(SM_XVIRTUALSCREEN), metric(SM_YVIRTUALSCREEN), metric(SM_CXVIRTUALSCREEN), metric(SM_CYVIRTUALSCREEN)), true);
            SetCursor(cursor);
        }
    }

    /// Shows a message at the bottom of `area`: a headline (the first row's text) and rows of
    /// key combination plus text.
    pub fn show_toast(&mut self, rows: Vec<ToastRow>, area: Rect, scale: f64) {
        if self.toast.is_null() {
            self.toast = create_overlay(KIND_TOAST);
        }
        let painted = SHARED.with_borrow(|s| {
            let theme = s.theme.as_ref()?;
            let (width, height) = toast_size(theme, &rows, scale);
            let mut canvas = Canvas::new(width, height)?;
            paint_toast(&mut canvas, theme, &rows, scale);
            Some((Bitmap::of(&canvas)?, s.toast_level))
        });
        let Some((picture, level)) = painted else { return };
        let (width, height) = (picture.width, picture.height);
        let (left, top) = (area.left + (area.width() - width) / 2, area.bottom - height - (72.0 * scale) as i32);
        (self.toast_rect, self.toast_slide, self.toast_wanted) = (Rect::offset_and_size(left, top.max(area.top), width, height), (10.0 * scale) as i32, true);
        // The picture once; the steps that follow only move and fade it.
        self.place_toast(level, Some(&picture));
        self.clock.tick();
        self.step_toast(0.0);
    }

    pub fn hide_toast(&mut self) {
        if std::mem::take(&mut self.toast_wanted) {
            self.clock.tick();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::config::ConfigWindow;
    use super::super::window;
    use super::*;
    use crate::settings::Settings;
    use crate::theme::ink;
    use crate::ui::{ConfigOutcome, UiEvent};

    fn pump() {
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            }
        }
    }

    fn take_ui_events() -> Vec<UiEvent> {
        let mut out = Vec::new();
        super::super::QUEUE.with_borrow_mut(|q| {
            out.extend(q.drain(..).filter_map(|m| match m {
                Msg::Ui(e) => Some(e),
                _ => None,
            }))
        });
        out
    }

    /// `cargo test --release -- --ignored perf --nocapture`: what drawing costs, and what it costs the
    /// first time (the first text looks for the system's fonts). On a 240 Hz display a frame is 4 ms,
    /// and several outlines move in it.
    #[test]
    #[ignore = "measures drawing on the live desktop"]
    fn perf_drawing() {
        unsafe { windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let mut overlay = Overlay::new();
        overlay.set_theme(Theme::new(crate::theme::Look::System, 0x0064FF, true, true));
        let frame = |rect, fill, opacity| Frame { rect, color: 0x0064FF, width: 2, radius: 8, fill, opacity, icon: None };
        fn time(overlay: &mut Overlay, name: &str, step: &mut dyn FnMut(&mut Overlay, i32)) {
            let first = std::time::Instant::now();
            step(overlay, 0);
            println!("{:>7.3} ms  {name}, the first time", first.elapsed().as_secs_f64() * 1000.0);
            let start = std::time::Instant::now();
            (1..=100).for_each(|i| step(overlay, i));
            println!("{:>7.3} ms  {name}", start.elapsed().as_secs_f64() * 10.0);
        }
        time(&mut overlay, "card 3000x1200, moving", &mut |o, i| o.set_frames(vec![frame(Rect::offset_and_size(100 + i, 100, 3000, 1200), 56, 255)], 1.0));
        time(&mut overlay, "card 3000x1200, fading", &mut |o, i| o.set_frames(vec![frame(Rect::offset_and_size(100, 100, 3000, 1200), 56, 255 - 2 * i as u8)], 1.0));
        time(&mut overlay, "card growing to 3000x1200", &mut |o, i| o.set_frames(vec![frame(Rect::offset_and_size(100, 100, 2000 + 10 * i, 1000 + 2 * i), 56, 255)], 1.0));
        time(&mut overlay, "outline growing to 3000x1200", &mut |o, i| o.set_frames(vec![frame(Rect::offset_and_size(100, 100, 2000 + 10 * i, 1000 + 2 * i), 0, 255)], 1.0));
        time(&mut overlay, "eight 800x600 cards, fading", &mut |o, i| o.set_frames((0..8).map(|n| frame(Rect::offset_and_size(100 + 400 * n, 100, 800, 600), 20, 255 - 2 * i as u8)).collect(), 1.0));
        time(&mut overlay, "eight 800x600 cards, moving", &mut |o, i| o.set_frames((0..8).map(|n| frame(Rect::offset_and_size(100 + 400 * n + i, 100, 800, 600), 20, 255)).collect(), 1.0));
        overlay.reset();
        // Never shown: what a repaint does, off screen.
        for scale in [1.0, 1.5] {
            let config = ConfigWindow::hidden(&Settings::default(), scale);
            time(&mut overlay, &format!("settings window x{scale}"), &mut |_, _| _ = config.picture());
        }
    }

    /// `cargo test -- --ignored live_editing_and_sharing`: goes through the appearance, layout and
    /// sharing pages of the settings window as a user would, and writes tiler-*.bmp pictures of them
    /// to the temp directory. Tests write no files of the user's and leave the clipboard alone.
    #[test]
    #[ignore = "opens windows on the live desktop"]
    fn live_editing_and_sharing() {
        use super::super::config::{EV_BACK, EV_CHOOSE, EV_EDIT, EV_GRID, EV_NAV, EV_ON, EV_PRIMARY, EV_RESET, EV_TOOL};
        use crate::render::settings::{Hit, Tool, GRID, LAYOUTS_PAGE, SHARING, THEME};
        unsafe { windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let mut config = ConfigWindow::open(&Settings::default(), 1.0);
        let show = |config: &mut ConfigWindow, name: &str| {
            unsafe { SendMessageW(config.hwnd, WM_MOUSEMOVE, 0, (300 << 16 | 400) as LPARAM) };
            config.animate(false);
            pump();
            snapshot(config.hwnd, name);
        };
        // As typing does: the text, and the mark that it was changed (0xB9: EM_SETMODIFY).
        let type_in = |config: &ConfigWindow, text: &str| unsafe {
            SetWindowTextW(GetDlgItem(config.hwnd, 4), wide(text).as_ptr());
            SendMessageW(GetDlgItem(config.hwnd, 4), 0xB9, 1, 0);
        };

        // Appearance: the theme and what it is made of, on one page. An arrow thickens the outline, and
        // the theme as text says so.
        config.on_event(EV_NAV, THEME as u32);
        show(&mut config, "tiler-appearance.bmp");
        let thickness = config.row_of("outline thickness (px)");
        let ConfigOutcome::Saved { close: false, .. } = config.on_event(EV_ON, thickness) else { panic!("not applied") };
        let edit = config.row_of("theme as text");
        config.on_event(EV_PRIMARY, edit);
        show(&mut config, "tiler-theme-editor.bmp");
        let whole = config.source();
        assert!(whole.contains("window:focus {") && whole.contains("border-width: 3px"), "{whole}");
        // What is typed is the theme once it is applied; back leaves the editor.
        type_in(&config, &whole.replace("border-width: 3px", "border-width: 5px"));
        let ConfigOutcome::Saved { close: false, .. } = config.on_event(EV_EDIT, 2) else { panic!("not applied") };
        assert!(config.source().contains("border-width: 5px") && config.said() == "Applied.");
        config.on_event(EV_EDIT, 0);
        // The theme is no longer as it came. Undoing that is asked about first, and done at the second click.
        let undo = config.row_of("undo your changes to this theme");
        assert!(matches!(config.on_event(EV_PRIMARY, undo), ConfigOutcome::Nothing) && config.said().starts_with("Click again"));
        show(&mut config, "tiler-confirm.bmp");
        assert!(matches!(config.on_event(EV_PRIMARY, undo), ConfigOutcome::Saved { close: false, .. }));
        assert_eq!("Terminal is as it came.", config.said());

        // Scrolled by the wheel (three notches away from the user: nine rows), the list glides: half-way
        // there, rows are cut off where the list ends.
        unsafe { SendMessageW(config.hwnd, WM_MOUSEWHEEL, (-360i32 as u32 as WPARAM) << 16, 0) };
        std::thread::sleep(std::time::Duration::from_millis(30));
        config.animate(true);
        std::thread::sleep(std::time::Duration::from_millis(30));
        config.animate(true);
        pump();
        snapshot(config.hwnd, "tiler-scrolling.bmp");
        show(&mut config, "tiler-scrolled.bmp");
        unsafe { SendMessageW(config.hwnd, WM_MOUSEWHEEL, (360u32 as WPARAM) << 16, 0) };

        // The layout page: the layout is edited as text the same way. A layout that cannot be read
        // changes nothing and keeps the editor open, with what is wrong with it below.
        config.on_event(EV_NAV, LAYOUTS_PAGE as u32);
        show(&mut config, "tiler-layout.bmp");
        let as_text = config.row_of("layout as text");
        config.on_event(EV_PRIMARY, as_text);
        assert!(config.source().contains("<use layout=\"MainAndColumn\"/>"), "{}", config.source());
        type_in(&config, "<layout><place into=\"biggest\"/></layout>");
        assert!(matches!(config.on_event(EV_EDIT, 0), ConfigOutcome::Nothing));
        assert!(config.said().contains("is not a tile") && config.source().contains("biggest"), "{}", config.said());
        show(&mut config, "tiler-layout-editor.bmp");
        type_in(&config, "<layout>\r\n  <place when=\"tiles below 2\" new=\"tile\" main=\"70%\"/>\r\n  <place into=\"last\"/>\r\n</layout>");
        assert!(matches!(config.on_event(EV_EDIT, 0), ConfigOutcome::Saved { close: false, .. }));

        // Grid: one is chosen from the gallery for the display the window is on, and shaped in the picture of it.
        config.on_event(EV_NAV, GRID as u32);
        show(&mut config, "tiler-grid-none.bmp");
        let first_grid = config.spot_of(Hit::Grid(1));
        unsafe { (SendMessageW(config.hwnd, WM_LBUTTONDOWN, 0, first_grid), SendMessageW(config.hwnd, WM_LBUTTONUP, 0, first_grid)) };
        assert!(matches!(take_ui_events()[..], [UiEvent::Config(EV_CHOOSE, 1)]));
        let ConfigOutcome::Saved { settings, .. } = config.on_event(EV_CHOOSE, 1) else { panic!("not applied") };
        let shown = config.shown();
        let grid = |settings: &Settings| settings.grid_for(&shown).unwrap();
        assert_eq!("3 columns", grid(&settings).label(false));
        // The cell that takes the first window is the chosen one until another is clicked.
        show(&mut config, "tiler-grid.bmp");
        config.row_of("width of cell 1");
        // What the mouse does in the picture reaches the application as one event, when it lets go.
        let mouse = |config: &mut ConfigWindow, moves: &[(u32, LPARAM)]| {
            moves.iter().for_each(|&(message, at)| _ = unsafe { SendMessageW(config.hwnd, message, 0, at) });
            assert!(take_ui_events().iter().any(|event| matches!(event, UiEvent::Config(EV_GRID, 0))));
            let outcome = config.on_event(EV_GRID, 0);
            config.animate(false);
            pump();
            outcome
        };
        let first = config.spot(0, Some(0));
        assert!(matches!(mouse(&mut config, &[(WM_LBUTTONDOWN, first), (WM_LBUTTONUP, first)]), ConfigOutcome::Nothing));
        config.row_of("width of cell 2");
        // The line after the first column is dragged to the right: the column is wider, the next narrower.
        let line = config.spot(0, None);
        let ConfigOutcome::Saved { settings, .. } = mouse(&mut config, &[(WM_LBUTTONDOWN, line), (WM_MOUSEMOVE, line + 60), (WM_LBUTTONUP, line + 60)]) else { panic!("not applied") };
        let split = grid(&settings);
        assert!(split.share(0, None) > 40 && split.share(1, None) < 27 && split.share(2, None) == 33, "{split:?}");
        // The arrows of a row do the same a hundredth at a time, and a cell is added below the chosen one.
        let share = config.row_of("width of cell 2");
        let ConfigOutcome::Saved { settings, .. } = config.on_event(EV_BACK, share) else { panic!("not applied") };
        assert_eq!(split.share(0, None) - 1, grid(&settings).share(0, None));
        let ConfigOutcome::Saved { settings, .. } = config.on_event(EV_TOOL, Tool::AddBelow as u32) else { panic!("not applied") };
        assert_eq!("3 columns, 4 cells, wide left", grid(&settings).label(false));
        show(&mut config, "tiler-grid-shaped.bmp");
        // Carried onto a cell of another column, a cell takes its column there, and the other comes here.
        let (from, onto) = (config.spot(0, Some(1)), config.spot(2, Some(0)));
        unsafe { (SendMessageW(config.hwnd, WM_LBUTTONDOWN, 0, from), SendMessageW(config.hwnd, WM_MOUSEMOVE, 0, onto)) };
        pump();
        snapshot(config.hwnd, "tiler-grid-carried.bmp");
        let ConfigOutcome::Saved { settings, .. } = mouse(&mut config, &[(WM_LBUTTONUP, onto)]) else { panic!("not applied") };
        assert_eq!((33, 2, "3 columns, 4 cells, wide right"), (grid(&settings).share(0, None), grid(&settings).columns()[2].rows().len(), grid(&settings).label(false).as_str()));
        // Deleted again, and evened out: three columns as before.
        config.on_event(EV_TOOL, Tool::DeleteCell as u32);
        let ConfigOutcome::Saved { settings, .. } = config.on_event(EV_TOOL, Tool::EvenOut as u32) else { panic!("not applied") };
        assert_eq!("3 columns", grid(&settings).label(false));
        // One more grid for this display alone, and deleted again: Ctrl+Z brings it back.
        let ConfigOutcome::Saved { settings, .. } = config.on_event(EV_TOOL, Tool::NewGrid as u32) else { panic!("not applied") };
        assert_eq!((5, 5), (settings.grids.len(), settings.grid_number(&shown)));
        let ConfigOutcome::Saved { settings, .. } = config.on_event(EV_TOOL, Tool::DeleteGrid as u32) else { panic!("not applied") };
        assert_eq!((4, None), (settings.grids.len(), settings.grid_for(&shown)));

        // Sharing: a code holds the settings and what the user made of the layout.
        config.on_event(EV_NAV, 0);
        config.on_event(EV_PRIMARY, 2); // "show the hotkey when tiler starts": off
        config.on_event(EV_NAV, SHARING as u32);
        let copy = config.row_of("your settings as a code");
        config.on_event(EV_PRIMARY, copy);
        show(&mut config, "tiler-sharing.bmp");
        assert!(config.said().starts_with("Copied a code"), "{}", config.said());
        // Everything back as it came (which asks first), and then only the layout page of the code is taken.
        config.on_event(EV_RESET, 0);
        let ConfigOutcome::Saved { settings, .. } = config.on_event(EV_RESET, 0) else { panic!("not reset") };
        assert!(settings.show_startup_window);
        let layout = config.row_of("only layout");
        assert!(matches!(config.on_event(EV_PRIMARY, layout), ConfigOutcome::Nothing));
        let ConfigOutcome::Saved { settings, .. } = config.on_event(EV_PRIMARY, layout) else { panic!("not imported") };
        assert!(settings.show_startup_window && config.said() == "Imported the layout settings.", "{}", config.said());
        config.on_event(EV_NAV, LAYOUTS_PAGE as u32);
        let as_text = config.row_of("layout as text");
        config.on_event(EV_PRIMARY, as_text);
        assert!(config.source().contains("main=\"70%\""), "{}", config.source());
        config.on_event(EV_EDIT, 0);
        // All of it brings the rest.
        config.on_event(EV_NAV, SHARING as u32);
        let everything = config.row_of("everything in it");
        config.on_event(EV_PRIMARY, everything);
        let ConfigOutcome::Saved { settings, .. } = config.on_event(EV_PRIMARY, everything) else { panic!("not imported") };
        assert!(!settings.show_startup_window);
        drop(config);
        pump();
    }

    /// Saves what a window of ours shows as a .bmp, for a human to look at.
    fn snapshot(hwnd: HWND, name: &str) {
        unsafe {
            let r = client_rect(hwnd);
            let (width, height) = (r.right, r.bottom);
            let dc = GetDC(hwnd);
            let memory = CreateCompatibleDC(dc);
            let bitmap = CreateCompatibleBitmap(dc, width, height);
            let old = SelectObject(memory, bitmap);
            // As the system shows it, edit controls included, which a copy of the window's own surface gets
            // wrong (1 | 2: PW_CLIENTONLY | PW_RENDERFULLCONTENT). It is a frame behind what was painted.
            #[link(name = "user32")]
            unsafe extern "system" {
                fn PrintWindow(hwnd: HWND, dc: HDC, flags: u32) -> i32;
            }
            std::thread::sleep(std::time::Duration::from_millis(60));
            pump();
            PrintWindow(hwnd, memory, 3);
            SelectObject(memory, old);
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader = BITMAPINFOHEADER { biSize: 40, biWidth: width, biHeight: height, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
            let mut pixels = vec![0u8; (width * height * 4) as usize];
            GetDIBits(memory, bitmap, 0, height as u32, pixels.as_mut_ptr() as *mut _, &mut info, DIB_RGB_COLORS);
            DeleteObject(bitmap);
            DeleteDC(memory);
            ReleaseDC(hwnd, dc);
            let mut file = b"BM".to_vec();
            file.extend((54 + pixels.len() as u32).to_le_bytes());
            file.extend([0u8; 4]);
            file.extend(54u32.to_le_bytes());
            file.extend(std::slice::from_raw_parts(&info.bmiHeader as *const _ as *const u8, 40));
            file.extend(pixels);
            std::fs::write(std::env::temp_dir().join(name), file).unwrap();
        }
    }

    /// Saves what is on screen in `r`, backdrop and layered windows included.
    fn screenshot(r: Rect, name: &str) {
        unsafe {
            let screen = GetDC(null_mut());
            if let Some(mut bitmap) = Bitmap::new(r.width(), r.height()) {
                BitBlt(bitmap.dc, 0, 0, r.width(), r.height(), screen, r.left, r.top, SRCCOPY | CAPTUREBLT);
                save(&mut bitmap, name);
            }
            ReleaseDC(null_mut(), screen);
        }
    }

    /// Saves a bitmap as a .bmp in the temp directory, for a human to look at; what it holds is opaque.
    fn save(bitmap: &mut Bitmap, name: &str) {
        unsafe { GdiFlush() };
        let (width, height) = (bitmap.width, bitmap.height);
        bitmap.pixels().as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| pixel[3] = 0xFF);
        let mut file = b"BM".to_vec();
        file.extend((54 + width as u32 * height as u32 * 4).to_le_bytes());
        file.extend([0u8; 4]);
        file.extend(54u32.to_le_bytes());
        let header = BITMAPINFOHEADER { biSize: 40, biWidth: width, biHeight: -height, biPlanes: 1, biBitCount: 32, ..unsafe { std::mem::zeroed() } };
        file.extend(unsafe { std::slice::from_raw_parts(&header as *const _ as *const u8, 40) });
        file.extend_from_slice(bitmap.pixels());
        std::fs::write(std::env::temp_dir().join(name), file).unwrap();
    }

    /// Displays for a picture: a wide main one, an upright one right of it, and one above the main one.
    fn fake_displays(count: usize) -> Vec<crate::platform::Display> {
        let display = |at: usize, bounds: Rect, label: &str| crate::platform::Display { name: format!("\\\\.\\DISPLAY{}", at + 1), id: format!("display {}", at + 1), label: label.into(), bounds, work_area: Rect { bottom: bounds.bottom - 48, ..bounds }, scaling: 1.0, refresh_rate: 60, primary: at == 0 };
        let all = [display(0, Rect::new(0, 0, 2560, 1440), "DELL U2720Q"), display(1, Rect::new(2560, -240, 3640, 1680), ""), display(2, Rect::new(0, -1080, 1920, 0), "LG HDR 4K")];
        all.into_iter().take(count).collect()
    }

    /// `cargo test -- --ignored settings_sheet`: every page of the settings window (made, never shown)
    /// as it paints them, edit controls and all, in the terminal look, the system look dark and light,
    /// and a style sheet that is nothing but a palette. Writes tiler-theme-*-settings-*.bmp to the temp
    /// directory. (The cards and pop-up of the same themes: `render::overlay`'s `theme_sheet`.)
    #[test]
    #[ignore = "writes pictures to the temp directory"]
    fn settings_sheet() {
        use super::super::config::{EV_DISPLAY, EV_EDIT, EV_NAV, EV_PRIMARY, EV_TYPED};
        use crate::render::settings::{Hit, ABOUT, GRID, HOME, KEYS, PAGES, RULES, THEME};
        use crate::settings::{Does, Rule};
        use crate::theme;
        for (name, look, dark, sheet) in [("terminal", "Terminal", true, ""), ("system-dark", "System", true, ""), ("system-light", "System", false, ""), ("palette", "Terminal", true, crate::render::overlay::tests::PALETTE)] {
            // A grid in use, so that its page shows every row it has.
            let settings = Settings { theme: look.into(), grid: 1, ..Settings::default() };
            let base = |dark| Theme::from_settings(&settings, theme::accent_of(&settings, window::accent_color()), dark, theme::rounded(&settings, window::has_rounded_corners()));
            // The settings window: the theme the settings name, and what was typed into its editor. The
            // system look follows the system, so the other one is typed in as what it changes.
            let system = window::is_dark_mode();
            let other = format!("{}:root {{ --background: #{:06x} }}\n", base(dark).to_css(Some(&base(system))), base(dark).palette.background);
            let typed = if look == "System" && dark != system { other } else { sheet.to_string() };
            let editor = |config: &mut ConfigWindow| {
                config.on_event(EV_NAV, THEME as u32);
                let row = config.row_of("theme as text");
                config.on_event(EV_PRIMARY, row);
            };
            let open = |settings: &Settings, scale: f64| {
                let mut config = ConfigWindow::hidden(settings, scale);
                // Displays of the test's own, never the system's.
                config.set_displays(fake_displays(1));
                if !typed.is_empty() {
                    editor(&mut config);
                    unsafe {
                        SetWindowTextW(GetDlgItem(config.hwnd, 4), wide(&typed.replace('\n', "\r\n")).as_ptr());
                        SendMessageW(GetDlgItem(config.hwnd, 4), 0xB9, 1, 0);
                    }
                    assert!(matches!(config.on_event(EV_EDIT, 0), ConfigOutcome::Saved { close: false, .. }));
                }
                config
            };
            let mut config = open(&settings, 1.0);
            let take = |config: &mut ConfigWindow, what: &str, y: isize| {
                // As if the mouse were over a row: the second, unless said otherwise.
                unsafe { SendMessageW(config.hwnd, WM_MOUSEMOVE, 0, (y << 16 | 400) as LPARAM) };
                config.animate(false);
                save(&mut config.picture().unwrap(), &format!("tiler-theme-{name}-settings-{what}.bmp"));
            };
            // Home, the pages as listed, and about.
            let pages: Vec<(usize, String)> = [(HOME, "home".into())].into_iter().chain(PAGES.iter().enumerate().map(|(page, what)| (page, format!("{page}-{what}")))).chain([(ABOUT, "about".into())]).collect();
            for (page, what) in &pages {
                config.on_event(EV_NAV, *page as u32);
                take(&mut config, what, 96);
            }
            // Home with a way into the settings under the mouse, and the license on the about page.
            config.on_event(EV_NAV, HOME as u32);
            take(&mut config, "home-door", 316);
            config.on_event(EV_NAV, ABOUT as u32);
            let license = config.row_of("license");
            config.on_event(EV_PRIMARY, license);
            take(&mut config, "about-license", 96);
            config.on_event(EV_EDIT, 0);
            // Home, under the mouse, in the list.
            unsafe { SendMessageW(config.hwnd, WM_MOUSEMOVE, 0, (68 << 16 | 40) as LPARAM) };
            config.animate(false);
            save(&mut config.picture().unwrap(), &format!("tiler-theme-{name}-settings-about-home.bmp"));
            // The keys to drag a window from anywhere, set, under the mouse.
            config.on_event(EV_NAV, KEYS as u32);
            let drag = config.row_of("drag a window from anywhere");
            config.on_event(EV_PRIMARY, drag);
            config.on_captured(std::collections::BTreeSet::from([crate::keys::LALT]));
            take(&mut config, "4-keys-mouse", 58 + 28 * 4 + 14);
            // The rest of the keys page, four rows of overlap at a time.
            config.on_event(EV_NAV, KEYS as u32);
            for part in 1..=5 {
                unsafe { SendMessageW(config.hwnd, WM_MOUSEWHEEL, (-440i32 as u32 as WPARAM) << 16, 0) };
                take(&mut config, &format!("4-keys-{part}"), 96);
            }
            // The arrows of a choice (the first row), the end of the appearance page, and the theme as text.
            config.on_event(EV_NAV, THEME as u32);
            take(&mut config, "3-appearance-choice", 60);
            unsafe { SendMessageW(config.hwnd, WM_MOUSEWHEEL, (-1200i32 as u32 as WPARAM) << 16, 0) };
            take(&mut config, "3-appearance-end", 96);
            editor(&mut config);
            take(&mut config, "3-appearance-editor", 96);
            config.on_event(EV_EDIT, 0);
            drop(config);
            pump();
            // Every page half as large again, as a display scaled to 150% has it, in a dark look and a light one.
            if matches!(name, "terminal" | "system-light") {
                let mut config = open(&settings, 1.5);
                for (page, what) in &pages {
                    config.on_event(EV_NAV, *page as u32);
                    unsafe { SendMessageW(config.hwnd, WM_MOUSEMOVE, 0, (144 << 16 | 600) as LPARAM) };
                    config.animate(false);
                    save(&mut config.picture().unwrap(), &format!("tiler-theme-{name}-settings-x1.5-{what}.bmp"));
                }
                // And the end of the appearance page.
                config.on_event(EV_NAV, THEME as u32);
                unsafe { SendMessageW(config.hwnd, WM_MOUSEWHEEL, (-1200i32 as u32 as WPARAM) << 16, 0) };
                config.animate(false);
                save(&mut config.picture().unwrap(), &format!("tiler-theme-{name}-settings-x1.5-3-appearance-end.bmp"));
                drop(config);
                pump();
            }
            // The grid page as it is used: one display, two (the second upright, on a grid of its own, chosen)
            // and three; the main display alone tiled, with another chosen; no grid; a cell chosen with a
            // click, and one under the mouse; a line dragged, a cell carried onto another; the fullest grid
            // there can be, one with a very thin column; as many grids as the list holds; and the keyboard
            // on the picture.
            if matches!(name, "terminal" | "system-light") {
                use crate::grid::{Grid, Wide, MOST_COLUMNS, MOST_ROWS, WIDE};
                let fullest = Grid::regular(MOST_COLUMNS as i32, MOST_ROWS as i32, Wide::None, 50);
                let thin = Grid::of(&[(40, vec![1]), (480, vec![1, 1]), (480, vec![1])]);
                let many: Vec<Grid> = (0..crate::settings::MOST_GRIDS).map(|at| Grid::regular(1 + at as i32 % 4, 1 + at as i32 / 5, WIDE[at % 4].0, 60)).collect();
                let send = |config: &ConfigWindow, message: u32, at: LPARAM| unsafe { SendMessageW(config.hwnd, message, 0, at) };
                for scale in [1.0, 1.5] {
                    for what in ["one", "two", "three", "untiled", "none", "chosen", "hovered", "dragging", "carrying", "fullest", "thin", "gallery", "keys"] {
                        let mut state = settings.clone();
                        let (count, chosen) = match what {
                            "two" | "gallery" => (2, 1),
                            "three" => (3, 0),
                            "untiled" => (3, 2),
                            _ => (1, 0),
                        };
                        match what {
                            "two" => _ = state.display_grids.insert("display 2".into(), 4),
                            "untiled" => state.multi_monitor_support = false,
                            "none" => state.grid = 0,
                            "chosen" | "dragging" => state.grid = 4,
                            "fullest" | "thin" | "carrying" => {
                                state.grids.push(if what == "fullest" { fullest } else { thin });
                                state.grid = state.grids.len() as i32;
                            }
                            "gallery" => {
                                (state.grids, state.grid) = (many.clone(), 6);
                                state.display_grids.insert("display 2".into(), 9);
                            }
                            _ => {}
                        }
                        let mut config = open(&state, scale);
                        config.set_displays(fake_displays(count));
                        config.on_event(EV_NAV, GRID as u32);
                        config.on_event(EV_DISPLAY, chosen);
                        // (Where the cells and lines are is known once they are painted.)
                        config.animate(false);
                        let _ = config.picture();
                        match what {
                            "chosen" => {
                                let at = config.spot_of(Hit::Cell(1, 0));
                                send(&config, WM_LBUTTONDOWN, at);
                                send(&config, WM_LBUTTONUP, at);
                            }
                            "hovered" => _ = send(&config, WM_MOUSEMOVE, config.spot_of(Hit::Cell(2, 0))),
                            // The keyboard on the picture, the second cell chosen.
                            "keys" => [0x28u16 /* VK_DOWN */, 0x28, 0x27 /* VK_RIGHT */].into_iter().for_each(|key| _ = unsafe { SendMessageW(config.hwnd, WM_KEYDOWN, key as WPARAM, 0) }),
                            "dragging" => {
                                // A quarter of the way down the line, away from the lines that meet it.
                                let line = config.place_of(Hit::Line(0, None));
                                let at = |x: i32| ((line.top + line.height() / 4) << 16 | x) as LPARAM;
                                send(&config, WM_LBUTTONDOWN, at(line.center().x));
                                send(&config, WM_MOUSEMOVE, at(line.center().x + (37.0 * scale) as i32));
                            }
                            "carrying" => {
                                send(&config, WM_LBUTTONDOWN, config.spot_of(Hit::Cell(2, 0)));
                                send(&config, WM_MOUSEMOVE, config.spot_of(Hit::Cell(1, 1)));
                            }
                            _ => {}
                        }
                        for UiEvent::Config(event, argument) in take_ui_events() {
                            config.on_event(event, argument);
                        }
                        // The mouse is elsewhere, but where it holds something or is over a cell.
                        if !matches!(what, "hovered" | "dragging" | "carrying") {
                            send(&config, 0x02A3 /* WM_MOUSELEAVE */, 0);
                        }
                        config.animate(false);
                        let scaled = if scale == 1.0 { String::new() } else { format!("x{scale}-") };
                        save(&mut config.picture().unwrap(), &format!("tiler-theme-{name}-grid-{scaled}{what}.bmp"));
                        drop(config);
                        pump();
                    }
                }
            }
            // The rules page with several rules (one off, one that matches both, each of what they do), with
            // one open as a picked window makes it, and with none.
            if matches!(name, "terminal" | "system-light") {
                let rule = |app: &str, class: &str, does, on| Rule { app: app.into(), class: class.into(), does, on };
                let several = vec![rule("firefox", "", Does::OpenFloating, true), rule("steam", "SDL_app", Does::AlwaysTile, true), rule("", "^Chrome_.*", Does::NeverTile, false), rule("Taskmgr", "", Does::NeverTile, true)];
                for scale in [1.0, 1.5] {
                    for (what, rules) in [("several", several.clone()), ("picked", several.clone()), ("none", Vec::new())] {
                        let mut config = open(&Settings { window_rules: rules, ..settings.clone() }, scale);
                        config.on_event(EV_NAV, RULES as u32);
                        if what == "picked" {
                            // The desktop will do, among windows that are the test's own.
                            config.open_windows = [("explorer", "Progman"), ("explorer", "CabinetWClass"), ("firefox", "MozillaWindowClass")].map(|(app, class)| (app.into(), class.into())).into();
                            config.picked(unsafe { GetShellWindow() } as isize);
                            config.on_event(EV_TYPED, 0);
                        }
                        // Over the first rule, or the first box.
                        let y = if what == "several" { 150.0 } else { 96.0 };
                        unsafe { SendMessageW(config.hwnd, WM_MOUSEMOVE, 0, (((y * scale) as isize) << 16 | (400.0 * scale) as isize) as LPARAM) };
                        config.animate(false);
                        let scaled = if scale == 1.0 { String::new() } else { format!("x{scale}-") };
                        save(&mut config.picture().unwrap(), &format!("tiler-theme-{name}-settings-{scaled}5-rules-{what}.bmp"));
                        drop(config);
                        pump();
                    }
                }
            }
            // The tour of the first start, step by step, and what the search finds: settings of several
            // pages, a page by its name, and nothing.
            if matches!(name, "terminal" | "system-light") {
                use super::super::config::EV_SEARCH;
                use crate::render::settings::WELCOME;
                for scale in [1.0, 1.5] {
                    let scaled = if scale == 1.0 { String::new() } else { format!("x{scale}-") };
                    let mut config = open(&settings, scale);
                    let take = |config: &mut ConfigWindow, what: String| {
                        unsafe { SendMessageW(config.hwnd, WM_MOUSEMOVE, 0, (((200.0 * scale) as isize) << 16 | (400.0 * scale) as isize) as LPARAM) };
                        config.animate(false);
                        save(&mut config.picture().unwrap(), &format!("tiler-theme-{name}-settings-{scaled}{what}.bmp"));
                    };
                    config.on_event(EV_NAV, WELCOME as u32);
                    for (step, next) in ["take the tour", "next: windows", "next: look", "next: start", ""].into_iter().enumerate() {
                        take(&mut config, format!("tour-{step}"));
                        if !next.is_empty() {
                            let row = config.row_of(next);
                            config.on_event(EV_PRIMARY, row);
                        }
                    }
                    for (what, typed) in [("several", "window"), ("page", "rules"), ("nothing", "zzzz")] {
                        unsafe { SetWindowTextW(GetDlgItem(config.hwnd, 1), wide(typed).as_ptr()) };
                        config.on_event(EV_SEARCH, 0);
                        take(&mut config, format!("search-{what}"));
                    }
                    drop(config);
                    pump();
                }
            }
        }
    }

    /// The README's pictures of the settings window, made as `render::media` makes its animations: home,
    /// the grid page with a cell chosen, and the rules page with several rules, at twice the size (sharp
    /// shown at the window's own) in the terminal look and its own accent. Writes target/media/settings/*.bmp:
    ///
    /// ```text
    /// cargo test media_settings -- --ignored
    /// uv run --with pillow assets/gif.py target/media/settings assets
    /// ```
    #[test]
    #[ignore = "writes the pictures of the settings window in the README"]
    fn media_settings() {
        use super::super::config::EV_NAV;
        use crate::render::settings::{Hit, GRID, HOME, RULES};
        use crate::settings::{Does, Rule};
        let rule = |app: &str, class: &str, does, on| Rule { app: app.into(), class: class.into(), does, on };
        let rules = vec![rule("firefox", "", Does::OpenFloating, true), rule("steam", "SDL_app", Does::AlwaysTile, true), rule("", "^Chrome_.*", Does::NeverTile, false), rule("Taskmgr", "", Does::NeverTile, true)];
        let settings = Settings { theme: "Terminal".into(), system_accent_color: false, grid: 4, window_rules: rules, ..Settings::default() };
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/target/media/settings");
        std::fs::create_dir_all(dir).unwrap();
        let send = |config: &ConfigWindow, message: u32, at: LPARAM| unsafe { SendMessageW(config.hwnd, message, 0, at) };
        for (name, page) in [("home", HOME), ("grid", GRID), ("rules", RULES)] {
            let mut config = ConfigWindow::hidden(&settings, 2.0);
            config.set_displays(fake_displays(1));
            config.on_event(EV_NAV, page as u32);
            // (Where the cells are is known once they are painted.)
            config.animate(false);
            let _ = config.picture();
            match page {
                GRID => {
                    let at = config.spot_of(Hit::Cell(1, 0));
                    send(&config, WM_LBUTTONDOWN, at);
                    send(&config, WM_LBUTTONUP, at);
                    for UiEvent::Config(event, argument) in take_ui_events() {
                        config.on_event(event, argument);
                    }
                    send(&config, 0x02A3 /* WM_MOUSELEAVE */, 0);
                }
                // Over the first rule, which shows what can be done to it.
                RULES => _ = send(&config, WM_MOUSEMOVE, (300 << 16 | 800) as LPARAM),
                _ => {}
            }
            config.animate(false);
            save(&mut config.picture().unwrap(), &format!("{dir}/settings-{name}.bmp"));
            drop(config);
            pump();
        }
    }

    /// `cargo test -- --ignored live`: shows the overlay and the settings window for a moment and
    /// writes tiler-*.bmp snapshots of them to the temp directory. Saves nothing else.
    #[test]
    #[ignore = "opens windows on the live desktop"]
    fn live_overlay_and_settings_window() {
        unsafe { windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let mut overlay = Overlay::new();
        overlay.set_theme(Theme::new(crate::theme::Look::System, 0x0064FF, true, true));
        let frame = |rect, width, radius, fill| Frame { rect, color: 0x0064FF, width, radius, fill, opacity: if fill == 24 { 128 } else { 255 }, icon: None };
        overlay.set_frames(vec![frame(Rect::offset_and_size(200, 236, 290, 200), 2, 10, 0), frame(Rect::offset_and_size(510, 236, 290, 200), 2, 8, 56), frame(Rect::offset_and_size(200, 446, 600, 60), 1, 8, 24)], 1.0);
        let rows = [("", "Waiting for a command key..."), ("Ctrl + Left", "Move window left"), ("V", "Open next window below"), ("Enter", "Take window out of its row or column")];
        overlay.show_toast(rows.iter().map(|(l, r)| (l.to_string(), r.to_string())).collect(), Rect::new(0, 0, 1200, 800), 1.0);
        overlay.animate(false); // straight to where things belong
        pump();
        unsafe { (DwmFlush(), DwmFlush()) };
        std::thread::sleep(std::time::Duration::from_millis(300));
        screenshot(Rect::new(190, 226, 838, 516), "tiler-overlay.bmp");
        // The toast in the terminal look, and the icon at the sizes it is used at.
        overlay.set_theme(Theme::new(crate::theme::Look::Terminal, ink::ACCENT, true, true));
        overlay.show_toast(rows.iter().map(|(l, r)| (l.to_lowercase(), r.to_lowercase())).collect(), Rect::new(0, 0, 1200, 800), 1.0);
        overlay.animate(false);
        pump();
        unsafe { (DwmFlush(), DwmFlush()) };
        std::thread::sleep(std::time::Duration::from_millis(300));
        snapshot(overlay.toast, "tiler-toast.bmp");
        if let Some(mut sheet) = Canvas::new(240, 150) {
            sheet.rounded(Rect::new(0, 0, 120, 150), 0, 0, 0, OPAQUE | 0x2B2B2B);
            sheet.rounded(Rect::new(120, 0, 240, 150), 0, 0, 0, OPAQUE | 0xE8E8E8);
            for x in [0, 120] {
                for (size, at) in [(16, (8, 8)), (32, (32, 8)), (64, (8, 60))] {
                    let logo = crate::render::overlay::logo(size, if x == 0 { ink::accent() } else { ink::on_light(ink::accent()) }).unwrap();
                    sheet.image(logo.pixmap(), x + at.0, at.1, size, 255);
                }
            }
            crate::render::tests::save(&sheet, "tiler-logo.bmp");
        }
        // An outline that only moves or fades is not drawn again: it has to look right all the same.
        let card = |left, opacity| Frame { rect: Rect::offset_and_size(left, 560, 300, 160), color: 0x0064FF, width: 2, radius: 10, fill: 56, opacity, icon: None };
        overlay.set_frames(vec![card(200, 255), card(900, 255), card(560, 255)], 1.0);
        overlay.set_frames(vec![card(240, 255), card(900, 90), card(560, 255)], 1.0);
        pump();
        unsafe { (DwmFlush(), DwmFlush()) };
        std::thread::sleep(std::time::Duration::from_millis(300));
        screenshot(Rect::new(190, 550, 1210, 730), "tiler-outline-steps.bmp");
        snapshot(overlay.toast, "tiler-toast.bmp");
        overlay.reset();

        use super::super::config::{EV_CLEAR, EV_CLOSE, EV_NAV, EV_ON, EV_PRIMARY, EV_SEARCH, EV_TYPED};
        use crate::render::settings::{KEYS, RULES};
        let mut config = ConfigWindow::open(&Settings::default(), 1.0);
        for page in 0..8 {
            assert!(matches!(config.on_event(EV_NAV, page), ConfigOutcome::Nothing));
            // As if the mouse were over the second row.
            unsafe { SendMessageW(config.hwnd, WM_MOUSEMOVE, 0, (96 << 16 | 400) as LPARAM) };
            config.animate(false);
            pump();
            snapshot(config.hwnd, &format!("tiler-settings-{page}.bmp"));
        }
        // A page that has just been opened is on its way in: a little off its place, and fainter.
        config.on_event(EV_NAV, 2);
        config.animate(true);
        std::thread::sleep(std::time::Duration::from_millis(20));
        config.animate(true);
        pump();
        snapshot(config.hwnd, "tiler-settings-arriving.bmp");
        config.animate(false);
        // Changes are put into effect at once (tests write no files): a toggle, a choice, a keybinding.
        config.on_event(EV_NAV, 0);
        let ConfigOutcome::Saved { settings, close: false } = config.on_event(EV_PRIMARY, 2) else { panic!("not applied") };
        assert!(!settings.show_startup_window);
        config.on_event(EV_NAV, 1);
        let ConfigOutcome::Saved { settings, close: false } = config.on_event(EV_ON, 1) else { panic!("not applied") };
        assert_eq!("Classic", settings.layout);
        config.on_event(EV_NAV, KEYS as u32);
        unsafe { SetWindowTextW(GetDlgItem(config.hwnd, 1), wide("swap with").as_ptr()) };
        config.on_event(EV_SEARCH, 0);
        // The four of them, under their heading.
        assert_eq!(5, config.row_count());
        let ConfigOutcome::Saved { settings, close: false } = config.on_event(EV_CLEAR, 1) else { panic!("not applied") };
        assert_eq!(1, settings.keybindings.iter().filter(|(_, b)| b.is_none()).count());
        // The eyedropper covers the screen until it is used or, as here with a right click, called off.
        config.on_event(EV_NAV, RULES as u32);
        assert!(matches!(config.on_event(EV_PRIMARY, config.row_of("for a window you click")), ConfigOutcome::Nothing));
        let picker = unsafe { FindWindowW(wide("TilerPicker").as_ptr(), null()) };
        assert!(!picker.is_null());
        unsafe { SendMessageW(picker, WM_RBUTTONUP, 0, 0) };
        assert_eq!(0, unsafe { IsWindow(picker) });
        // Back with a window (the desktop will do), a rule that never tiles its app goes at the top, open.
        let desktop = unsafe { GetShellWindow() } as isize;
        config.picked(desktop);
        let ConfigOutcome::Saved { settings, close: false } = config.on_event(EV_TYPED, 1) else { panic!("not applied") };
        assert_eq!((window::process_name(desktop), crate::settings::Does::NeverTile), (settings.window_rules[0].app.clone(), settings.window_rules[0].does));
        // The icon is drawn in the accent colour: when that changes, the window shows another one.
        let shown = |hwnd| unsafe { SendMessageW(hwnd, WM_GETICON, ICON_BIG as WPARAM, 0) };
        let before = shown(config.hwnd);
        ink::set(&crate::theme::Palette { accent: 0x30C060, ..ink::TERMINAL });
        super::super::refresh_icon();
        assert!(shown(config.hwnd) != 0 && shown(config.hwnd) != before);
        ink::set(&ink::TERMINAL);
        super::super::refresh_icon();
        // Nothing left to save when closing.
        assert!(matches!(config.on_event(EV_CLOSE, 0), ConfigOutcome::Close));
        drop(config);
        pump();
    }
}
