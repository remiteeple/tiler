//! What the overlay paints: the pop-up, outlines and drop cards, and the application's icon.

use super::{measure, Align, Canvas, Fit, Font, OPAQUE};
use crate::geom::Rect;
use crate::platform::window;
use crate::theme::{ink, Theme};
use crate::ui::{Frame, ToastRow};

/// The font of the pop-up and the settings window, where the theme names none the system's (the
/// monospaced one in the terminal look).
pub fn text_font(theme: Option<&Theme>, size: i32, bold: bool) -> Font {
    let family = theme.map_or(window::font_family(true).into(), |theme| theme.text_font.clone().unwrap_or_else(|| window::font_family(theme.mono).into()));
    Font { family, size: size as f32, bold }
}

/// The pop-up's measures, all from the size of its font: (padding, row height, gap between keys and text).
fn toast_metrics(font: i32) -> (i32, i32, i32) {
    (font + 4, font + 10, font + 2)
}

/// The pop-up's font size, border and corner radius in pixels at this scale, the last two scaled
/// as an outline's are.
fn toast_scaled(theme: &Theme, scale: f64) -> (i32, i32, i32) {
    let (.., radius, border) = theme.hint();
    ((14.0 * scale) as i32, (border as f64 * scale) as i32, (radius as f64 * scale) as i32)
}

/// How far below the padding the rows under the headline start: a little apart from it, or at the
/// top where it has no text (the command list without the prompt).
fn body_top(rows: &[ToastRow], row: i32) -> i32 {
    if rows.first().is_some_and(|(_, text)| !text.is_empty()) { row + row / 3 } else { 0 }
}

/// More rows than this under the headline go into two columns side by side, which keeps the pop-up
/// well under half the height of a display.
const MOST_ROWS: usize = 12;

/// The rows under the headline in columns: one, or two (the first the longer) where there are many
/// and `two_columns` is allowed.
fn columns(rows: &[ToastRow], two_columns: bool) -> Vec<&[ToastRow]> {
    let body = rows.get(1..).unwrap_or_default();
    if !two_columns || body.len() <= MOST_ROWS {
        return vec![body];
    }
    let (first, second) = body.split_at(body.len().div_ceil(2));
    vec![first, second]
}

/// Where the columns of rows go across the pop-up: each one's keys and labels as wide as the widest
/// of them, from `pad` on, two gaps apart. (Left edge, width of the keys, width of the labels.)
fn column_places(regular: &Font, rows: &[ToastRow], pad: i32, gap: i32, two_columns: bool) -> Vec<(i32, i32, i32)> {
    let mut left = pad;
    let widest = |column: &[ToastRow], part: fn(&ToastRow) -> &String| column.iter().map(|r| measure(regular, part(r))).max().unwrap_or(0);
    columns(rows, two_columns)
        .into_iter()
        .map(|column| {
            let (keys, labels) = (widest(column, |r| &r.0), widest(column, |r| &r.1));
            let place = (left, keys, labels);
            left += keys + if keys > 0 { gap } else { 0 } + labels + 2 * gap;
            place
        })
        .collect()
}

fn measure_toast(theme: &Theme, rows: &[ToastRow], scale: f64, two_columns: bool) -> (i32, i32) {
    let (size, border, _) = toast_scaled(theme, scale);
    let (pad, row, gap) = toast_metrics(size);
    let regular = text_font(Some(theme), size, false);
    let headline = rows.first().map_or(0, |(_, text)| measure(&text_font(Some(theme), size, true), text));
    let across = column_places(&regular, rows, pad, gap, two_columns).last().map_or(0, |&(left, keys, labels)| left - pad + keys + if keys > 0 { gap } else { 0 } + labels);
    let down = columns(rows, two_columns).iter().map(|column| column.len()).max().unwrap_or(0) as i32;
    let tall = if down > 0 { body_top(rows, row) + row * down } else { row };
    (headline.max(across) + 2 * (pad + border), tall + 2 * (pad + border))
}

