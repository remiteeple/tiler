//! Drawing, the same on every system: a canvas of pixels (tiny-skia) with the few shapes tiler is made
//! of, text in the system's fonts (cosmic-text finds them, shapes, falls back across scripts and emoji,
//! and rasterises) and pictures. The platform module only shows what is painted here: it turns a
//! finished canvas into what its system takes, and a program's icon into a picture.

pub mod overlay;
pub mod settings;
#[cfg(test)]
mod media;

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};

use cosmic_text::{Attrs, Buffer, Ellipsize, EllipsizeHeightLimit, Family, FontSystem, Hinting, LayoutRun, Metrics, Shaping, SwashCache, SwashContent, SwashImage, Weight, Wrap};
pub use tiny_skia::Pixmap;
use tiny_skia::{PixmapPaint, Transform};

use crate::geom::Rect;

/// The alpha of a colour that hides what is under it, to go with one in 0xRRGGBB.
pub const OPAQUE: u32 = 0xFF00_0000;

/// A font: a family by name (one a theme names, or the system's, see `platform::window::font_family`),
/// its size in pixels and whether it is bold. A family that is not installed falls back to one that is.
#[derive(Clone, Debug, PartialEq)]
pub struct Font {
    pub family: String,
    pub size: f32,
    pub bold: bool,
}

/// Where text goes along its rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// What text does with its rectangle: one line centred top to bottom and cut off at the edges, with
/// an ellipsis at its end or (for paths) in its middle where it does not fit; or lines broken
/// between words from the top down.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fit {
    Clip,
    End,
    Middle,
    Wrap,
}

#[derive(PartialEq, Eq, Hash)]
struct MeasureKey {
    family: String,
    size_bits: u32,
    bold: bool,
    text: String,
}

#[derive(PartialEq, Eq, Hash)]
struct LayoutKey {
    family: String,
    size_bits: u32,
    bold: bool,
    fit: Fit,
    width: i32,
    line_height: i32,
    text: String,
}

/// The fonts of the system and the glyphs/layouts cached so far: one of each per process, made on first use.
struct Fonts {
    system: FontSystem,
    glyphs: SwashCache,
    measured: HashMap<MeasureKey, i32>,
    layouts: HashMap<LayoutKey, Buffer>,
}

static FONTS: OnceLock<Mutex<Fonts>> = OnceLock::new();

fn fonts() -> MutexGuard<'static, Fonts> {
    let fonts = FONTS.get_or_init(|| Mutex::new(Fonts {
        system: FontSystem::new(),
        glyphs: SwashCache::new(),
        measured: HashMap::new(),
        layouts: HashMap::new(),
    }));
    // A paint that panicked leaves nothing half done that matters here.
    fonts.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `s` laid out in `font` with lines `line_height` apart: one line (cut to `width` as `fit` says), or
/// broken to `width`. Advances are whole pixels and outlines are hinted, which keeps small text crisp.
fn lay_out(system: &mut FontSystem, font: &Font, s: &str, width: Option<f32>, fit: Fit, line_height: f32) -> Buffer {
    let mut buffer = Buffer::new_empty(Metrics::new(font.size, line_height.max(1.0)));
    buffer.set_hinting(Hinting::Enabled);
    buffer.set_wrap(if fit == Fit::Wrap { Wrap::Word } else { Wrap::None });
    buffer.set_size(width.filter(|_| fit == Fit::Wrap), None);
    let family = match font.family.as_str() {
        "sans-serif" => Family::SansSerif,
        "serif" => Family::Serif,
        "monospace" => Family::Monospace,
        name => Family::Name(name),
    };
    let attrs = Attrs::new().family(family).weight(if font.bold { Weight::BOLD } else { Weight::NORMAL });
    // Left to right, whatever the script, as the system's own controls lay out a single line.
    buffer.set_text(s, &attrs, Shaping::Advanced, Some(cosmic_text::Align::Left));
    buffer.shape_until_scroll(system, false);
    let ellipsis = match fit {
        Fit::End => Some(Ellipsize::End(EllipsizeHeightLimit::Lines(1))),
        Fit::Middle => Some(Ellipsize::Middle(EllipsizeHeightLimit::Lines(1))),
        Fit::Wrap => None,
        Fit::Clip => return buffer,
    };
    // Whether a line fits is a matter of where its glyphs end up, on whole pixels, not of the widths
    // the shaper adds up and cuts and breaks lines by. The two drift apart with every glyph: a long
    // monospaced path reaches whole characters past what the shaper counts. Each time a line still
    // reaches past its room, the shaper gets that much less than it counted, until all of it shows.
    let Some(width) = width else { return buffer };
    let widest = |buffer: &Buffer, by: fn(&LayoutRun) -> f32| buffer.layout_runs().map(|run| by(&run)).fold(0.0, f32::max);
    if let Some(ellipsis) = ellipsis.filter(|_| widest(&buffer, reach) > width) {
        buffer.set_ellipsize(ellipsis);
        buffer.set_size(Some(width), None);
        buffer.shape_until_scroll(system, false);
    }
    for _ in 0..4 {
        let over = widest(&buffer, reach) - width;
        if over <= 0.0 {
            break;
        }
        buffer.set_size(Some((widest(&buffer, |run| run.line_w) - over.ceil()).max(1.0)), None);
        buffer.shape_until_scroll(system, false);
    }
    buffer
}

