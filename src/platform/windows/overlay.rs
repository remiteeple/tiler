//! The overlay: panel bars with tabs, outlines and toasts.
//!
//! Bars and outlines need per-pixel alpha (the bars sit on the system backdrop, the outlines are
//! translucent and anti-aliased), which GDI cannot draw: those go through `Canvas`. Toasts are opaque
//! and painted with plain GDI.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Controls::MARGINS;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::window::{self, wide};
use super::{post, Msg};
use crate::geom::Rect;
use crate::theme::{ink, Theme};
use crate::tree::NodeId;
use crate::ui::{approach, Clock};
use crate::ui::{Bar, Button, Frame, Shape, ToastRow, UiEvent, GRIP};

const WM_MOUSELEAVE: u32 = 0x02A3;
pub(super) const OPAQUE: u32 = 0xFF00_0000;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Face {
    /// Toasts.
    Regular,
    Bold,
    /// Tab titles, in the Windows look and in the terminal look.
    Bar,
    BarMono,
}

/// What the window procedures need to paint and to interpret clicks.
#[derive(Default)]
struct Shared {
    bars: HashMap<isize, Bar>,
    /// The colour of each outline's inside window.
    insides: HashMap<isize, u32>,
    /// By panel: where its active-tab marker is on the way to (left edge, pixels) and how visible
    /// it is (0 to 255).
    markers: HashMap<NodeId, (f64, f64)>,
    /// How visible the toast is, 0 to 255.
    toast_level: f64,
    theme: Option<Theme>,
    fonts: HashMap<(i32, Face), isize>,
    font_size: i32,
    dark: bool,
    /// The bars sit on the system backdrop (Mica) and paint only what goes on top of it.
    glass: bool,
    toast: Vec<ToastRow>,
    toast_font: i32,
    /// The bar and tab under the cursor.
    hover: Option<(isize, usize)>,
    /// The left button is down on a bar.
    press: Option<Press>,
    /// The tab the cursor carries along its bar: the bar, the tab, and its left edge (client pixels).
    held: Option<(isize, NodeId, f64)>,
    /// By tab: where its left edge is drawn right now, on the way to its place.
    lefts: HashMap<NodeId, f64>,
}

thread_local! {
    static SHARED: RefCell<Shared> = RefCell::new(Shared::default());
}

/// The font of tab titles where the theme names none: the system's, or the monospaced one of the terminal look.
pub(super) fn bar_face(mono: bool) -> &'static str {
    match (mono, window::has_rounded_corners()) {
        (true, true) => "Cascadia Mono",
        (true, false) => "Consolas",
        (false, true) => "Segoe UI Variable Text",
        (false, false) => "Segoe UI",
    }
}

impl Shared {
    fn font(&mut self, pixels: i32, face: Face) -> isize {
        let named = self.theme.as_ref().and_then(|theme| theme.font.clone());
        *self.fonts.entry((pixels, face)).or_insert_with(|| unsafe {
            // What goes through `Canvas::text` needs greyscale smoothing (4): ClearType (5) has no single coverage.
            let (name, weight, quality) = match face {
                Face::Regular => (bar_face(true).to_string(), 400, 5),
                Face::Bold => (bar_face(true).to_string(), 700, 5),
                Face::Bar | Face::BarMono => (named.unwrap_or_else(|| bar_face(face == Face::BarMono).to_string()), 400, 4),
            };
            CreateFontW(-pixels, 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, quality, 0, wide(&name).as_ptr()) as isize
        })
    }

    fn bar_font_size(&self, bar: &Bar) -> i32 {
        ((self.font_size as f64 * bar.scale) as i32).min(bar.rect.height() - 2).max(6)
    }
}

fn tab_width(bar: &Bar) -> i32 {
    crate::ui::tab_width(bar.rect.width(), bar.tabs.len(), bar.scale)
}

/// The index of the tab at client `x` of a bar.
fn hit(bar: &Bar, x: i32) -> Option<usize> {
    Some((x.max(0) / tab_width(bar)) as usize).filter(|&index| index < bar.tabs.len())
}

/// The left button went down on a bar: where the cursor was (on screen, and client x), on which tab,
/// and whether it has gone far enough since to be a drag.
#[derive(Clone, Copy)]
struct Press {
    at: POINT,
    x: i32,
    tab: Option<NodeId>,
    dragging: bool,
    /// What the application was last told of the drag, and when.
    told: Option<(Option<usize>, Instant)>,
}

/// Where the tab the cursor holds came from and where it would be put down, as places on its bar.
fn carried(shared: &Shared, key: isize, bar: &Bar) -> Option<(usize, usize)> {
    let (_, node, left) = shared.held.filter(|held| held.0 == key)?;
    let (from, width) = (bar.tabs.iter().position(|tab| tab.node == node)?, tab_width(bar) as f64);
    Some((from, (((left + width / 2.0) / width).max(0.0) as usize).min(bar.tabs.len() - 1)))
}

/// The place of the tab at `index`, which is not its own while a tab is carried past it.
fn place_of(index: usize, carried: Option<(usize, usize)>) -> usize {
    match carried {
        Some((from, to)) if index == from => to,
        Some((from, to)) => {
            let among_the_rest = index - (index > from) as usize;
            among_the_rest + (among_the_rest >= to) as usize
        }
        None => index,
    }
}

/// 0xRRGGBB to a GDI COLORREF.
fn colorref(rgb: u32) -> u32 {
    (rgb & 0xFF) << 16 | rgb & 0xFF00 | rgb >> 16
}

/// Draws a straight-alpha colour (0xAARRGGBB), thinned by `coverage`, over a premultiplied pixel.
fn over(pixel: &mut u32, argb: u32, coverage: f32) {
    let alpha = ((argb >> 24) as f32 * coverage + 0.5) as u32;
    if alpha == 0 {
        return;
    }
    let below = *pixel;
    let channel = |shift: u32| ((argb >> shift) & 0xFF) * alpha / 255 + ((below >> shift) & 0xFF) * (255 - alpha) / 255;
    *pixel = (alpha + (below >> 24) * (255 - alpha) / 255) << 24 | channel(16) << 16 | channel(8) << 8 | channel(0);
}

/// How much of the pixel at (x, y) a rounded rectangle of the given size at the origin covers, 0 to 1.
fn coverage(x: f32, y: f32, width: f32, height: f32, radius: f32) -> f32 {
    let (dx, dy) = ((x + 0.5 - width / 2.0).abs() - (width / 2.0 - radius), (y + 0.5 - height / 2.0).abs() - (height / 2.0 - radius));
    let outside = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius;
    (0.5 - outside).clamp(0.0, 1.0)
}

/// A bitmap with premultiplied alpha (0xAARRGGBB per pixel, top row first) that can also be drawn on with GDI.
pub(super) struct Canvas {
    pub(super) dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u32,
    width: i32,
    height: i32,
}