/// How large the pop-up is with these rows at this scale, its border included.
#[allow(dead_code)]
pub fn toast_size(theme: &Theme, rows: &[ToastRow], scale: f64) -> (i32, i32) {
    toast_size_in(theme, rows, scale, None)
}

/// Like `toast_size`, collapsing two columns to one and clamping to `max_width` on narrow/portrait displays.
pub fn toast_size_in(theme: &Theme, rows: &[ToastRow], scale: f64, max_width: Option<i32>) -> (i32, i32) {
    let two = measure_toast(theme, rows, scale, true);
    match max_width {
        Some(limit) if limit > 0 && two.0 > limit => {
            let one = measure_toast(theme, rows, scale, false);
            (one.0.min(limit), one.1)
        }
        _ => two,
    }
}

/// The pop-up in the theme's palette (or its own colours), inside its border: a line of
/// text, and under it what can be done, with the keys in one right-aligned column and what they do
/// in the next; in two such pairs of columns where there is much that can be done and room for both.
/// Outside its rounded corners the canvas stays clear.
pub fn paint_toast(canvas: &mut Canvas, theme: &Theme, rows: &[ToastRow], scale: f64) {
    let (background, foreground, edge, ..) = theme.hint();
    let (size, border, radius) = toast_scaled(theme, scale);
    let (right, bottom) = (canvas.width(), canvas.height());
    // The radius is the outer edge's; the inside follows it, the border's thickness in.
    canvas.rounded(Rect::new(0, 0, right, bottom), radius.min(right.min(bottom) / 2), border, OPAQUE | edge, OPAQUE | background);
    let (pad, row, gap) = toast_metrics(size);
    // The text keeps its padding from the inside of the border.
    let pad = pad + border;
    let (regular, bold) = (text_font(Some(theme), size, false), text_font(Some(theme), size, true));
    if let Some((_, headline)) = rows.first() {
        canvas.text(&bold, headline, Rect::new(pad, pad, right - pad, pad + row), OPAQUE | foreground, Align::Left, Fit::End);
    }
    let two_fits = measure_toast(theme, rows, scale, true).0 <= right;
    let cols = columns(rows, two_fits);
    let places = column_places(&regular, rows, pad, gap, two_fits);
    // Subtle hairline between the two command columns when both fit.
    if cols.len() == 2 && !cols[0].is_empty() {
        let line = (scale).round().max(1.0) as i32;
        let x = places[1].0 - gap - line / 2;
        let top = pad + body_top(rows, row) + (2.0 * scale) as i32;
        let col_bottom = pad + body_top(rows, row) + row * cols[0].len() as i32 - (2.0 * scale) as i32;
        if col_bottom > top {
            canvas.rounded(Rect::new(x, top, x + line, col_bottom), 0, 0, 0, 0x70 << 24 | theme.palette.border);
        }
    }
    for (n, (column, &(left, keys_column, _))) in cols.into_iter().zip(&places).enumerate() {
        // The last column has the rest of the width.
        let end = places.get(n + 1).map_or(right - pad, |next| next.0 - 2 * gap);
        for (i, (keys, label)) in column.iter().enumerate() {
            let top = pad + body_top(rows, row) + row * i as i32;
            let mut cell = Rect::new(left, top, end, top + row);
            if keys_column > 0 {
                canvas.text(&regular, keys, Rect { right: left + keys_column, ..cell }, OPAQUE | ink::readable(theme.palette.accent, background), Align::Right, Fit::Clip);
                cell.left += keys_column + gap;
            }
            canvas.text(&regular, label, cell, OPAQUE | theme.palette.muted, Align::Left, Fit::End);
        }
    }
}