/// How far a line reaches as it is drawn: its glyphs are put on whole pixels, which can take it a
/// little past the width the shaper adds up, or short of it.
fn reach(run: &LayoutRun) -> f32 {
    run.glyphs.iter().map(|glyph| glyph.x + glyph.w).fold(0.0, f32::max)
}

/// Where a line of text starts in `r`, as `align` puts it.
fn line_start(r: Rect, run: &LayoutRun, align: Align) -> i32 {
    let room = r.width() as f32 - reach(run);
    r.left + match align {
        Align::Left => 0,
        Align::Center => (room / 2.0).floor() as i32,
        Align::Right => room.floor() as i32,
    }
}

/// How wide `s` is in `font`, in whole pixels: as wide as it is drawn.
pub fn measure(font: &Font, s: &str) -> i32 {
    if s.is_empty() {
        return 0;
    }
    let mut fonts = fonts();
    let key = MeasureKey { family: font.family.clone(), size_bits: font.size.to_bits(), bold: font.bold, text: s.to_string() };
    if let Some(&width) = fonts.measured.get(&key) {
        return width;
    }
    let buffer = lay_out(&mut fonts.system, font, s, None, Fit::Clip, font.size);
    let width = buffer.layout_runs().map(|run| reach(&run)).fold(0.0, f32::max).ceil() as i32;
    if fonts.measured.len() >= 1024 {
        fonts.measured.clear();
    }
    fonts.measured.insert(key, width);
    width
}

/// How many lines `s` takes broken to `width`, and how far apart they are, as `Canvas::text` draws them.
#[cfg(test)]
pub(crate) fn wrapped(font: &Font, s: &str, width: i32) -> (usize, i32) {
    let mut fonts = fonts();
    let mut buffer = lay_out(&mut fonts.system, font, s, Some(width as f32), Fit::Wrap, font.size);
    let natural = buffer.line_layout(&mut fonts.system, 0).and_then(|lines| lines.first()).map_or(font.size, |line| line.max_ascent + line.max_descent);
    (buffer.layout_runs().count(), natural.ceil() as i32)
}

/// Draws a straight-alpha colour (0xAARRGGBB) with an already-scaled `alpha` (0..=255) over a premultiplied RGBA pixel.
#[inline(always)]
fn over_alpha(pixel: &mut [u8], rgb: u32, alpha: u32) {
    if alpha == 0 {
        return;
    }
    let inv = 255 - alpha;
    pixel[0] = (((rgb >> 16 & 0xFF) * alpha + pixel[0] as u32 * inv) / 255) as u8;
    pixel[1] = (((rgb >> 8 & 0xFF) * alpha + pixel[1] as u32 * inv) / 255) as u8;
    pixel[2] = (((rgb & 0xFF) * alpha + pixel[2] as u32 * inv) / 255) as u8;
    pixel[3] = (alpha + pixel[3] as u32 * inv / 255) as u8;
}

/// Draws a straight-alpha colour (0xAARRGGBB), thinned by `coverage`, over a premultiplied RGBA pixel.
#[inline(always)]
fn over(pixel: &mut [u8], argb: u32, coverage: f32) {
    let alpha = ((argb >> 24) as f32 * coverage + 0.5) as u32;
    over_alpha(pixel, argb, alpha);
}