thread_local! {
    /// The canvas `Canvas::text` draws glyphs on before it colours them.
    static GLYPHS: RefCell<Option<Canvas>> = const { RefCell::new(None) };
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

impl Canvas {
    /// A transparent canvas; `None` for an empty size or when GDI has run out of memory.
    pub(super) fn new(width: i32, height: i32) -> Option<Canvas> {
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
            SetBkMode(dc, TRANSPARENT as i32);
            Some(Canvas { dc, bitmap, previous, bits: bits as *mut u32, width, height })
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        // The DIB section holds exactly width * height pixels for as long as the canvas lives.
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.width * self.height) as usize) }
    }

    /// A rounded rectangle: a ring `border` wide in `ring` and the inside in `fill` (0xAARRGGBB; 0 draws nothing).
    pub(super) fn rounded(&mut self, r: RECT, radius: i32, border: i32, ring: u32, fill: u32) {
        let (width, height) = (self.width, self.height);
        let (left, right) = (r.left.max(0), r.right.min(width));
        if left >= right {
            return;
        }
        let (w, h, b) = ((r.right - r.left) as f32, (r.bottom - r.top) as f32, border as f32);
        // Only pixels this close to an edge need the distance maths.
        let band = radius.max(border) + 1;
        let pixels = self.pixels();
        // How much of the pixel at (x, y) the ring and the inside cover.
        let cover = |x: i32, y: i32| {
            let (fx, fy) = ((x - r.left) as f32, (y - r.top) as f32);
            let outer = coverage(fx, fy, w, h, radius as f32);
            let inner = if border > 0 { coverage(fx - b, fy - b, w - 2.0 * b, h - 2.0 * b, (radius - border).max(0) as f32) } else { outer };
            (outer - inner, inner)
        };
        for y in r.top.max(0)..r.bottom.min(height) {
            let row = &mut pixels[(y * width) as usize..][..width as usize];
            // Between the corners a row is the same all along: one answer for the run, whether it lies
            // in the ring (near the top or bottom edge) or in the inside.
            let run_from = (r.left + band).clamp(left, right);
            let run_to = (r.right - band).clamp(run_from, right);
            let (ring_part, fill_part) = if y - r.top < band || r.bottom - y <= band { cover(r.left + band, y) } else { (0.0, 1.0) };
            let run = &mut row[run_from as usize..run_to as usize];
            if fill_part == 1.0 && fill >> 24 == 0xFF {
                run.fill(fill); // opaque: nothing of what was there remains
            } else {
                for pixel in run {
                    over(pixel, ring, ring_part);
                    over(pixel, fill, fill_part);
                }
            }
            for x in (left..run_from).chain(run_to..right) {
                let (ring_part, fill_part) = cover(x, y);
                over(&mut row[x as usize], ring, ring_part);
                over(&mut row[x as usize], fill, fill_part);
            }
        }
    }

    /// Text in one colour (0xAARRGGBB). GDI leaves alpha alone, so the glyphs are drawn white on black
    /// on the side and their brightness becomes the coverage. One line, unless `DT_WORDBREAK` is asked for.
    pub(super) fn text(&mut self, font: isize, s: &str, r: RECT, argb: u32, flags: u32) {
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        if w <= 0 || h <= 0 {
            return;
        }
        // One canvas serves the glyphs of every text, growing as needed: making one costs more than the drawing.
        let kept = GLYPHS.take();
        let (kept_width, kept_height) = kept.as_ref().map_or((0, 0), |c| (c.width, c.height));
        let Some(mut glyphs) = kept.filter(|c| c.width >= w && c.height >= h).or_else(|| Canvas::new(w.max(kept_width), h.max(kept_height))) else { return };
        let stride = glyphs.width;
        for y in 0..h {
            glyphs.pixels()[(y * stride) as usize..][..w as usize].fill(0);
        }
        let s: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let old = SelectObject(glyphs.dc, font as HGDIOBJ);
            SetTextColor(glyphs.dc, 0xFFFFFF);
            let lines = if flags & DT_WORDBREAK == 0 { DT_SINGLELINE } else { 0 };
            DrawTextW(glyphs.dc, s.as_ptr(), s.len() as i32, &mut RECT { left: 0, top: 0, right: w, bottom: h }, flags | lines | DT_NOPREFIX);
            SelectObject(glyphs.dc, old);
            GdiFlush();
        }
        let (width, height) = (self.width, self.height);
        let (from, to) = (glyphs.pixels(), self.pixels());
        for y in (0..h).filter(|y| (0..height).contains(&(r.top + y))) {
            for x in (0..w).filter(|x| (0..width).contains(&(r.left + x))) {
                let brightness = from[(y * stride + x) as usize] >> 8 & 0xFF;
                if brightness != 0 {
                    over(&mut to[((r.top + y) * width + r.left + x) as usize], argb, brightness as f32 / 255.0);
                }
            }
        }
        GLYPHS.set(Some(glyphs));
    }

    /// An icon with this picture.
    fn make_icon(&mut self) -> HICON {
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

    fn icon(&mut self, icon: isize, x: i32, y: i32, size: i32) {
        unsafe {
            DrawIconEx(self.dc, x, y, icon as HICON, size, size, 0, null_mut(), DI_NORMAL);
            GdiFlush();
        }
        // Icons without an alpha channel leave alpha at zero: what they drew is opaque.
        let (width, height) = (self.width, self.height);
        let pixels = self.pixels();
        for y in y.max(0)..(y + size).min(height) {
            for pixel in &mut pixels[(y * width + x.max(0)) as usize..(y * width + (x + size).clamp(x.max(0), width)) as usize] {
                if *pixel >> 24 == 0 && *pixel != 0 {
                    *pixel |= OPAQUE;
                }
            }
        }
    }
}

/// The application's icon: one rounded square in one colour, tiled in three by the gaps between its
/// tiles, and the gaps are a T. The tiles are rounded where they meet the gaps too, as windows are:
/// by two thirds of what the square itself is, which still shows at the size of the notification area.
pub(super) fn logo(size: i32, color: u32) -> HICON {
    let (Some(mut canvas), Some(mut square)) = (Canvas::new(size, size), Canvas::new(size, size)) else { return null_mut() };
    let units = |count: i32| count * size / 16;
    // At any size the two gaps are as wide as each other, and the one down the middle is in the middle.
    let gap = ((size / 8) & !1).max(2);
    let (top, left) = (units(5), (size - gap) / 2);
    for (left, top, right, bottom) in [(0, 0, size, top), (0, top + gap, left, size), (left + gap, top + gap, size, size)] {
        canvas.rounded(RECT { left, top, right, bottom }, units(2), 0, 0, OPAQUE | color);
    }
    // Outside, the three have the corners of the square they make up: a pixel is as solid as the lesser of the two.
    square.rounded(RECT { left: 0, top: 0, right: size, bottom: size }, units(3), 0, 0, OPAQUE | color);
    // An icon takes its colours as they are, not multiplied by their alpha as the canvas has them.
    for (pixel, outer) in canvas.pixels().iter_mut().zip(square.pixels().iter()) {
        let alpha = (*pixel >> 24).min(*outer >> 24);
        *pixel = if alpha == 0 { 0 } else { alpha << 24 | color };
    }
    canvas.make_icon()
}

fn fill(dc: HDC, r: &RECT, rgb: u32) {
    unsafe {
        let brush = CreateSolidBrush(colorref(rgb));
        FillRect(dc, r, brush);
        DeleteObject(brush);
    }
}

fn text(dc: HDC, font: isize, s: &str, r: &mut RECT, rgb: u32, flags: u32) {
    let s: Vec<u16> = s.encode_utf16().collect();
    unsafe {
        let old = SelectObject(dc, font as HGDIOBJ);
        SetTextColor(dc, colorref(rgb));
        DrawTextW(dc, s.as_ptr(), s.len() as i32, r, flags | DT_SINGLELINE | DT_NOPREFIX);
        SelectObject(dc, old);
    }
}

fn text_width(dc: HDC, font: isize, s: &str) -> i32 {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    text(dc, font, s, &mut r, 0, DT_CALCRECT);
    r.right
}

fn client_rect(hwnd: HWND) -> RECT {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    unsafe { GetClientRect(hwnd, &mut r) };
    r
}

/// The left edge of the place of the tab that leads to the focused window, if the bar has one.
fn active_tab_left(bar: &Bar, carried: Option<(usize, usize)>) -> Option<f64> {
    bar.tabs.iter().position(|tab| tab.active).map(|index| (place_of(index, carried) as i32 * tab_width(bar)) as f64)
}