/// The band along the edges of an outline that holds everything but the plain inside, and the four
/// strips that cover it (left, top, width, height within the outline).
pub fn strips(frame: &Frame, scale: f64) -> (i32, [(i32, i32, i32, i32); 4]) {
    let (width, height) = (frame.rect.width(), frame.rect.height());
    let (border, radius) = (((frame.width as f64 * scale) as i32).max(1), (frame.radius as f64 * scale) as i32);
    let band = (radius.max(border) + 1).min(width / 2).min(height / 2);
    (band, [(0, 0, width, band), (0, height - band, width, band), (0, band, band, height - 2 * band), (width - band, band, band, height - 2 * band)])
}

/// Paints an outline whole, its top left corner at (`left`, `top`): on screen each of its strips
/// and its inside shows a part of this.
pub fn paint_card(canvas: &mut Canvas, frame: &Frame, scale: f64, left: i32, top: i32) {
    let (border, radius) = (((frame.width as f64 * scale) as i32).max(1), (frame.radius as f64 * scale) as i32);
    canvas.rounded(Rect::offset_and_size(left, top, frame.rect.width(), frame.rect.height()), radius, border, OPAQUE | frame.color, (frame.fill as u32) << 24 | frame.color);
}

/// Where the icon of an outline goes: in its middle, 32 pixels before scaling, if it has room.
pub fn icon_rect(frame: &Frame, scale: f64) -> Option<Rect> {
    let (size, middle) = ((32.0 * scale).round() as i32, frame.rect.center());
    (frame.icon.is_some() && size < frame.rect.width() && size < frame.rect.height()).then(|| Rect::offset_and_size(middle.x - size / 2, middle.y - size / 2, size, size))
}

/// The icon of an outline as it goes in its middle (see `icon_rect`), at full strength.
pub fn paint_icon(frame: &Frame, scale: f64) -> Option<Canvas> {
    let r = icon_rect(frame, scale)?;
    let mut canvas = Canvas::new(r.width(), r.height())?;
    if let Some(icon) = frame.icon.and_then(|id| window::icon_image(id, true)) {
        canvas.image(&icon, 0, 0, r.height(), 255);
    }
    Some(canvas)
}

/// The application's icon: one rounded square in one colour, tiled in three by the gaps between its
/// tiles, and the gaps are a T. The tiles are rounded where they meet the gaps too, as windows are:
/// by two thirds of what the square itself is, which still shows at the size of the notification area.
pub fn logo(size: i32, color: u32) -> Option<Canvas> {
    let mut canvas = Canvas::new(size, size)?;
    for tile in logo_tiles(size, color) {
        canvas.pixmap_mut().draw_pixmap(0, 0, tile.pixmap().as_ref(), &tiny_skia::PixmapPaint::default(), tiny_skia::Transform::identity(), None);
    }
    Some(canvas)
}

/// Paused variant of the tray logo: outlined hollow tiles with soft translucent fill so paused
/// tiling is immediately distinguishable from active tiling even at 16×16 in the notification area.
pub fn logo_paused(size: i32, color: u32) -> Option<Canvas> {
    let units = |count: i32| count * size / 16;
    let gap = ((size / 8) & !1).max(2);
    let (top, left) = (units(5), (size - gap) / 2);
    let border = (size / 12).max(1);
    let mut canvas = Canvas::new(size, size)?;
    let ring = 0xCC << 24 | color;
    let fill = 0x2E << 24 | color;
    for r in [Rect::new(0, 0, size, top), Rect::new(0, top + gap, left, size), Rect::new(left + gap, top + gap, size, size)] {
        canvas.rounded(r, units(2).max(1), border, ring, fill);
    }
    Some(canvas)
}