/// How much of the pixel at (x, y) a rounded rectangle of the given size at the origin covers, 0 to 1.
fn coverage(x: f32, y: f32, width: f32, height: f32, radius: f32) -> f32 {
    let (dx, dy) = ((x + 0.5 - width / 2.0).abs() - (width / 2.0 - radius), (y + 0.5 - height / 2.0).abs() - (height / 2.0 - radius));
    let outside = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius;
    (0.5 - outside).clamp(0.0, 1.0)
}

/// How much of a pixel a glyph covers, by the 0 to 255 it is rasterised with: lifted by a gamma, as
/// the system lifts its own text, which drawn as it is looks thinner than the text beside it.
static COVERAGE: LazyLock<[f32; 256]> = LazyLock::new(|| std::array::from_fn(|i| (i as f32 / 255.0).powf(0.7)));

/// A picture being painted: premultiplied RGBA, top row first.
pub struct Canvas {
    pixmap: Pixmap,
}

impl Canvas {
    /// A transparent canvas; `None` for an empty size.
    pub fn new(width: i32, height: i32) -> Option<Canvas> {
        if width <= 0 || height <= 0 {
            return None;
        }
        Pixmap::new(width as u32, height as u32).map(|pixmap| Canvas { pixmap })
    }

    pub fn width(&self) -> i32 {
        self.pixmap.width() as i32
    }

    pub fn height(&self) -> i32 {
        self.pixmap.height() as i32
    }

    pub fn pixmap(&self) -> &Pixmap {
        &self.pixmap
    }

    pub fn pixmap_mut(&mut self) -> &mut Pixmap {
        &mut self.pixmap
    }

    /// What of `r` is on the canvas.
    fn clip(&self, r: Rect) -> Rect {
        Rect::new(r.left.max(0), r.top.max(0), r.right.min(self.width()), r.bottom.min(self.height()))
    }

    /// A rounded rectangle: a ring `border` wide in `ring` and the inside in `fill` (0xAARRGGBB; 0
    /// draws nothing). Each is drawn only where it covers, so a translucent inside never shows the ring.
    pub fn rounded(&mut self, r: Rect, radius: i32, border: i32, ring: u32, fill: u32) {
        if ring >> 24 == 0 && fill >> 24 == 0 {
            return;
        }
        let (width, clipped) = (self.width(), self.clip(r));
        let (left, right) = (clipped.left, clipped.right);
        if left >= right {
            return;
        }
        let (w, h, b) = (r.width() as f32, r.height() as f32, border as f32);
        // Only pixels this close to an edge need the distance maths.
        let band = radius.max(border) + 1;
        // How much of the pixel at (x, y) the ring and the inside cover.
        let cover = |x: i32, y: i32| {
            let (fx, fy) = ((x - r.left) as f32, (y - r.top) as f32);
            let outer = coverage(fx, fy, w, h, radius as f32);
            let inner = if border > 0 { coverage(fx - b, fy - b, w - 2.0 * b, h - 2.0 * b, (radius - border).max(0) as f32) } else { outer };
            (outer - inner, inner)
        };
        let solid = [(fill >> 16) as u8, (fill >> 8) as u8, fill as u8, 0xFF];
        let solid_ring = [(ring >> 16) as u8, (ring >> 8) as u8, ring as u8, 0xFF];
        let pixels = self.pixmap.data_mut();
        for y in clipped.top..clipped.bottom {
            let row = &mut pixels[(y * width * 4) as usize..][..(width * 4) as usize];
            // Between the corners a row is the same all along: one answer for the run, whether it lies
            // in the ring (near the top or bottom edge) or in the inside.
            let run_from = (r.left + band).clamp(left, right);
            let run_to = (r.right - band).clamp(run_from, right);
            let (ring_part, fill_part) = if y - r.top < band || r.bottom - y <= band { cover(r.left + band, y) } else { (0.0, 1.0) };
            let ring_a = ((ring >> 24) as f32 * ring_part + 0.5) as u32;
            let fill_a = ((fill >> 24) as f32 * fill_part + 0.5) as u32;
            if ring_a != 0 || fill_a != 0 {
                let run = row[(run_from * 4) as usize..(run_to * 4) as usize].as_chunks_mut::<4>().0.iter_mut();
                if ring_a == 0 && fill_a == 255 {
                    run.for_each(|pixel| *pixel = solid);
                } else if fill_a == 0 && ring_a == 255 {
                    run.for_each(|pixel| *pixel = solid_ring);
                } else {
                    for pixel in run {
                        over_alpha(pixel, ring, ring_a);
                        over_alpha(pixel, fill, fill_a);
                    }
                }
            }
            for x in (left..run_from).chain(run_to..right) {
                let (ring_part, fill_part) = cover(x, y);
                let pixel = &mut row[(x * 4) as usize..][..4];
                over(pixel, ring, ring_part);
                over(pixel, fill, fill_part);
            }
        }
    }