/// A tab strip. What marks the active tab travels from tab to tab (see `Overlay::animate`) and comes
/// in two kinds: in the Windows look it is the tab itself, a shape with a round top that is joined to
/// what lies below it; in the terminal look it is the short accent bar the settings window also uses.
/// The tabs travel to their places too, except the one the cursor holds: that one is where the cursor is.
fn paint_bar(shared: &Shared, hwnd: HWND, canvas: &mut Canvas) {
    let (Some(theme), Some(bar)) = (&shared.theme, shared.bars.get(&(hwnd as isize))) else { return };
    let (height, whole) = (canvas.height, RECT { left: 0, top: 0, right: canvas.width, bottom: canvas.height });
    if !shared.glass {
        canvas.rounded(whole, 0, 0, 0, OPAQUE | theme.bar_background);
    }
    let px = |v: f64| (v * bar.scale).round() as i32;
    let font = shared.fonts.get(&(shared.bar_font_size(bar), if theme.mono { Face::BarMono } else { Face::Bar })).copied().unwrap_or(0);
    let width = tab_width(bar);
    let (pad, top) = (px(10.0), px(4.0).min(height / 6));
    let icon_size = px(16.0).min(height - 2 * top - 2);

    let held = shared.held.filter(|held| held.0 == hwnd as isize).and_then(|held| bar.tabs.iter().position(|tab| tab.node == held.1));
    let left_of = |index: usize| shared.lefts.get(&bar.tabs[index].node).map_or(width * index as i32, |left| left.round() as i32);
    let mark = |canvas: &mut Canvas, x: i32, alpha: u32| {
        if theme.mono {
            let (inset, thickness) = (height / 4, px(2.0).max(2));
            canvas.rounded(RECT { left: x + px(5.0), top: inset, right: x + px(5.0) + thickness, bottom: height - inset }, thickness / 2, 0, 0, alpha | theme.focus_border);
        } else {
            // Drawn past the bottom edge, so that only the top corners are round.
            let radius = px(8.0).min((height - top) / 2);
            canvas.rounded(RECT { left: x, top, right: x + width, bottom: height + radius }, radius, 0, 0, alpha | theme.active_tab_background);
        }
    };
    if let Some(&(x, level)) = shared.markers.get(&bar.panel).filter(|marker| marker.1 > 0.0 && held.is_none()) {
        mark(canvas, x.round() as i32, (level as u32) << 24);
    }
    // The tab the cursor holds is drawn last: it covers the ones it is carried past.
    for i in (0..bar.tabs.len()).filter(|&i| Some(i) != held).chain(held) {
        let (tab, left, lifted) = (&bar.tabs[i], left_of(i), Some(i) == held);
        let hovered = held.is_none() && shared.hover == Some((hwnd as isize, i));
        let quiet = |index: usize| !bar.tabs[index].active && shared.hover != Some((hwnd as isize, index));
        if lifted {
            if theme.mono {
                canvas.rounded(RECT { left, top: 0, right: left + width, bottom: height }, 0, px(1.0).max(1), OPAQUE | theme.bar_border, OPAQUE | theme.active_tab_background);
            }
            mark(canvas, left, OPAQUE);
        } else if hovered && !tab.active {
            canvas.rounded(RECT { left: left + px(2.0), top: top.max(px(2.0)), right: left + width - px(2.0), bottom: height - px(2.0) }, px(4.0), 0, 0, 0x12 << 24 | theme.active_tab_text);
        } else if !theme.mono && held.is_none() && i > 0 && quiet(i) && quiet(i - 1) {
            // Windows separates the tabs that are neither selected nor pointed at.
            canvas.rounded(RECT { left, top: height / 2 - px(8.0).min(height / 4), right: left + px(1.0).max(1), bottom: height / 2 + px(8.0).min(height / 4) }, 0, 0, 0, 0x18 << 24 | theme.active_tab_text);
        }
        let color = OPAQUE | if tab.active || hovered || lifted { theme.active_tab_text } else { theme.tab_text };
        let lead = if theme.mono { px(14.0) } else { pad };
        let mut content = RECT { left: left + lead, top: 0, right: left + width - pad, bottom: height };
        let icon = tab.window.map_or(0, window::icon);
        if icon != 0 && icon_size > 6 && content.right - content.left > icon_size * 3 {
            canvas.icon(icon, content.left, (height - icon_size) / 2, icon_size);
            content.left += icon_size + px(8.0);
        }
        canvas.text(font, &tab.title, content, color, DT_VCENTER | DT_END_ELLIPSIS);
    }
    // The end of the bar is kept free of tabs: there the panel is taken hold of as a whole, and a
    // picture of it says how it holds its tiles: side by side, one above the other, or as a stack.
    let (size, gap) = (px(10.0).min(height - px(4.0)).max(2), px(2.0).max(1));
    let (x, y, half) = (canvas.width - (px(GRIP) + size) / 2, (height - size) / 2, (size - gap) / 2);
    let parts = match bar.shape {
        Shape::Row => [(0, 0, half, size), (size - half, 0, size, size)],
        Shape::Column => [(0, 0, size, half), (0, size - half, size, size)],
        Shape::Stack => [(gap, 0, size, size - gap), (0, gap, size - gap, size)],
    };
    for (i, (left, top, right, bottom)) in parts.into_iter().enumerate() {
        // Of a stack, the one behind is fainter.
        let alpha = if bar.shape == Shape::Stack && i == 0 { 0x50 } else { 0xA0 };
        canvas.rounded(RECT { left: x + left, top: y + top, right: x + right, bottom: y + bottom }, px(1.0), 0, 0, alpha << 24 | theme.tab_text);
    }
    if theme.bar_border_width > 0 {
        canvas.rounded(whole, 0, px(theme.bar_border_width as f64).max(1), OPAQUE | theme.bar_border, 0);
    }
}

/// Toast metrics, all derived from the font height: (padding, row height, gap between keys and text).
fn toast_metrics(font: i32) -> (i32, i32, i32) {
    (font + 4, font + 10, font + 2)
}

/// A toast in the application's own look: a line of text, and under it what can be done, with the
/// keys in one right-aligned column and what they do in the next.
fn paint_toast(shared: &Shared, dc: HDC, r: RECT) {
    fill(dc, &r, ink::BG);
    let (pad, row, gap) = toast_metrics(shared.toast_font);
    let font = |face| shared.fonts.get(&(shared.toast_font, face)).copied().unwrap_or(0);
    let (regular, bold) = (font(Face::Regular), font(Face::Bold));
    let keys_column = shared.toast.iter().skip(1).map(|(keys, _)| text_width(dc, regular, keys)).max().unwrap_or(0);
    for (i, (keys, label)) in shared.toast.iter().enumerate() {
        // The headline stands a little apart from the rows.
        let top = pad + row * i as i32 + if i > 0 { row / 3 } else { 0 };
        let mut cell = RECT { left: pad, top, right: r.right - pad, bottom: top + row };
        if i == 0 {
            text(dc, bold, label, &mut cell, ink::TEXT, DT_VCENTER | DT_END_ELLIPSIS);
            continue;
        }
        if keys_column > 0 {
            text(dc, regular, keys, &mut RECT { right: pad + keys_column, ..cell }, ink::accent(), DT_RIGHT | DT_VCENTER);
            cell.left += keys_column + gap;
        }
        text(dc, regular, label, &mut cell, ink::MUTED, DT_VCENTER | DT_END_ELLIPSIS);
    }
}