/// The three tiles of the logo, the one along the top first, each alone on a canvas the size of the
/// whole: the home page of the settings window puts them together.
pub fn logo_tiles(size: i32, color: u32) -> Vec<Canvas> {
    let units = |count: i32| count * size / 16;
    // At any size the two gaps are as wide as each other, and the one down the middle is in the middle.
    let gap = ((size / 8) & !1).max(2);
    let (top, left) = (units(5), (size - gap) / 2);
    // Outside, the three have the corners of the square they make up: a pixel is as solid as the lesser of the two.
    let Some(mut square) = Canvas::new(size, size) else { return Vec::new() };
    square.rounded(Rect::new(0, 0, size, size), units(3), 0, 0, OPAQUE | color);
    let (red, green, blue) = ((color >> 16 & 0xFF) as u16, (color >> 8 & 0xFF) as u16, (color & 0xFF) as u16);
    let tile = |r: Rect| {
        let mut canvas = Canvas::new(size, size)?;
        canvas.rounded(r, units(2), 0, 0, OPAQUE | color);
        for (pixel, outer) in canvas.pixmap_mut().data_mut().as_chunks_mut::<4>().0.iter_mut().zip(square.pixmap().data().as_chunks::<4>().0) {
            let alpha = pixel[3].min(outer[3]) as u16;
            let part = |channel: u16| ((channel * alpha + 127) / 255) as u8;
            *pixel = [part(red), part(green), part(blue), alpha as u8];
        }
        Some(canvas)
    };
    [Rect::new(0, 0, size, top), Rect::new(0, top + gap, left, size), Rect::new(left + gap, top + gap, size, size)].into_iter().filter_map(tile).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::render::tests::save;
    use crate::geom::Point;
    use crate::grid::Grid;
    use crate::layout::Rules;
    use crate::settings::Settings;
    use crate::theme::Look;
    use crate::tree::{Orientation, WindowId};
    use crate::workspace::TilingWorkspace;
    use tiny_skia::{PixmapPaint, Transform};

    /// A style sheet that is nothing but a palette, in a font that has none of the symbols the settings
    /// window shows (arrows, the cross): they come from the fonts text falls back to.
    pub(crate) const PALETTE: &str = ":root {\n    --background: #1e2430;\n    --surface: #283040;\n    --hover: #2e3748;\n    --border: #3b4252;\n    --text: #eceff4;\n    --text-muted: #a3adc2;\n    --text-dim: #6b7487;\n    --accent: #88c0d0;\n    font-family: \"Bahnschrift\";\n}\n";

    /// Real windows, for their icons: one for each icon. None where there are none (or no windows).
    fn windows_with_icons(big: bool) -> Vec<WindowId> {
        let mut seen = std::collections::HashSet::new();
        window::top_level_windows().into_iter().filter(|&w| window::icon_image(w, big).is_some_and(|icon| seen.insert(icon.data().to_vec()))).collect()
    }

    /// A picture onto another, as it shows over it.
    fn copy(sheet: &mut Canvas, part: &Canvas, left: i32, top: i32) {
        sheet.pixmap_mut().draw_pixmap(left, top, part.pixmap().as_ref(), &PixmapPaint::default(), Transform::identity(), None);
    }

    /// The pop-up is as large as its rows need: the headline alone, or the keys and what they do.
    #[test]
    fn the_pop_up_fits_its_rows() {
        let theme = Theme::new(crate::theme::Look::Terminal, crate::theme::ink::ACCENT, true, false);
        let rows = |rows: &[(&str, &str)]| rows.iter().map(|&(keys, text)| (keys.to_string(), text.to_string())).collect::<Vec<_>>();
        let (pad, row, gap) = toast_metrics(14);
        // The padding is inside the border, a pixel thick in the theme as it comes.
        let pad = pad + theme.hint_border_width;
        let (regular, bold) = (text_font(Some(&theme), 14, false), text_font(Some(&theme), 14, true));
        assert_eq!((measure(&bold, "moved") + 2 * pad, row + 2 * pad), toast_size(&theme, &rows(&[("", "moved")]), 1.0));
        let width = measure(&regular, "ctrl + left") + gap + measure(&regular, "move window left") + 2 * pad;
        assert_eq!(width.max(measure(&bold, "a") + 2 * pad), toast_size(&theme, &rows(&[("", "a"), ("ctrl + left", "move window left")]), 1.0).0);
        // Without the prompt, the commands start at the top.
        assert_eq!((width, row + 2 * pad), toast_size(&theme, &rows(&[("", ""), ("ctrl + left", "move window left")]), 1.0));
        // Many rows go into two columns, the first the longer, two gaps apart.
        let many: Vec<ToastRow> = std::iter::once((String::new(), "a".to_string())).chain((0..MOST_ROWS + 1).map(|i| ("k".repeat(i + 1), format!("label {i}")))).collect();
        let widest = |rows: &[ToastRow]| (rows.iter().map(|r| measure(&regular, &r.0)).max().unwrap(), rows.iter().map(|r| measure(&regular, &r.1)).max().unwrap());
        let half = (MOST_ROWS + 1).div_ceil(2);
        let ((keys, labels), (more_keys, more_labels)) = (widest(&many[1..=half]), widest(&many[half + 1..]));
        let across = keys + gap + labels + 2 * gap + more_keys + gap + more_labels;
        assert_eq!((across + 2 * pad, row * (1 + half as i32) + row / 3 + 2 * pad), toast_size(&theme, &many, 1.0));
        // On a narrow display where two columns overflow, it collapses to one column and stays within limit.
        let limit = (across + 2 * pad) - 40;
        let (narrow_w, narrow_h) = toast_size_in(&theme, &many, 1.0, Some(limit));
        assert!(narrow_w <= limit && narrow_h > row * (1 + half as i32), "{narrow_w}x{narrow_h} vs limit {limit}");
    }

    /// The pop-up's border is as thick as the theme says, in its own colour all round, and none at all
    /// for 0; the pop-up grows by it on every side, so that the text keeps its padding.
    #[test]
    fn the_pop_up_has_the_border_of_its_theme() {
        let rows = vec![(String::new(), "moved".to_string()), ("v".to_string(), "open next window below".to_string())];
        let size = |theme: &Theme| toast_size(theme, &rows, 1.0);
        let mut theme = Theme::new(Look::Terminal, ink::ACCENT, true, false); // square corners
        theme.hint_border = Some(0xFF0000); // a colour nothing else in it has
        let none = size(&Theme { hint_border_width: 0, ..theme.clone() });
        for width in [0, 3] {
            theme.hint_border_width = width;
            let (w, h) = size(&theme);
            assert_eq!((none.0 + 2 * width, none.1 + 2 * width), (w, h));
            let mut canvas = Canvas::new(w, h).unwrap();
            paint_toast(&mut canvas, &theme, &rows, 1.0);
            let red = |x: i32, y: i32| canvas.pixmap().pixel(x as u32, y as u32).is_some_and(|p| (p.red(), p.green(), p.blue(), p.alpha()) == (255, 0, 0, 255));
            // Ring by ring from the outside: the first `width` are the border all round, the next is not.
            let ring = |i: i32| (i..w - i).flat_map(|x| [(x, i), (x, h - 1 - i)]).chain((i..h - i).flat_map(|y| [(i, y), (w - 1 - i, y)])).collect::<Vec<_>>();
            for i in 0..width {
                assert!(ring(i).into_iter().all(|(x, y)| red(x, y)), "ring {i} of {width}");
            }
            assert!(!ring(width).into_iter().any(|(x, y)| red(x, y)), "ring {width} of {width}");
        }
    }

    /// The display of the user who asked for tiles to fill it, at half size: a column of 750 and one of
    /// 250 in two rows, and Firefox (1) and three terminals (2, 3, 4) opened in that order, each put
    /// beside one of its own program once the grid is full and styled, as the service does both.
    fn users_desktop() -> TilingWorkspace {
        let area = Rect::new(0, 0, 1720, 720);
        let mut ws = TilingWorkspace::new(|_| None);
        (ws.grid, ws.rules, ws.drop_zones) = (Some(Grid::of(&[(750, vec![1000]), (250, vec![500, 500])])), Rules::built_in("Classic"), true);
        ws.layout = ws.rules.hints(area, 0.5); // the user's 3440 × 1440 display, at half its size
        ws.register_desktop(1, area, Orientation::Horizontal).unwrap();
        let spacing = Settings::default().window_padding;
        let root = ws.tree(1).unwrap().root;
        ws.tree_mut(1).unwrap().node_mut(root).spacing = spacing;
        let programs = [(1, "firefox"), (2, "terminal"), (3, "terminal"), (4, "terminal")];
        for (hwnd, program) in programs {
            let tree = ws.tree(1).unwrap();
            let empty_cell = tree.nodes(tree.root).into_iter().any(|n| tree.is_empty_cell(n));
            let like = tree.windows(tree.root).into_iter().find(|&n| programs.iter().any(|&(other, p)| tree.hwnd(n) == Some(other) && p == program));
            let node = match like.filter(|_| !empty_cell) {
                Some(like) => ws.register_window_with(hwnd, like, Rect::default()).unwrap(),
                None => ws.register_window(hwnd, Some(1), Rect::default(), 100).unwrap(),
            };
            ws.set_focus(node);
        }
        let tree = ws.tree_mut(1).unwrap();
        for node in tree.nodes(tree.root) {
            if tree.is_split(node) {
                tree.node_mut(node).spacing = spacing;
            }
        }
        tree.measure(&|_| None);
        tree.arrange().unwrap();
        ws
    }

    /// Their titles, by window.
    const TITLES: [&str; 5] = ["", "Mozilla Firefox", "Terminal - nvim", "Terminal - cargo watch", "Terminal - git log"];

    /// A window as the system draws it: its title bar with its icon and title.
    fn stand_in(canvas: &mut Canvas, r: Rect, icon: Option<WindowId>, title: &str) {
        canvas.rounded(r, 8, 1, OPAQUE | 0x555555, OPAQUE | 0x1C1C1C);
        canvas.rounded(Rect::new(r.left + 1, r.top + 1, r.right - 1, r.top + 32), 0, 0, 0, OPAQUE | 0x2B2B2B);
        if let Some(image) = icon.and_then(|id| window::icon_image(id, false)) {
            canvas.image(&image, r.left + 10, r.top + 8, 16, 255);
        }
        canvas.text(&text_font(None, 13, true), title, Rect::new(r.left + 34, r.top, r.right, r.top + 32), OPAQUE | 0xD0D0D0, Align::Left, Fit::End);
    }

    /// `cargo test -- --ignored simple_sheet`: the display of `users_desktop` with stand-ins for its
    /// windows. Writes tiler-simple-users-layout.bmp to the temp directory; opens no windows.
    #[test]
    #[ignore = "writes pictures to the temp directory"]
    fn simple_sheet() {
        let (ws, icons) = (users_desktop(), windows_with_icons(false));
        let tree = ws.tree(1).unwrap();
        let mut picture = Canvas::new(tree.work_area.width(), tree.work_area.height()).unwrap();
        picture.rounded(Rect::new(0, 0, picture.width(), picture.height()), 0, 0, 0, OPAQUE | 0x2E3440);
        for node in tree.windows(tree.root) {
            let hwnd = tree.hwnd(node).unwrap();
            stand_in(&mut picture, tree.computed_rect(node), icons.get((hwnd > 1) as usize).copied(), TITLES[hwnd as usize]);
        }
        save(&picture, "tiler-simple-users-layout.bmp");
    }

    /// `cargo test -- --ignored swap_sheet`: what a drag shows on the display of `users_desktop` in the
    /// terminal look, as the workspace previews it and `App::update_overlay` draws it. With Shift,
    /// Firefox dropped on a terminal trades places with the whole column, and a terminal carried to
    /// Firefox's left edge takes its column there; without, Firefox trades places with the one
    /// terminal. The held window is where the cursor has it; the others hold still until the drop.
    /// Writes tiler-swap-*.bmp to the temp directory; opens no windows.
    #[test]
    #[ignore = "writes pictures to the temp directory"]
    fn swap_sheet() {
        let (ws, icons) = (users_desktop(), windows_with_icons(true));
        let icon = |hwnd: WindowId| icons.get((hwnd > 1) as usize).copied();
        let tree = ws.tree(1).unwrap();
        let tile = |hwnd| tree.computed_rect(ws.find_window(hwnd).unwrap().1);
        let theme = Theme::new(Look::Terminal, ink::ACCENT, true, true);
        let (firefox, terminal) = (tile(1), tile(4)); // the middle terminal
        // (file, what, the window held, where the cursor is, with Shift or not)
        let scenes = [
            ("column", "Shift: Firefox dropped on a terminal trades places with the whole column", 1, terminal.center(), true),
            ("edge", "Shift: a terminal carried to Firefox's left edge takes its column there; Firefox's card after the pause", 3, Point::new(firefox.left + 30, firefox.center().y), true),
            ("one", "Firefox dropped on a terminal trades places with that one", 1, terminal.center(), false),
        ];
        let (area, label, margin) = (tree.work_area, 28, 16);
        for (file, what, held, cursor, shift) in scenes {
            let preview = ws.preview_move(held, cursor, shift).unwrap();
            let mut scene = Canvas::new(area.width(), area.height()).unwrap();
            scene.rounded(Rect::new(0, 0, area.width(), area.height()), 0, 0, 0, OPAQUE | 0x2E3440);
            for node in tree.windows(tree.root).into_iter().filter(|&n| tree.hwnd(n) != Some(held)) {
                let hwnd = tree.hwnd(node).unwrap();
                stand_in(&mut scene, tree.computed_rect(node), icon(hwnd), TITLES[hwnd as usize]);
            }
            // Held by its title bar, 100 pixels in.
            let r = tile(held);
            stand_in(&mut scene, Rect::offset_and_size(cursor.x - 100, cursor.y - 16, r.width(), r.height()), icon(held), TITLES[held as usize]);
            // The cards above it all, as `App::update_overlay` makes them.
            let card = |rect: Rect, color: u32, width: i32, fill: u8, hwnd: WindowId| Frame { rect, color, width, radius: 8, fill, opacity: 255, icon: icon(hwnd), scale: 1.0 };
            let others = preview.others.iter().map(|&(r, hwnd)| card(r, theme.palette.muted, 1, 40, hwnd));
            let landing = (preview.rect, held);
            let carried = preview.carried.iter().chain([&landing]).map(|&(r, hwnd)| card(r, theme.preview_border, theme.focus_border_width, 64, hwnd));
            for frame in others.chain(carried) {
                paint_card(&mut scene, &frame, 1.0, frame.rect.left, frame.rect.top);
                if let (Some(r), Some(drawn)) = (icon_rect(&frame, 1.0), paint_icon(&frame, 1.0)) {
                    scene.pixmap_mut().draw_pixmap(r.left, r.top, drawn.pixmap().as_ref(), &PixmapPaint::default(), Transform::identity(), None);
                }
            }
            let mut picture = Canvas::new(area.width() + 2 * margin, area.height() + label + 2 * margin).unwrap();
            picture.rounded(Rect::new(0, 0, picture.width(), picture.height()), 0, 0, 0, OPAQUE | 0x181818);
            picture.text(&text_font(None, 15, false), what, Rect::new(margin, margin, picture.width() - margin, margin + label), OPAQUE | 0xC0C0C0, Align::Left, Fit::Clip);
            copy(&mut picture, &scene, margin, margin + label);
            save(&picture, &format!("tiler-swap-{file}.bmp"));
        }
    }

    /// `cargo test -- --ignored theme_sheet`: one theme on everything the overlay paints, by the real
    /// paint code: drop cards and the pop-up (the commands, the start-up message, a failure, and
    /// the prompt alone with a thick border and round corners, then with neither), in the terminal
    /// look, the system look dark and light, and a style sheet that is nothing but a palette. Writes
    /// tiler-theme-*.bmp to the temp directory. (The settings window in the same themes: the
    /// platform's `settings_sheet`.)
    #[test]
    #[ignore = "writes pictures to the temp directory"]
    fn theme_sheet() {
        use crate::theme;
        let own = windows_with_icons(false).first().copied(); // any real window, for its icon
        for (name, look, dark, sheet) in [("terminal", "Terminal", true, ""), ("system-dark", "System", true, ""), ("system-light", "System", false, ""), ("palette", "Terminal", true, PALETTE)] {
            for scale in [1.0, 1.5] {
                let settings = Settings { theme: look.into(), grid: 1, ..Settings::default() };
                let mut theme = Theme::from_settings(&settings, theme::accent_of(&settings, window::accent_color()), dark, theme::rounded(&settings, window::has_rounded_corners()));
                theme.apply_css(sheet);
                // What the pop-up shows, lower case as `App::toast` has it: the commands with the keys tiler
                // comes with, on three desktops and two displays; the start-up message; a failure; the prompt.
                let lower = |rows: Vec<ToastRow>| rows.into_iter().map(|(keys, text)| (keys.to_lowercase(), text.to_lowercase())).collect::<Vec<_>>();
                let prompt = vec![(String::new(), "Press a command key...".to_string())];
                let commands = [prompt.clone(), crate::app::command_rows(&settings.keybindings, &crate::app::tests::available())].concat();
                let (thick, bare) = (Theme { hint_border_width: 6, hint_radius: 20, ..theme.clone() }, Theme { hint_border_width: 0, hint_radius: 0, ..theme.clone() });
                let toasts = [(&theme, lower(commands)), (&theme, lower(crate::app::startup_rows(&settings))), (&theme, lower(vec![(String::new(), crate::workspace::TilingError::NotTiled.text().to_string())])), (&thick, lower(prompt.clone())), (&bare, lower(prompt))];
                let sizes: Vec<(i32, i32)> = toasts.iter().map(|(theme, rows)| toast_size(theme, rows, scale)).collect();
                // The commands on the left; the others beside them, one over the other.
                let beside = 16 + sizes[0].0 + 32;
                let tops = sizes[1..].iter().scan(212, |top, size| Some(std::mem::replace(top, *top + size.1 + 32)));
                let places: Vec<(i32, i32)> = std::iter::once((16, 212)).chain(tops.map(|top| (beside, top))).collect();
                let bottom = sizes.iter().zip(&places).map(|(size, place)| place.1 + size.1).max().unwrap_or(0);
                let (width, height) = ((beside + sizes[1..].iter().map(|size| size.0).max().unwrap_or(0) + 16).max(880), (bottom + 16).max(418));
                let mut picture = Canvas::new(width, height).unwrap();
                picture.rounded(Rect::new(0, 0, width, height), 0, 0, 0, OPAQUE | 0x707070);
                picture.text(&text_font(Some(&theme), 14, false), &format!("{name}: drop cards and the pop-up at {scale}x; its edge at 6 and 20 px, and at none"), Rect::new(16, 8, width, 32), OPAQUE | 0xFFFFFF, Align::Left, Fit::Clip);
                // The cards of a drop: where the window lands, and where the one it moves aside goes.
                let card = |left: i32, color: u32, width: i32, fill: u8| Frame { rect: Rect::offset_and_size(left, 44, 256, 140), color, width, radius: 8, fill, opacity: 255, icon: own, scale: 1.0 };
                paint_card(&mut picture, &card(16, theme.preview_border, theme.focus_border_width, 64), 1.0, 16, 44);
                paint_card(&mut picture, &card(304, theme.palette.muted, 1, 40), 1.0, 304, 44);
                // The pop-up as `show_toast` puts it on screen: what is clear outside its corners shows what is under it.
                for (((theme, rows), &(width, height)), (left, top)) in toasts.iter().zip(&sizes).zip(places) {
                    let mut toast = Canvas::new(width, height).unwrap();
                    paint_toast(&mut toast, theme, rows, scale);
                    copy(&mut picture, &toast, left, top);
                }
                save(&picture, &format!("tiler-theme-{name}{}.bmp", if scale == 1.0 { "" } else { "-x1.5" }));
            }
        }
    }
}