    /// Text in one colour (0xAARRGGBB) in `r`, placed as `align` and `fit` say; nothing of it outside `r`.
    /// Glyphs that come in colours of their own (emoji) keep them, thinned by the alpha of `argb`.
    pub fn text(&mut self, font: &Font, s: &str, r: Rect, argb: u32, align: Align, fit: Fit) {
        let clip = self.clip(r);
        if s.is_empty() || argb >> 24 == 0 || clip.left >= clip.right || clip.top >= clip.bottom || r.width() <= 0 {
            return;
        }
        let mut fonts = fonts();
        let Fonts { system, glyphs, layouts, .. } = &mut *fonts;
        // One line is centred top to bottom in a line as high as the rectangle; lines that wrap are as
        // far apart as the font has them, which the first layout tells.
        let key = LayoutKey {
            family: font.family.clone(),
            size_bits: font.size.to_bits(),
            bold: font.bold,
            fit,
            width: if fit == Fit::Clip { 0 } else { r.width() },
            line_height: if fit == Fit::Wrap { 0 } else { r.height() },
            text: s.to_string(),
        };
        if !layouts.contains_key(&key) && layouts.len() >= 512 {
            layouts.clear();
        }
        let buffer = layouts.entry(key).or_insert_with(|| {
            let mut buffer = lay_out(system, font, s, Some(r.width() as f32), fit, r.height() as f32);
            if fit == Fit::Wrap {
                let natural = buffer.line_layout(system, 0).and_then(|lines| lines.first()).map_or(font.size, |line| line.max_ascent + line.max_descent);
                buffer.set_metrics(Metrics::new(font.size, natural.ceil().max(1.0)));
                buffer.shape_until_scroll(system, false);
            }
            buffer
        });
        for run in buffer.layout_runs() {
            let left = line_start(r, &run, align);
            // On a whole pixel, so that a line of text is as sharp as it can be.
            let baseline = r.top + run.line_y.round() as i32;
            for glyph in run.glyphs {
                let physical = glyph.physical((left as f32, baseline as f32), 1.0);
                if let Some(image) = glyphs.get_image(system, physical.cache_key) {
                    self.glyph(image, physical.x + image.placement.left, physical.y - image.placement.top, clip, argb);
                }
            }
        }
    }

    /// A glyph with its top left corner at (x, y), only within `clip`.
    fn glyph(&mut self, image: &SwashImage, x: i32, y: i32, clip: Rect, argb: u32) {
        let (w, h, width, coverage) = (image.placement.width as i32, image.placement.height as i32, self.width(), &*COVERAGE);
        let pixels = self.pixmap.data_mut();
        for gy in (clip.top - y).max(0)..h.min(clip.bottom - y) {
            for gx in (clip.left - x).max(0)..w.min(clip.right - x) {
                let from = (gy * w + gx) as usize;
                match image.content {
                    SwashContent::Mask => {
                        let mask = image.data[from];
                        if mask != 0 {
                            let at = (((y + gy) * width + x + gx) * 4) as usize;
                            over(&mut pixels[at..at + 4], argb, coverage[mask as usize]);
                        }
                    }
                    SwashContent::Color => {
                        let a = image.data[from * 4 + 3] as u32;
                        if a != 0 {
                            let [r, g, b] = [0, 1, 2].map(|i| image.data[from * 4 + i] as u32);
                            let at = (((y + gy) * width + x + gx) * 4) as usize;
                            over(&mut pixels[at..at + 4], a << 24 | r << 16 | g << 8 | b, (argb >> 24) as f32 / 255.0);
                        }
                    }
                    SwashContent::SubpixelMask => {} // asked for as a mask: never made
                }
            }
        }
    }