unsafe extern "system" fn overlay_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let (x, y) = ((lparam & 0xFFFF) as i16 as i32, (lparam >> 16 & 0xFFFF) as i16 as i32);
    let (key, kind) = (hwnd as isize, GetWindowLongPtrW(hwnd, GWLP_USERDATA));
    // The bar's panel and the tab at client `x`: its index and node.
    let at = |x: i32| {
        SHARED.with_borrow(|s| {
            let bar = s.bars.get(&key)?;
            Some((bar.panel, hit(bar, x).map(|index| (index, bar.tabs[index].node))))
        })
    };
    let click = |x: i32, button: Button| {
        if let Some((panel, tab)) = at(x) {
            post(Msg::Ui(UiEvent::Bar { panel, tab: tab.map(|t| t.1), button }));
        }
    };
    let cursor = || {
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        pt
    };
    let moved = |start: POINT| (cursor().x - start.x).abs() > 5 || (cursor().y - start.y).abs() > 5;
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            let r = client_rect(hwnd);
            SHARED.with(|shared| {
                // Never painted while the state is being changed; skip the frame if it ever happens.
                let Ok(shared) = shared.try_borrow() else { return };
                match kind {
                    KIND_BAR => {
                        if let Some(mut canvas) = Canvas::new(r.right, r.bottom) {
                            paint_bar(&shared, hwnd, &mut canvas);
                            // Copies alpha too, which is what lets the backdrop show through.
                            BitBlt(dc, 0, 0, r.right, r.bottom, canvas.dc, 0, 0, SRCCOPY);
                        }
                    }
                    KIND_TOAST => {
                        SetBkMode(dc, TRANSPARENT as i32);
                        paint_toast(&shared, dc, r);
                    }
                    KIND_INSIDE => fill(dc, &r, shared.insides.get(&key).copied().unwrap_or(0)),
                    _ => {} // the strips of an outline are drawn by `show_frame`
                }
            });
            EndPaint(hwnd, &ps);
        }
        // The backdrop is only drawn for the active window, and a bar never is: claim to be.
        WM_NCACTIVATE if kind == KIND_BAR => return DefWindowProcW(hwnd, msg, 1, lparam),
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_MOUSEMOVE => {
            let press = SHARED.with_borrow(|s| s.press);
            // Nothing lights up under a tab that is being carried.
            let hover = at(x).and_then(|(_, tab)| tab).map(|(index, _)| (key, index)).filter(|_| press.is_none());
            if SHARED.with_borrow_mut(|s| std::mem::replace(&mut s.hover, hover) != hover) {
                InvalidateRect(hwnd, null(), 0);
                let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                TrackMouseEvent(&mut track);
            }
            // Dragging: the tab that was pressed (or, pressed beside the tabs, the whole bar).
            let (Some(press), Some((panel, _))) = (press.filter(|p| p.dragging || moved(p.at)), at(x)) else { return 0 };
            // A tab goes along its bar with the cursor, until the cursor leaves the bar behind.
            let r = client_rect(hwnd);
            let to = press.tab.and_then(|tab| {
                SHARED.with_borrow_mut(|s| {
                    s.held = None;
                    let bar = s.bars.get(&key)?;
                    let (from, width, reach) = (bar.tabs.iter().position(|t| t.node == tab)?, tab_width(bar), r.bottom);
                    if !(-reach..r.right + reach).contains(&x) || !(-reach..2 * reach).contains(&y) {
                        return None;
                    }
                    let left = (from as i32 * width + x - press.x).clamp(0, (r.right - width).max(0)) as f64;
                    s.held = Some((key, tab, left));
                    s.lefts.insert(tab, left);
                    s.markers.insert(panel, (left, 255.0));
                    carried(s, key, s.bars.get(&key)?).map(|(_, to)| to)
                })
            });
            // Drawn at once: the tab is under the cursor, not a frame behind it.
            InvalidateRect(hwnd, null(), 0);
            UpdateWindow(hwnd);
            // The application has work to do when the place changes, and off the bar, where the
            // outline follows the cursor, once per frame or so: not for every move of the mouse.
            let due = press.told.is_none_or(|(place, when)| place != to || to.is_none() && when.elapsed() >= Duration::from_millis(8));
            let told = if due { Some((to, Instant::now())) } else { press.told };
            SHARED.with_borrow_mut(|s| s.press = Some(Press { dragging: true, told, ..press }));
            if due {
                post(Msg::Ui(UiEvent::BarDragging { panel, tab: press.tab, to }));
            }
        }
        WM_MOUSELEAVE => {
            SHARED.with_borrow_mut(|s| s.hover = None);
            InvalidateRect(hwnd, null(), 0);
        }
        WM_LBUTTONDOWN => {
            let tab = at(x).and_then(|(_, tab)| tab).map(|(_, node)| node);
            SHARED.with_borrow_mut(|s| s.press = Some(Press { at: cursor(), x, tab, dragging: false, told: None }));
            SetCapture(hwnd);
        }
        WM_LBUTTONUP => {
            // Where the tab is put down is where it was last carried to.
            let (press, to) = SHARED.with_borrow_mut(|s| {
                let to = s.bars.get(&key).and_then(|bar| carried(s, key, bar)).map(|(_, to)| to);
                s.held = None;
                (s.press.take(), to)
            });
            ReleaseCapture(); // after the state is put away: it sends WM_CAPTURECHANGED
            InvalidateRect(hwnd, null(), 0);
            match (press, at(x)) {
                (Some(press), Some((panel, _))) if press.dragging => _ = post(Msg::Ui(UiEvent::BarDropped { panel, tab: press.tab, to })),
                (Some(press), _) => click(press.x, Button::Left),
                _ => {}
            }
        }
        // Taken away in the middle of a drag (by Alt+Tab, say): nothing is dropped.
        WM_CAPTURECHANGED => {
            let dragging = SHARED.with_borrow_mut(|s| {
                s.held = None;
                s.press.take().is_some_and(|press| press.dragging)
            });
            if let Some((panel, _)) = at(0).filter(|_| dragging) {
                InvalidateRect(hwnd, null(), 0);
                post(Msg::Ui(UiEvent::BarLetGo { panel }));
            }
        }
        WM_MBUTTONUP => click(x, Button::Middle),
        WM_RBUTTONUP => click(x, Button::Right),
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    0
}

const OVERLAY_CLASS: &str = "TilerOverlay";
const TOAST_CLASS: &str = "TilerToast";
const KIND_BAR: isize = 1;
const KIND_FRAME: isize = 2;
const KIND_TOAST: isize = 3;
const KIND_INSIDE: isize = 4;