    /// A picture `size` pixels square at (x, y), `alpha` (0 to 255) strong: each of its pixels here is
    /// the average of the pixels of `image` under it, so that shrunk, no row or column of it goes missing.
    pub fn image(&mut self, image: &Pixmap, x: i32, y: i32, size: i32, alpha: u32) {
        if size <= 0 || alpha == 0 {
            return;
        }
        let paint = PixmapPaint { opacity: alpha.min(255) as f32 / 255.0, ..PixmapPaint::default() };
        // 1:1 fast path: avoid allocating a temporary Canvas and running the O(N^2) box filter.
        if image.width() as i32 == size && image.height() as i32 == size {
            self.pixmap.draw_pixmap(x, y, image.as_ref(), &paint, Transform::identity(), None);
            return;
        }
        let Some(mut scaled) = Canvas::new(size, size) else { return };
        let (own, from) = (image.width() as i32, image.data());
        let step = own as f32 / size as f32;
        for (ty, tx) in (0..size).flat_map(|ty| (0..size).map(move |tx| (ty, tx))) {
            // The pixels of the picture under this one, each by how much of it they cover.
            let (left, top) = (tx as f32 * step, ty as f32 * step);
            let mut sum = [0.0f32; 4];
            for sy in top as i32..((top + step).ceil() as i32).min(image.height() as i32) {
                let along = (top + step).min(sy as f32 + 1.0) - top.max(sy as f32);
                for sx in left as i32..((left + step).ceil() as i32).min(own) {
                    let share = along * ((left + step).min(sx as f32 + 1.0) - left.max(sx as f32));
                    for (channel, value) in sum.iter_mut().zip(&from[((sy * own + sx) * 4) as usize..][..4]) {
                        *channel += share * *value as f32;
                    }
                }
            }
            let at = ((ty * size + tx) * 4) as usize;
            for (to, channel) in scaled.pixmap.data_mut()[at..at + 4].iter_mut().zip(sum) {
                *to = (channel / (step * step) + 0.5).min(255.0) as u8;
            }
        }
        self.pixmap.draw_pixmap(x, y, scaled.pixmap.as_ref(), &paint, Transform::identity(), None);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Writes a canvas to the temp directory as a .bmp, for a human to look at; what it holds is opaque.
    pub(crate) fn save(canvas: &Canvas, name: &str) {
        let (width, height) = (canvas.width(), canvas.height());
        let pixels: Vec<u8> = canvas.pixmap().data().as_chunks::<4>().0.iter().flat_map(|&[red, green, blue, _]| [blue, green, red, 0xFF]).collect();
        let mut file = b"BM".to_vec();
        file.extend((54 + pixels.len() as u32).to_le_bytes());
        file.extend([0u8; 4]);
        file.extend(54u32.to_le_bytes());
        // A BITMAPINFOHEADER: 40 bytes, a negative height for the top row first, 32 bits a pixel.
        for value in [40, width, -height] {
            file.extend(value.to_le_bytes());
        }
        file.extend(1u16.to_le_bytes());
        file.extend(32u16.to_le_bytes());
        file.extend([0u8; 24]);
        file.extend(pixels);
        std::fs::write(std::env::temp_dir().join(name), file).unwrap();
    }

    fn font() -> Font {
        Font { family: crate::platform::window::font_family(false).into(), size: 13.0, bold: false }
    }

    /// Empty text is neither drawn nor measured, and an empty rectangle takes none.
    #[test]
    fn empty_text_draws_nothing() {
        let mut canvas = Canvas::new(64, 18).unwrap();
        canvas.text(&font(), "", Rect::new(0, 0, 64, 18), OPAQUE | 0xFFFFFF, Align::Left, Fit::End);
        canvas.text(&font(), "text", Rect::new(10, 0, 10, 18), OPAQUE | 0xFFFFFF, Align::Left, Fit::End);
        assert_eq!(0, measure(&font(), ""));
        assert!(canvas.pixmap().data().iter().all(|&byte| byte == 0));
    }

    /// Text that does not fit ends in an ellipsis within its width (or, a path, has one in its middle);
    /// text that fits is as wide as `measure` says, and drawn so: just as wide, nothing cut off.
    #[test]
    fn text_keeps_within_its_width() {
        let long = "A window title far too long to fit in its place - Some Program";
        let widest = |fit: Fit, width: f32| lay_out(&mut fonts().system, &font(), long, Some(width), fit, 18.0).layout_runs().map(|run| reach(&run)).fold(0.0, f32::max);
        // Narrower than the ellipsis, the rectangle cuts that off as it does anything.
        for width in [measure(&font(), "\u{2026}") as f32, 40.0, 120.0, 200.0] {
            assert!(widest(Fit::End, width) <= width && widest(Fit::Middle, width) <= width, "{width}");
        }
        let width = measure(&font(), long);
        assert!(width > 200 && widest(Fit::End, width as f32) == widest(Fit::Clip, 1000.0), "{width}");
        let drawn = |room: i32| {
            let mut canvas = Canvas::new(width + 40, 18).unwrap();
            canvas.text(&font(), long, Rect::new(0, 0, room, 18), OPAQUE, Align::Left, Fit::End);
            canvas.pixmap().data().to_vec()
        };
        assert!(drawn(width) == drawn(width + 40) && drawn(width - 8) != drawn(width));
    }

    /// Pictures and text that reach past the canvas are drawn where they are on it, and only there.
    #[test]
    fn nothing_is_drawn_off_the_canvas() {
        let mut image = Pixmap::new(32, 32).unwrap();
        image.fill(tiny_skia::Color::WHITE);
        let mut canvas = Canvas::new(20, 20).unwrap();
        for (x, y) in [(-10, -10), (10, 10), (-40, 0), (30, 30)] {
            canvas.image(&image, x, y, 16, 255);
            canvas.text(&font(), "Wide text", Rect::new(x, y, x + 200, y + 18), OPAQUE | 0xFFFFFF, Align::Center, Fit::Clip);
        }
        let alpha = |x: usize, y: usize| canvas.pixmap().data()[(y * 20 + x) * 4 + 3];
        assert_eq!((255, 255, 0), (alpha(0, 0), alpha(19, 19), alpha(19, 0)));
    }

    /// The symbols the settings window shows (arrows, the cross) are drawn from a font that has them,
    /// whatever the theme's font: here one that has none of them, where it is installed.
    #[test]
    fn symbols_fall_back_to_a_font_that_has_them() {
        let font = Font { family: "Bahnschrift".into(), ..font() };
        let buffer = lay_out(&mut fonts().system, &font, "\u{2191}\u{2193}\u{2190}\u{2192}\u{2039}\u{203A}\u{00D7}", None, Fit::Clip, 18.0);
        let glyphs: Vec<u16> = buffer.layout_runs().flat_map(|run| run.glyphs.iter().map(|glyph| glyph.glyph_id)).collect();
        assert!(glyphs.len() == 7 && !glyphs.contains(&0), "{glyphs:?}");
    }

    /// A path too long for its place, right-aligned with an ellipsis in its middle as the settings window
    /// shows the file of a layout, starts within its rectangle; and one that fits is whole. Monospaced
    /// too, where each glyph on a whole pixel takes a line further past the width the shaper counts.
    #[test]
    fn a_path_starts_within_its_place() {
        let path = "C:\\Users\\someone\\AppData\\Roaming\\tiler\\layouts\\Main window and column.xml";
        for (mono, scale) in [false, true].into_iter().flat_map(|mono| [1.0, 1.25, 1.5].map(|scale| (mono, scale))) {
            let font = Font { family: crate::platform::window::font_family(mono).into(), size: (13.0f64 * scale).round() as f32, bold: false };
            for width in (24..=700).step_by(7) {
                let r = Rect::new(100, 0, 100 + width, 28);
                let buffer = lay_out(&mut fonts().system, &font, path, Some(width as f32), Fit::Middle, 28.0);
                let runs: Vec<LayoutRun> = buffer.layout_runs().collect();
                let whole = runs.iter().all(|run| run.glyphs.len() == path.chars().count());
                assert!(runs.len() == 1 && line_start(r, &runs[0], Align::Right) >= r.left, "{} x{scale}, {width} wide", font.family);
                assert_eq!(whole, measure(&font, path) <= width, "{} x{scale}, {width} wide", font.family);
            }
        }
    }

    /// A ring is drawn under a translucent inside nowhere: where the inside is, so is only the inside.
    #[test]
    fn a_translucent_inside_does_not_show_the_ring() {
        let mut canvas = Canvas::new(40, 40).unwrap();
        canvas.rounded(Rect::new(0, 0, 40, 40), 8, 2, OPAQUE | 0xFF0000, 0x40 << 24 | 0x0000FF);
        assert_eq!([0, 0, 0x40, 0x40], canvas.pixmap().data()[(20 * 40 + 20) * 4..][..4]);
        assert_eq!([0xFF, 0, 0, 0xFF], canvas.pixmap().data()[(20 * 40) * 4..][..4]);
    }
}