fn create_overlay(kind: isize) -> HWND {
    let (class, ex_style) = match kind {
        KIND_BAR => (OVERLAY_CLASS, 0),
        KIND_FRAME | KIND_INSIDE => (OVERLAY_CLASS, WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT),
        _ => (TOAST_CLASS, WS_EX_TOPMOST | WS_EX_LAYERED),
    };
    unsafe {
        let hwnd = CreateWindowExW(ex_style | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, wide(class).as_ptr(), null(), WS_POPUP, 0, 0, 0, 0, null_mut(), null_mut(), null_mut(), null());
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, kind);
        // These fail harmlessly where the system does not know them (Windows 10, early Windows 11).
        let attribute = |id: i32, value: i32| DwmSetWindowAttribute(hwnd, id as u32, &value as *const i32 as *const _, 4) == 0;
        match kind {
            KIND_BAR => {
                // Read first: the calls below send messages to the window, which looks at the shared state.
                let Some((radius, dark, backdrop, border)) = SHARED.with_borrow(|s| s.theme.as_ref().map(|t| (t.bar_radius, s.dark, t.bar_backdrop, t.bar_border))) else { return hwnd };
                attribute(DWMWA_WINDOW_CORNER_PREFERENCE, match radius {
                    0 => DWMWCP_DONOTROUND,
                    1..=5 => DWMWCP_ROUNDSMALL,
                    _ => DWMWCP_ROUND,
                });
                attribute(DWMWA_USE_IMMERSIVE_DARK_MODE, dark as i32);
                // Mica, unless the theme paints its own background.
                let glass = backdrop && attribute(DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_TABBEDWINDOW);
                if !glass {
                    attribute(DWMWA_BORDER_COLOR, colorref(border) as i32);
                }
                if glass {
                    DwmExtendFrameIntoClientArea(hwnd, &MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 });
                    SendMessageW(hwnd, WM_NCACTIVATE, 1, 0);
                }
                SHARED.with_borrow_mut(|s| s.glass = glass);
            }
            KIND_TOAST => {
                attribute(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND);
                attribute(DWMWA_BORDER_COLOR, ink::RULE as i32); // a grey: the same as a COLORREF
            }
            _ => {}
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
/// corners, and one for the inside. However large the outline, redrawing it touches only the strips,
/// and that is what makes it cheap enough to animate.
type FrameWindows = [HWND; 5];

/// The band along the edges that holds everything but the plain inside, and the four strips that
/// cover it (left, top, width, height within the outline).
fn strips(frame: &Frame, scale: f64) -> (i32, [(i32, i32, i32, i32); 4]) {
    let (width, height) = (frame.rect.width(), frame.rect.height());
    let (border, radius) = (((frame.width as f64 * scale) as i32).max(1), (frame.radius as f64 * scale) as i32);
    let band = (radius.max(border) + 1).min(width / 2).min(height / 2);
    (band, [(0, 0, width, band), (0, height - band, width, band), (0, band, band, height - 2 * band), (width - band, band, band, height - 2 * band)])
}

/// Shows an outline where `before` was shown in the same windows (none: they are hidden). Only what
/// changed is done: an outline that merely moves or fades, which is most of what outlines do, is not
/// drawn again.
fn show_frame(windows: &FrameWindows, frame: &Frame, before: Option<&Frame>, scale: f64) {
    let (left, top, width, height) = (frame.rect.left, frame.rect.top, frame.rect.width(), frame.rect.height());
    let (border, radius) = (((frame.width as f64 * scale) as i32).max(1), (frame.radius as f64 * scale) as i32);
    let (band, strips) = strips(frame, scale);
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
            let Some(mut canvas) = Canvas::new(w, h) else {
                hide(hwnd);
                continue;
            };
            // The whole outline, seen from this strip.
            canvas.rounded(RECT { left: -x, top: -y, right: width - x, bottom: height - y }, radius, border, OPAQUE | frame.color, (frame.fill as u32) << 24 | frame.color);
            UpdateLayeredWindow(hwnd, null_mut(), &at, &SIZE { cx: w, cy: h }, canvas.dc, &POINT { x: 0, y: 0 }, 0, &blend, ULW_ALPHA);
            if !was_shown(i) {
                SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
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
        return;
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
}

pub struct Overlay {
    bars: Vec<HWND>,
    shown_bars: Vec<Bar>,
    /// By panel: where its bar is drawn right now, on the way to where it belongs.
    bar_rects: HashMap<NodeId, [f64; 4]>,
    /// Where each bar window was last put.
    placed: HashMap<isize, Rect>,
    frames: Vec<FrameWindows>,
    shown_frames: Vec<Frame>,
    toast: HWND,
    /// Where the toast rests, how far it slides in, and whether it is wanted.
    toast_rect: Rect,
    toast_slide: i32,
    toast_wanted: bool,
    clock: Clock,
}

impl Overlay {
    pub fn new() -> Self {
        for (name, style) in [(OVERLAY_CLASS, 0), (TOAST_CLASS, CS_DROPSHADOW)] {
            unsafe {
                let class_name = wide(name);
                let mut class: WNDCLASSW = std::mem::zeroed();
                class.style = style;
                class.lpfnWndProc = Some(overlay_proc);
                class.lpszClassName = class_name.as_ptr();
                class.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
                RegisterClassW(&class);
            }
        }
        Overlay {
            bars: Vec::new(),
            shown_bars: Vec::new(),
            bar_rects: HashMap::new(),
            placed: HashMap::new(),
            frames: Vec::new(),
            shown_frames: Vec::new(),
            toast: null_mut(),
            toast_rect: Rect::default(),
            toast_slide: 0,
            toast_wanted: false,
            clock: Clock::default(),
        }
    }

    /// Destroys the windows; they are recreated on demand. Needed after switching virtual desktops,
    /// because windows stay on the desktop they were created on.
    pub fn reset(&mut self) {
        for hwnd in self.bars.drain(..).chain(self.frames.drain(..).flatten()).chain([self.toast]) {
            if !hwnd.is_null() {
                unsafe { DestroyWindow(hwnd) };
            }
        }
        self.toast = null_mut();
        self.toast_wanted = false;
        self.shown_bars.clear();
        self.shown_frames.clear();
        self.bar_rects.clear();
        self.placed.clear();
        SHARED.with_borrow_mut(|s| (s.bars.clear(), s.insides.clear(), s.markers.clear(), s.lefts.clear(), s.hover = None, s.press = None, s.held = None, s.toast_level = 0.0));
    }

    /// `font_size` is the bar font in unscaled pixels; `dark` picks the backdrop of the Windows look.
    pub fn set_theme(&mut self, theme: Theme, font_size: i32, dark: bool) {
        // The windows are created to suit the theme (backdrop, corners): start over.
        self.reset();
        SHARED.with_borrow_mut(|s| {
            // The theme may name another font for the tabs: the ones made for the last theme go.
            s.fonts.retain(|(_, face), font| {
                let kept = matches!(face, Face::Regular | Face::Bold);
                if !kept {
                    unsafe { DeleteObject(*font as HGDIOBJ) };
                }
                kept
            });
            (s.theme, s.font_size, s.dark) = (Some(theme), font_size, dark);
        });
    }

    /// Says where the bars belong and what is on them; `animate` takes them there.
    pub fn set_bars(&mut self, bars: Vec<Bar>) {
        if bars == self.shown_bars {
            return;
        }
        while self.bars.len() < bars.len() {
            self.bars.push(create_overlay(KIND_BAR));
        }
        SHARED.with_borrow_mut(|s| {
            s.bars = self.bars.iter().zip(&bars).map(|(&hwnd, bar)| (hwnd as isize, bar.clone())).collect();
            let face = if s.theme.as_ref().is_some_and(|theme| theme.mono) { Face::BarMono } else { Face::Bar };
            for bar in &bars {
                s.font(s.bar_font_size(bar), face);
                // A bar that is new is simply there, marker and all; only what already exists travels.
                s.markers.entry(bar.panel).or_insert_with(|| active_tab_left(bar, None).map_or((0.0, 0.0), |left| (left, 255.0)));
            }
            s.markers.retain(|panel, _| bars.iter().any(|bar| bar.panel == *panel));
            s.lefts.retain(|node, _| bars.iter().any(|bar| bar.tabs.iter().any(|tab| tab.node == *node)));
        });
        self.bar_rects.retain(|panel, _| bars.iter().any(|bar| bar.panel == *panel));
        for bar in &bars {
            let r = bar.rect;
            self.bar_rects.entry(bar.panel).or_insert([r.left as f64, r.top as f64, r.right as f64, r.bottom as f64]);
        }
        for &hwnd in &self.bars[bars.len()..] {
            hide(hwnd);
            self.placed.remove(&(hwnd as isize));
        }
        self.shown_bars = bars;
        // In place and repainted now; the clock takes care of the rest.
        self.clock.tick();
        self.step_bars(0.0);
        self.bars.iter().take(self.shown_bars.len()).for_each(|&hwnd| _ = unsafe { InvalidateRect(hwnd, null(), 0) });
    }

    /// Moves every bar, its tabs and its marker a step towards where they belong; true once all are there.
    fn step_bars(&mut self, seconds: f64) -> bool {
        let mut arrived = true;
        for (&hwnd, bar) in self.bars.iter().zip(&self.shown_bars) {
            let (r, at) = (bar.rect, self.bar_rects.entry(bar.panel).or_default());
            let goal = [r.left as f64, r.top as f64, r.right as f64, r.bottom as f64];
            *at = std::array::from_fn(|i| approach(at[i], goal[i], seconds));
            let repaint = SHARED.with_borrow_mut(|s| {
                let (carried, held, mut moved) = (carried(s, hwnd as isize, bar), s.held.filter(|held| held.0 == hwnd as isize), false);
                for (i, tab) in bar.tabs.iter().enumerate() {
                    // A tab that is new is simply there; the one the cursor holds is where the cursor is.
                    let goal = (place_of(i, carried) as i32 * tab_width(bar)) as f64;
                    let left = s.lefts.entry(tab.node).or_insert(goal);
                    if held.is_none_or(|held| held.1 != tab.node) {
                        let before = std::mem::replace(left, approach(*left, goal, seconds));
                        moved |= *left != before;
                        arrived &= *left == goal;
                    }
                }
                let Some(marker) = s.markers.get_mut(&bar.panel).filter(|_| held.is_none()) else { return moved };
                let (before, goal) = (*marker, active_tab_left(bar, carried));
                match goal {
                    // Fading in, it starts where it belongs; otherwise it travels there.
                    Some(left) => *marker = (if marker.1 == 0.0 { left } else { approach(marker.0, left, seconds) }, approach(marker.1, 255.0, seconds)),
                    None => marker.1 = approach(marker.1, 0.0, seconds),
                }
                arrived &= goal.is_none_or(|left| marker.0 == left) && (marker.1 == 0.0 || marker.1 == 255.0);
                moved || *marker != before
            });
            arrived &= *at == goal;
            let now = Rect::new(at[0].round() as i32, at[1].round() as i32, at[2].round() as i32, at[3].round() as i32);
            match self.placed.insert(hwnd as isize, now) {
                Some(before) if before == now => {
                    if repaint {
                        // Drawn within this frame, not whenever the queue next runs dry.
                        unsafe { (InvalidateRect(hwnd, null(), 0), UpdateWindow(hwnd)) };
                    }
                }
                // Raised only when it appears, so that floating windows can stay on top of it.
                before => place(hwnd, now, before.is_none()),
            }
        }
        arrived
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
        let r = self.toast_rect;
        let lower = (self.toast_slide as f64 * (255.0 - level) / 255.0).round() as i32;
        unsafe {
            SetLayeredWindowAttributes(self.toast, 0, level as u8, LWA_ALPHA);
            if level == 0.0 {
                ShowWindow(self.toast, SW_HIDE);
            } else {
                SetWindowPos(self.toast, HWND_TOPMOST, r.left, r.top + lower, r.width(), r.height(), SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
        }
        level == goal
    }

    /// Moves bars and toasts a frame further along; `enabled` false takes them all the way at once.
    pub fn animate(&mut self, enabled: bool) {
        if !self.clock.is_running() {
            return;
        }
        let seconds = if enabled { self.clock.tick() } else { f64::INFINITY };
        // Both, even when the first has arrived.
        let (bars, toast) = (self.step_bars(seconds), self.step_toast(seconds));
        if bars && toast {
            self.clock.stop();
        }
    }

    pub fn is_animating(&self) -> bool {
        self.clock.is_running()
    }

    /// Something on a bar was moved by hand: `animate` has work to do.
    pub fn wake(&mut self) {
        if !self.clock.is_running() {
            self.clock.tick();
        }
    }

    /// Ends a drag on a bar without a drop: what was carried is the application's from here on.
    pub fn let_go(&mut self) {
        SHARED.with_borrow_mut(|s| (s.press, s.held) = (None, None));
        unsafe { ReleaseCapture() };
        self.wake();
    }

    /// Shows these outlines (and no others). `scale` converts their widths to pixels.
    pub fn set_frames(&mut self, frames: Vec<Frame>, scale: f64) {
        if frames == self.shown_frames {
            return;
        }
        while self.frames.len() < frames.len() {
            self.frames.push([KIND_FRAME, KIND_FRAME, KIND_FRAME, KIND_FRAME, KIND_INSIDE].map(create_overlay));
        }
        for (i, windows) in self.frames.iter().enumerate() {
            match (frames.get(i), self.shown_frames.get(i)) {
                (Some(frame), before) if before != Some(frame) => show_frame(windows, frame, before, scale),
                (None, Some(_)) => windows.iter().for_each(|&hwnd| hide(hwnd)),
                _ => {}
            }
        }
        self.shown_frames = frames;
    }

    /// Shows a message at the bottom of `area`: a headline (the first row's text) and rows of
    /// key combination plus text.
    pub fn show_toast(&mut self, rows: Vec<ToastRow>, area: Rect, scale: f64) {
        if self.toast.is_null() {
            self.toast = create_overlay(KIND_TOAST);
        }
        let size = (14.0 * scale) as i32;
        let (regular, bold) = SHARED.with_borrow_mut(|s| {
            s.toast_font = size;
            (s.font(size, Face::Regular), s.font(size, Face::Bold))
        });
        let (pad, row, gap) = toast_metrics(size);
        let width = unsafe {
            let dc = GetDC(self.toast);
            let widest = |column: fn(&ToastRow) -> &String| rows.iter().skip(1).map(|r| text_width(dc, regular, column(r))).max().unwrap_or(0);
            let headline = rows.first().map_or(0, |(_, text)| text_width(dc, bold, text));
            let (keys, labels) = (widest(|r| &r.0), widest(|r| &r.1));
            ReleaseDC(self.toast, dc);
            headline.max(keys + if keys > 0 { gap } else { 0 } + labels) + 2 * pad
        };
        let height = row * rows.len() as i32 + if rows.len() > 1 { row / 3 } else { 0 } + 2 * pad;
        SHARED.with_borrow_mut(|s| s.toast = rows);
        let (left, top) = (area.left + (area.width() - width) / 2, area.bottom - height - (72.0 * scale) as i32);
        (self.toast_rect, self.toast_slide, self.toast_wanted) = (Rect::offset_and_size(left, top.max(area.top), width, height), (10.0 * scale) as i32, true);
        unsafe { InvalidateRect(self.toast, null(), 0) };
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
    use super::*;
    use crate::settings::Settings;
    use crate::ui::{ConfigOutcome, Tab};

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

    /// `cargo test --release -- --ignored perf --nocapture`: what drawing costs. On a 240 Hz display a
    /// frame is 4 ms, and several outlines move in it.
    #[test]
    #[ignore = "measures drawing on the live desktop"]
    fn perf_drawing() {
        unsafe { windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let mut overlay = Overlay::new();
        overlay.set_theme(Theme::new(crate::theme::Look::System, 0x0064FF, true, true), 12, true);
        let frame = |rect, fill, opacity| Frame { rect, color: 0x0064FF, width: 2, radius: 8, fill, opacity };
        fn time(overlay: &mut Overlay, name: &str, step: &mut dyn FnMut(&mut Overlay, i32)) {
            step(overlay, 0);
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
        overlay.set_frames(Vec::new(), 1.0);
        let tab = |node, title: &str, active| Tab { node, title: title.to_string(), window: None, active };
        let tabs = |count: u64| (1..=count).map(|n| tab(n, "A window title of ordinary length - Program", n == 2)).collect();
        for (name, width, count) in [("bar 600 wide, 3 tabs", 600, 3), ("bar 3400 wide, 12 tabs", 3400, 12)] {
            overlay.set_bars(vec![Bar { panel: 7, shape: Shape::Row, rect: Rect::offset_and_size(20, 20, width, 28), scale: 1.0, tabs: tabs(count) }]);
            overlay.animate(false);
            time(&mut overlay, name, &mut |o, _| unsafe {
                InvalidateRect(o.bars[0], null(), 0);
                UpdateWindow(o.bars[0]);
            });
        }
        overlay.reset();
        let config = ConfigWindow::open(&Settings::default(), 1.0);
        pump();
        time(&mut overlay, "settings window", &mut |_, _| unsafe {
            InvalidateRect(config.hwnd, null(), 0);
            UpdateWindow(config.hwnd);
        });
    }

    /// `cargo test -- --ignored live_editing_and_sharing`: goes through the appearance, layout and
    /// sharing pages of the settings window as a user would, and writes tiler-*.bmp pictures of them
    /// to the temp directory. Tests write no files of the user's and leave the clipboard alone.
    #[test]
    #[ignore = "opens windows on the live desktop"]
    fn live_editing_and_sharing() {
        use super::super::config::{EV_BACK, EV_EDIT, EV_NAV, EV_ON, EV_PRIMARY, EV_RESET, EV_SEGMENTS, LAYOUTS_PAGE, SEGMENTS, SHARING, THEME};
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

        // Appearance: the theme and what it is made of, on one page. An arrow changes the corners of
        // the tab bars, and the theme as text says so.
        config.on_event(EV_NAV, THEME as u32);
        show(&mut config, "tiler-appearance.bmp");
        let corners = config.row_of("tab bar corners (px)");
        let ConfigOutcome::Saved { close: false, .. } = config.on_event(EV_ON, corners) else { panic!("not applied") };
        let edit = config.row_of("the theme as text");
        config.on_event(EV_PRIMARY, edit);
        show(&mut config, "tiler-theme-editor.bmp");
        let whole = config.source();
        assert!(whole.contains("panel-bar {") && whole.contains("font-size: 12px") && whole.contains("border-radius: 5px"), "{whole}");
        // What is typed is the theme once it is applied; back leaves the editor.
        type_in(&config, &whole.replace("font-size: 12px", "font-size: 15px"));
        let ConfigOutcome::Saved { close: false, .. } = config.on_event(EV_EDIT, 2) else { panic!("not applied") };
        assert!(config.source().contains("font-size: 15px") && config.said() == "applied");
        config.on_event(EV_EDIT, 0);
        // The theme is no longer as it came. Undoing that is asked about first, and done at the second click.
        let undo = config.row_of("undo your changes to this theme");
        assert!(matches!(config.on_event(EV_PRIMARY, undo), ConfigOutcome::Nothing) && config.said().starts_with("click again"));
        show(&mut config, "tiler-confirm.bmp");
        assert!(matches!(config.on_event(EV_PRIMARY, undo), ConfigOutcome::Saved { close: false, .. }));
        assert_eq!("terminal is as it came", config.said());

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

        // The layout page: the rules of the layout are edited the same way. Rules that cannot be read
        // change nothing and keep the editor open, with what is wrong with them below.
        config.on_event(EV_NAV, LAYOUTS_PAGE as u32);
        show(&mut config, "tiler-layout.bmp");
        let rules = config.row_of("its rules");
        config.on_event(EV_PRIMARY, rules);
        assert!(config.source().contains("<use layout=\"MasterStack\"/>"), "{}", config.source());
        type_in(&config, "<layout><place into=\"biggest\"/></layout>");
        assert!(matches!(config.on_event(EV_EDIT, 0), ConfigOutcome::Nothing));
        assert!(config.said().contains("is not a tile") && config.source().contains("biggest"), "{}", config.said());
        show(&mut config, "tiler-layout-editor.bmp");
        type_in(&config, "<layout>\r\n  <place when=\"tiles below 2\" new=\"tile\" main=\"70%\"/>\r\n  <place into=\"last\"/>\r\n</layout>");
        assert!(matches!(config.on_event(EV_EDIT, 0), ConfigOutcome::Saved { close: false, .. }));

        // Segmentation: a way to split the display up is chosen, and shaped in the picture of it.
        config.on_event(EV_NAV, SEGMENTS as u32);
        show(&mut config, "tiler-segmentation-none.bmp");
        let in_use = config.row_of("split the display up");
        let ConfigOutcome::Saved { settings, .. } = config.on_event(EV_ON, in_use) else { panic!("not applied") };
        assert_eq!(Some("3 columns".to_string()), settings.segments().map(|segments| segments.label()));
        // The place that takes the first window is the chosen one until another is clicked.
        show(&mut config, "tiler-segmentation.bmp");
        assert_eq!("1 of 3", config.value_of("place"));
        // What the mouse does in the picture reaches the application as one event, when it lets go.
        let mouse = |config: &mut ConfigWindow, moves: &[(u32, LPARAM)]| {
            moves.iter().for_each(|&(message, at)| _ = unsafe { SendMessageW(config.hwnd, message, 0, at) });
            assert!(take_ui_events().iter().any(|event| matches!(event, UiEvent::Config(EV_SEGMENTS, 0))));
            let outcome = config.on_event(EV_SEGMENTS, 0);
            config.animate(false);
            pump();
            outcome
        };
        let first = config.spot(0, Some(0));
        assert!(matches!(mouse(&mut config, &[(WM_LBUTTONDOWN, first), (WM_LBUTTONUP, first)]), ConfigOutcome::Nothing));
        assert_eq!("2 of 3", config.value_of("place"));
        // The line after the first column is dragged to the right: the column is wider, the next narrower.
        let line = config.spot(0, None);
        let ConfigOutcome::Saved { settings, .. } = mouse(&mut config, &[(WM_LBUTTONDOWN, line), (WM_MOUSEMOVE, line + 60), (WM_LBUTTONUP, line + 60)]) else { panic!("not applied") };
        let split = settings.segments().unwrap();
        assert!(split.share(0, None) > 40 && split.share(1, None) < 27 && split.share(2, None) == 33, "{split:?}");
        // The arrows of a row do the same a hundredth at a time, and a place is added below the chosen one.
        let (share, below) = (config.row_of("its column's share of the display"), config.row_of("a place after it in its column"));
        let ConfigOutcome::Saved { settings, .. } = config.on_event(EV_BACK, share) else { panic!("not applied") };
        assert_eq!(split.share(0, None) - 1, settings.segments().unwrap().share(0, None));
        let ConfigOutcome::Saved { settings, .. } = config.on_event(EV_PRIMARY, below) else { panic!("not applied") };
        assert_eq!("3 columns, 4 places, wide left", settings.segments().unwrap().label());
        show(&mut config, "tiler-segmentation-shaped.bmp");
        // Carried onto a place of another column, a place takes its column there, and the other comes here.
        let (from, onto) = (config.spot(0, Some(1)), config.spot(2, Some(0)));
        unsafe { (SendMessageW(config.hwnd, WM_LBUTTONDOWN, 0, from), SendMessageW(config.hwnd, WM_MOUSEMOVE, 0, onto)) };
        pump();
        snapshot(config.hwnd, "tiler-segmentation-carried.bmp");
        let ConfigOutcome::Saved { settings, .. } = mouse(&mut config, &[(WM_LBUTTONUP, onto)]) else { panic!("not applied") };
        assert_eq!((33, 2, "3 columns, 4 places, wide right"), (settings.segments().unwrap().share(0, None), settings.segments().unwrap().columns()[2].rows().len(), settings.segments().unwrap().label().as_str()));
        // Taken away again, and the columns made alike: three columns as before.
        let (remove, even) = (config.row_of("remove this place"), config.row_of("every place the same size"));
        config.on_event(EV_PRIMARY, remove);
        let ConfigOutcome::Saved { settings, .. } = config.on_event(EV_PRIMARY, even) else { panic!("not applied") };
        assert_eq!(Some("3 columns".to_string()), settings.segments().map(|segments| segments.label()));
        // One more way is made like it, and taken off the list again, which asks first.
        let another = config.row_of("another way to split it up");
        let ConfigOutcome::Saved { settings, .. } = config.on_event(EV_PRIMARY, another) else { panic!("not applied") };
        assert_eq!((5, 5), (settings.segmentations.len(), settings.segmentation));
        let remove = config.row_of("remove this one");
        assert!(matches!(config.on_event(EV_PRIMARY, remove), ConfigOutcome::Nothing) && config.said().starts_with("click again"));
        let ConfigOutcome::Saved { settings, .. } = config.on_event(EV_PRIMARY, remove) else { panic!("not applied") };
        assert_eq!((4, None), (settings.segmentations.len(), settings.segments()));

        // Sharing: a code holds the settings and what the user made of the layout.
        config.on_event(EV_NAV, 0);
        config.on_event(EV_PRIMARY, 2); // "show the hotkey when tiler starts": off
        config.on_event(EV_NAV, SHARING as u32);
        let copy = config.row_of("your settings as a code");
        config.on_event(EV_PRIMARY, copy);
        show(&mut config, "tiler-sharing.bmp");
        assert!(config.said().starts_with("copied a code"), "{}", config.said());
        // Everything back as it came (which asks first), and then only the layout page of the code is taken.
        config.on_event(EV_RESET, 0);
        let ConfigOutcome::Saved { settings, .. } = config.on_event(EV_RESET, 0) else { panic!("not reset") };
        assert!(settings.show_startup_window);
        let layout = config.row_of("only layout");
        assert!(matches!(config.on_event(EV_PRIMARY, layout), ConfigOutcome::Nothing));
        let ConfigOutcome::Saved { settings, .. } = config.on_event(EV_PRIMARY, layout) else { panic!("not imported") };
        assert!(settings.show_startup_window && config.said() == "imported the layout settings", "{}", config.said());
        config.on_event(EV_NAV, LAYOUTS_PAGE as u32);
        let rules = config.row_of("its rules");
        config.on_event(EV_PRIMARY, rules);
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
            if let Some(mut canvas) = Canvas::new(r.width(), r.height()) {
                BitBlt(canvas.dc, 0, 0, r.width(), r.height(), screen, r.left, r.top, SRCCOPY | CAPTUREBLT);
                save(&mut canvas, name);
            }
            ReleaseDC(null_mut(), screen);
        }
    }

    fn save(canvas: &mut Canvas, name: &str) {
        unsafe {
            GdiFlush();
            let mut file = b"BM".to_vec();
            let pixels: Vec<u8> = canvas.pixels().iter().flat_map(|p| p.to_le_bytes()).collect();
            file.extend((54 + pixels.len() as u32).to_le_bytes());
            file.extend([0u8; 4]);
            file.extend(54u32.to_le_bytes());
            let header = BITMAPINFOHEADER { biSize: 40, biWidth: canvas.width, biHeight: -canvas.height, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
            file.extend(std::slice::from_raw_parts(&header as *const _ as *const u8, 40));
            file.extend(pixels);
            std::fs::write(std::env::temp_dir().join(name), file).unwrap();
        }
    }

    /// `cargo test -- --ignored live`: shows the overlay and the settings window for a moment and
    /// writes tiler-*.bmp snapshots of them to the temp directory. Saves nothing else.
    #[test]
    #[ignore = "opens windows on the live desktop"]
    fn live_overlay_and_settings_window() {
        unsafe { windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let mut overlay = Overlay::new();
        let theme = Theme::new(crate::theme::Look::System, 0x0064FF, true, true);
        
        overlay.set_theme(theme, 12, true);

        let own = window::top_level_windows().into_iter().find(|&w| window::icon(w) != 0).unwrap_or(0); // any real window, for its icon
        let tab = |node, title: &str, active| Tab { node, title: title.to_string(), window: Some(own), active };
        let tabs = vec![tab(1, "Untitled - Notepad", false), tab(2, "[2] A very long window title that has to be cut off somewhere", true), tab(3, "Terminal", false)];
        overlay.set_bars(vec![Bar { panel: 7, shape: Shape::Stack, rect: Rect::offset_and_size(200, 200, 628, 28), scale: 1.0, tabs }]);
        SHARED.with_borrow_mut(|s| s.hover = Some((overlay.bars[0] as isize, 0)));
        let frame = |rect, width, radius, fill| Frame { rect, color: 0x0064FF, width, radius, fill, opacity: if fill == 24 { 128 } else { 255 } };
        overlay.set_frames(vec![frame(Rect::offset_and_size(200, 236, 290, 200), 2, 10, 0), frame(Rect::offset_and_size(510, 236, 290, 200), 2, 8, 56), frame(Rect::offset_and_size(200, 446, 600, 60), 1, 8, 24)], 1.0);
        let rows = [("", "Waiting for a command key..."), ("Ctrl + Left", "Move left"), ("V", "Create vertical panel"), ("Enter", "Pull window up")];
        overlay.show_toast(rows.iter().map(|(l, r)| (l.to_string(), r.to_string())).collect(), Rect::new(0, 0, 1200, 800), 1.0);
        overlay.animate(false); // straight to where things belong
        // Bars are not topmost; for the picture this one has to be above whatever is on screen.
        unsafe { SetWindowPos(overlay.bars[0], HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
        pump();
        unsafe { (DwmFlush(), DwmFlush()) };
        std::thread::sleep(std::time::Duration::from_millis(300));
        screenshot(Rect::new(190, 190, 838, 516), "tiler-overlay.bmp");
        snapshot(overlay.bars[0], "tiler-bar.bmp");
        // The same bar in the terminal look, and the icon at the sizes it is used at.
        let bars = overlay.shown_bars.clone();
        overlay.set_theme(Theme::new(crate::theme::Look::Terminal, ink::ACCENT, true, true), 12, true);
        overlay.set_bars(bars);
        SHARED.with_borrow_mut(|s| s.hover = Some((overlay.bars[0] as isize, 2)));
        unsafe { SetWindowPos(overlay.bars[0], HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
        overlay.show_toast(rows.iter().map(|(l, r)| (l.to_lowercase(), r.to_lowercase())).collect(), Rect::new(0, 0, 1200, 800), 1.0);
        overlay.animate(false);
        pump();
        unsafe { (DwmFlush(), DwmFlush()) };
        std::thread::sleep(std::time::Duration::from_millis(300));
        screenshot(Rect::new(190, 190, 838, 240), "tiler-bar-terminal.bmp");
        snapshot(overlay.bars[0], "tiler-bar-terminal-own.bmp");
        snapshot(overlay.toast, "tiler-toast.bmp");
        if let Some(mut sheet) = Canvas::new(240, 150) {
            sheet.rounded(RECT { left: 0, top: 0, right: 120, bottom: 150 }, 0, 0, 0, OPAQUE | 0x2B2B2B);
            sheet.rounded(RECT { left: 120, top: 0, right: 240, bottom: 150 }, 0, 0, 0, OPAQUE | 0xE8E8E8);
            for x in [0, 120] {
                for (size, at) in [(16, (8, 8)), (32, (32, 8)), (64, (8, 60))] {
                    unsafe { DrawIconEx(sheet.dc, x + at.0, at.1, logo(size, if x == 0 { ink::accent() } else { ink::on_light(ink::accent()) }), size, size, 0, null_mut(), DI_NORMAL) };
                }
            }
            save(&mut sheet, "tiler-logo.bmp");
        }
        // An outline that only moves or fades is not drawn again: it has to look right all the same.
        let card = |left, opacity| Frame { rect: Rect::offset_and_size(left, 560, 300, 160), color: 0x0064FF, width: 2, radius: 10, fill: 56, opacity };
        overlay.set_frames(vec![card(200, 255), card(900, 255), card(560, 255)], 1.0);
        overlay.set_frames(vec![card(240, 255), card(900, 90), card(560, 255)], 1.0);
        pump();
        unsafe { (DwmFlush(), DwmFlush()) };
        std::thread::sleep(std::time::Duration::from_millis(300));
        screenshot(Rect::new(190, 550, 1210, 730), "tiler-outline-steps.bmp");
        snapshot(overlay.toast, "tiler-toast.bmp");

        // A click on the middle tab is reported with that tab's node.
        unsafe { SendMessageW(overlay.bars[0], WM_MBUTTONUP, 0, 300) };
        assert!(matches!(take_ui_events().as_slice(), [UiEvent::Bar { panel: 7, tab: Some(2), button: Button::Middle }]));
        // Tabs are 200px wide here. A tab that is dragged goes along the bar with the
        // cursor, the others making room; it reports the place it would be put down at, and none once
        // the cursor has left the bar: from there on the application has it.
        let bar = SHARED.with_borrow(|s| s.bars[&(overlay.bars[0] as isize)].clone());
        assert_eq!((Some(0), Some(2), None), (hit(&bar, 100), hit(&bar, 410), hit(&bar, 600)));
        let mut before = POINT { x: 0, y: 0 };
        unsafe {
            // A drag is told from a click by how far the real cursor went: move it, and put it back.
            GetCursorPos(&mut before);
            SendMessageW(overlay.bars[0], WM_LBUTTONDOWN, 0, 500);
            SetCursorPos(before.x + 40, before.y + 40);
            // Where the real cursor happens to be over the bar, that is a move of its own: it is
            // not one of those this is about.
            pump();
            take_ui_events();
            SendMessageW(overlay.bars[0], WM_MOUSEMOVE, 0, 350);
        }
        overlay.wake();
        overlay.animate(false);
        pump();
        snapshot(overlay.bars[0], "tiler-bar-drag.bmp");
        // 150px to the left of where it was, which is past the middle of its neighbour.
        assert_eq!([Some(0.0), Some(400.0), Some(250.0)], [1, 2, 3].map(|node| SHARED.with_borrow(|s| s.lefts.get(&node).copied())));
        unsafe {
            SendMessageW(overlay.bars[0], WM_MOUSEMOVE, 0, 100);
            SendMessageW(overlay.bars[0], WM_MOUSEMOVE, 0, (300 << 16 | 100) as LPARAM);
            SendMessageW(overlay.bars[0], WM_LBUTTONUP, 0, (300 << 16 | 100) as LPARAM);
            SetCursorPos(before.x, before.y);
        }
        let events = take_ui_events();
        let expected = [
            UiEvent::BarDragging { panel: 7, tab: Some(3), to: Some(1) },
            UiEvent::BarDragging { panel: 7, tab: Some(3), to: Some(0) },
            UiEvent::BarDragging { panel: 7, tab: Some(3), to: None },
            UiEvent::BarDropped { panel: 7, tab: Some(3), to: None },
        ];
        assert_eq!(format!("{expected:?}"), format!("{events:?}"));
        // Put down, every tab goes back to its place.
        overlay.wake();
        overlay.animate(false);
        assert_eq!([Some(0.0), Some(200.0), Some(400.0)], [1, 2, 3].map(|node| SHARED.with_borrow(|s| s.lefts.get(&node).copied())));

        // The places of four tabs while the last is carried to the front, and the first to the third place.
        assert_eq!([1, 2, 3, 0], [0, 1, 2, 3].map(|i| place_of(i, Some((3, 0)))));
        assert_eq!([2, 0, 1, 3], [0, 1, 2, 3].map(|i| place_of(i, Some((0, 2)))));
        overlay.reset();

        use super::super::config::{EV_CLEAR, EV_CLOSE, EV_LISTS, EV_NAV, EV_ON, EV_PICK, EV_PRIMARY, EV_SEARCH, EXCLUSIONS, KEYS};
        let mut config = ConfigWindow::open(&Settings::default(), 1.0);
        for page in 0..7 {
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
        unsafe { SetWindowTextW(GetDlgItem(config.hwnd, 1), wide("swap").as_ptr()) };
        config.on_event(EV_SEARCH, 0);
        // The four of them, under their heading.
        assert_eq!(5, config.row_count());
        let ConfigOutcome::Saved { settings, close: false } = config.on_event(EV_CLEAR, 1) else { panic!("not applied") };
        assert_eq!(1, settings.keybindings.iter().filter(|(_, b)| b.is_none()).count());
        // The eyedropper covers the screen until it is used or, as here with a right click, called off.
        config.on_event(EV_NAV, EXCLUSIONS as u32);
        assert!(matches!(config.on_event(EV_PICK, 0), ConfigOutcome::Nothing));
        let picker = unsafe { FindWindowW(wide("TilerPicker").as_ptr(), null()) };
        assert!(!picker.is_null());
        unsafe { SendMessageW(picker, WM_RBUTTONUP, 0, 0) };
        assert_eq!(0, unsafe { IsWindow(picker) });
        // Back with a window (the desktop will do), its window class goes onto that list, once.
        let desktop = unsafe { GetShellWindow() } as isize;
        config.picked(1, desktop);
        config.picked(1, desktop);
        let ConfigOutcome::Saved { settings, close: false } = config.on_event(EV_LISTS, 0) else { panic!("not applied") };
        assert_eq!(1, settings.class_ignore_list.iter().filter(|class| **class == window::class_name(desktop)).count());
        // The icon is drawn in the accent colour: when that changes, the window shows another one.
        let shown = |hwnd| unsafe { SendMessageW(hwnd, WM_GETICON, ICON_BIG as WPARAM, 0) };
        let before = shown(config.hwnd);
        ink::set_accent(0x30C060);
        super::super::refresh_icon();
        assert!(shown(config.hwnd) != 0 && shown(config.hwnd) != before);
        ink::set_accent(ink::ACCENT);
        super::super::refresh_icon();
        // Nothing left to save when closing.
        assert!(matches!(config.on_event(EV_CLOSE, 0), ConfigOutcome::Close));
        drop(config);
        pump();
    }
}
