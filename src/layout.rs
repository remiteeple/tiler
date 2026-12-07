//! Layouts: where a new window goes and how big tiles ought to be.
//!
//! A layout is a list of rules, written as XML: the ones that are built in below, the user's own in
//! %APPDATA%\\tiler\\layouts. It is read once, into `Rules`; placing a window then only compares
//! numbers. The rules decide the first placement and the first shares only: afterwards the user can
//! move, nest and resize anything, and hard limits still come from the windows themselves.
//!
//! ```text
//! <layout main="row|column">            the top level a row or a column, whatever the display
//!   <place when="..." ACTION main="auto|60%"/>   the first that applies decides
//!   <use layout="Name" when="..."/>     the rules of another layout
//! </layout>
//!
//! when    TEST and TEST ...             VALUE is|below|above|at-least|at-most VALUE
//! VALUE   a number, or: tiles (at the top level), windows, siblings (tiles in the focused window's
//!         row or column), rows of TILE, columns and rows (how many fit comfortably), split-count (the
//!         setting), width, height (pixels at 100%), aspect (width : height, in percent), portrait (0, 1)
//! TILE    focused | first | last | emptiest | emptiest-side
//! ACTION  new="tile"                    a tile of its own at the top level
//!         into="TILE"                   into that tile, across the top level
//!         beside="focused"              into the row or column the focused window is in
//!         split="focused|last|newest" along="longer|main|cross|other|row|column"   halves that window
//! main    the first tile is given this share of the display: auto goes by its shape
//! ```
//!
//! One thing holds whatever the rules say: the empty cells of a grid (`grid`) are filled first.

use std::path::PathBuf;

use crate::geom::{Point, Rect, RectF};
use crate::tree::{Kind, NodeId, Orientation, Tree};

/// The layouts that are built in: settings.json name, label in the settings window, rules.
pub const LAYOUTS: &[(&str, &str, &str)] = &[
    ("Auto", "Automatic", AUTO),
    ("Classic", "Classic", CLASSIC),
    ("Columns", "Columns", COLUMNS),
    ("Spiral", "Spiral", SPIRAL),
    ("MainAndColumn", "Main window and column", MAIN_AND_COLUMN),
];

/// Layouts that are built in by the names they had before, and their names now: settings, `<use>`
/// and the files of the user's own rules for them still go by the old ones.
const OLD_NAMES: [(&str, &str); 1] = [("MasterStack", "MainAndColumn")];

/// The name a layout has now, for one it had before.
pub fn current_name(name: &str) -> &str {
    OLD_NAMES.iter().find(|old| old.0.eq_ignore_ascii_case(name)).map_or(name, |old| old.1)
}

/// What the user made of a layout that is built in, saved under the name it had before, is what
/// they made of it under the name it has now.
pub fn keep_old_files() {
    for (old, new) in OLD_NAMES.map(|(old, new)| (path(old), path(new))) {
        if old.exists() && !new.exists() {
            let _ = std::fs::rename(old, new);
        }
    }
}

const AUTO: &str = r#"<layout>
  <!-- Automatic: goes by the shape of the display. -->

  <!-- Very wide: three columns. The middle one stays whole; more windows become rows beside it. -->
  <place when="aspect at-least 200 and tiles below 3" new="tile"/>
  <place when="aspect at-least 200 and rows of emptiest-side below rows" into="emptiest-side"/>
  <place when="aspect at-least 200" new="tile"/>

  <!-- Upright, or simply large: columns. Any other display: a main window and a column. -->
  <use layout="Columns" when="portrait is 1"/>
  <use layout="Columns" when="width at-least 2400"/>
  <use layout="MainAndColumn"/>
</layout>
"#;

const CLASSIC: &str = r#"<layout>
  <!-- Classic: beside the focused window. A row or column that holds split-count windows splits one instead. -->
  <place when="siblings below split-count" beside="focused"/>
  <place split="focused" along="other"/>
  <place split="last" along="other"/>
  <place beside="focused"/>
</layout>
"#;

const COLUMNS: &str = r#"<layout>
  <!-- Columns: as many as fit comfortably, then rows within them (rows first on an upright display). -->
  <place when="tiles below columns" new="tile"/>
  <place when="rows of focused below rows" into="focused"/>
  <place when="rows of emptiest below rows" into="emptiest"/>
  <place new="tile"/>
</layout>
"#;

const SPIRAL: &str = r#"<layout>
  <!-- Spiral: every new window takes half of the focused one, along its longer side. -->
  <place split="focused"/>
  <place split="newest"/>
  <place new="tile"/>
</layout>
"#;

const MAIN_AND_COLUMN: &str = r#"<layout>
  <!-- Main window and column: one large window, the others in a column beside it. -->
  <place when="tiles below 2" new="tile" main="auto"/>
  <place into="last"/>
</layout>
"#;

/// Where the user's layouts are, one file each: a layout of their own, or what they made of one that is built in.
pub fn dir() -> PathBuf {
    crate::settings::path().with_file_name("layouts")
}

pub fn path(name: &str) -> PathBuf {
    dir().join(format!("{name}.xml"))
}

pub fn built_in(name: &str) -> Option<&'static str> {
    LAYOUTS.iter().find(|layout| layout.0 == name).map(|layout| layout.2)
}

/// Every layout there is to choose from: the ones built in, then the user's own.
pub fn names() -> Vec<String> {
    let files = std::fs::read_dir(dir()).into_iter().flatten().flatten().map(|entry| entry.path());
    let mut own: Vec<String> = files.filter(|path| path.extension().is_some_and(|e| e.eq_ignore_ascii_case("xml"))).filter_map(|path| Some(path.file_stem()?.to_str()?.to_string())).filter(|name| crate::theme::is_name(name) && built_in(name).is_none()).collect();
    own.sort_by_key(|name| name.to_lowercase());
    LAYOUTS.iter().map(|layout| layout.0.to_string()).chain(own).collect()
}

/// The rules of a layout as they are written: the user's file, else what is built in under that name.
pub fn source(name: &str) -> Option<String> {
    std::fs::read_to_string(path(name)).ok().or(built_in(name).map(String::from))
}

/// The rules of the layout in use. One that cannot be read (a file edited by hand) gives way to
/// what is built in, and the reason comes with it.
pub fn load(name: &str) -> (Rules, Option<String>) {
    match source(name).ok_or(format!("there is no layout \"{name}\"")).and_then(|xml| Rules::parse(&xml, &source)) {
        Ok(rules) => (rules, None),
        Err(problem) => (Rules::built_in(built_in(name).map_or(LAYOUTS[0].0, |_| name)), Some(format!("layout {name}: {problem}"))),
    }
}

/// Where on a display a window is snapped to by dropping it at a screen edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    /// The top edge: the window is maximised, as it always was there.
    Full,
    Left,
    Right,
    /// The middle half, full height.
    Middle,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Area {
    /// This part of a display's work area.
    pub fn of(self, work_area: Rect) -> Rect {
        let (r, half_width, half_height) = (work_area, work_area.width() / 2, work_area.height() / 2);
        let (left, right) = match self {
            Area::Full => (r.left, r.right),
            Area::Left | Area::TopLeft | Area::BottomLeft => (r.left, r.left + half_width),
            Area::Right | Area::TopRight | Area::BottomRight => (r.left + half_width, r.right),
            Area::Middle => (r.left + half_width / 2, r.left + half_width / 2 + half_width),
        };
        let (top, bottom) = match self {
            Area::TopLeft | Area::TopRight => (r.top, r.top + half_height),
            Area::BottomLeft | Area::BottomRight => (r.top + half_height, r.bottom),
            _ => (r.top, r.bottom),
        };
        Rect::new(left, top, right, bottom)
    }

    /// Where a window dropped at `cursor` asks to go, the way windows are thrown at screen edges to
    /// snap them: the sides give halves, the corners quarters, the top the whole screen and the bottom
    /// the middle. `None` away from the edges. `reach` is how close (pixels) counts as "at the edge".
    pub fn at_edge(cursor: Point, bounds: Rect, work_area: Rect, reach: i32) -> Option<Area> {
        if !bounds.contains(cursor) {
            return None;
        }
        let (left, right) = (cursor.x < bounds.left + reach, cursor.x >= bounds.right - reach);
        // The taskbar may cover the bottom of the display: the edge of the work area counts there.
        let (top, bottom) = (cursor.y < bounds.top + reach, cursor.y >= work_area.bottom - reach);
        let corner = bounds.height() / 4;
        let (upper, lower) = (cursor.y < bounds.top + corner, cursor.y >= bounds.bottom - corner);
        Some(match (left, right) {
            (true, _) if upper => Area::TopLeft,
            (true, _) if lower => Area::BottomLeft,
            (true, _) => Area::Left,
            (_, true) if upper => Area::TopRight,
            (_, true) if lower => Area::BottomRight,
            (_, true) => Area::Right,
            _ if top => Area::Full,
            _ if bottom => Area::Middle,
            _ => return None,
        })
    }
}

// Comfortable tile sizes in logical (96 DPI) pixels.
const IDEAL_TILE: (f64, f64) = (800.0, 480.0);
const MIN_TILE: (f64, f64) = (480.0, 300.0);
/// From this aspect ratio on, a display is treated as ultrawide.
const ULTRAWIDE: f64 = 2.0;

/// What the shape of a display suggests: the numbers the rules of a layout go by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hints {
    /// Of the top level: a row on landscape displays, a column on portrait ones.
    pub orientation: Orientation,
    /// Tiles that fit comfortably along the top level (`columns` in a rule).
    pub max_main: usize,
    /// And across it, e.g. rows within a column (`rows`).
    pub max_cross: usize,
    /// Below this size (pixels) a tile is considered cramped; splits avoid going under it.
    pub min_tile: Point,
    /// Share of the display a main window is given where a rule says `main="auto"`.
    pub master_ratio: f64,
    /// The usable size of the display, in pixels at 100% scaling.
    pub size: Point,
}

impl Hints {
    /// Derives the hints from the usable area of a display (pixels) and its DPI scaling.
    pub fn for_display(work_area: Rect, scaling: f64) -> Hints {
        let scaling = if scaling > 0.0 { scaling } else { 1.0 };
        let (width, height) = (work_area.width().max(1) as f64 / scaling, work_area.height().max(1) as f64 / scaling);
        let aspect = width / height;
        let portrait = aspect < 1.0;
        let count = |length: f64, ideal: f64, most: f64| (length / ideal).round().clamp(1.0, most) as usize;
        let (max_main, max_cross) = if portrait { (count(height, IDEAL_TILE.1, 6.0), count(width, IDEAL_TILE.0, 4.0)) } else { (count(width, IDEAL_TILE.0, 6.0), count(height, IDEAL_TILE.1, 4.0)) };
        Hints {
            orientation: if portrait { Orientation::Vertical } else { Orientation::Horizontal },
            max_main,
            max_cross,
            min_tile: Point::new((MIN_TILE.0 * scaling) as i32, (MIN_TILE.1 * scaling) as i32),
            // 60% on 4:3, down to an even split on ultrawide displays
            master_ratio: 0.5 + 0.1 * ((ULTRAWIDE - aspect) / (ULTRAWIDE - 4.0 / 3.0)).clamp(0.0, 1.0),
            size: Point::new((width as i32).max(1), (height as i32).max(1)),
        }
    }
}

/// Where a new window should go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Placement {
    /// At the end of this group.
    Into(NodeId),
    /// Wrap this window in a new row or column, as the orientation says, and add the new one to it.
    Split(NodeId, Orientation),
    /// Take the place of this empty cell.
    Fill(NodeId),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tile {
    Focused,
    First,
    Last,
    Emptiest,
    EmptiestSide,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Value {
    Number(i64),
    Tiles,
    Windows,
    Siblings,
    RowsOf(Tile),
    Columns,
    Rows,
    SplitCount,
    Width,
    Height,
    Aspect,
    Portrait,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Compare {
    Is,
    Below,
    Above,
    AtLeast,
    AtMost,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Window {
    Focused,
    Last,
    Newest,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Along {
    Longer,
    Main,
    Cross,
    Other,
    Row,
    Column,
}

#[derive(Clone, Debug, PartialEq)]
enum Action {
    NewTile,
    Into(Tile),
    Beside,
    Split(Window, Along),
    Use(Rules),
}

#[derive(Clone, Debug, PartialEq)]
struct Rule {
    when: Vec<(Value, Compare, Value)>,
    action: Action,
    /// The share the first tile is given once this rule has placed a window: of the display's choosing (none) or this one.
    main: Option<Option<f64>>,
}

/// A layout as it is used: its rules, read and checked once.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rules {
    rules: Vec<Rule>,
    /// The direction of the top level, where the layout says so rather than the display.
    pub main: Option<Orientation>,
}

type Tag = (usize, String, Vec<(String, String)>);

/// The tags of a document, each with the line it is on and its attributes: as much of XML as a
/// layout needs. A value may not hold a `>`.
fn tags(xml: &str) -> Result<Vec<Tag>, String> {
    let (mut out, mut rest, mut line) = (Vec::new(), xml, 1);
    while let Some(at) = rest.find('<') {
        line += rest[..at].matches('\n').count();
        if !rest[..at].trim().is_empty() {
            return Err(format!("line {line}: text outside a tag"));
        }
        rest = &rest[at..];
        // Comments and the declaration are passed over.
        if let Some((_, close)) = [("<!--", "-->"), ("<?", "?>")].into_iter().find(|(open, _)| rest.starts_with(open)) {
            let end = rest.find(close).ok_or(format!("line {line}: a comment that does not end"))?;
            line += rest[..end].matches('\n').count();
            rest = &rest[end + close.len()..];
            continue;
        }
        let end = rest.find('>').ok_or(format!("line {line}: a tag that does not end"))?;
        let inner = rest[1..end].trim_end_matches('/').trim();
        let (name, mut attributes) = inner.split_once(char::is_whitespace).unwrap_or((inner, ""));
        let mut tag = (line, name.to_string(), Vec::new());
        loop {
            attributes = attributes.trim_start();
            if attributes.is_empty() {
                break;
            }
            let (key, value) = attributes.split_once('=').ok_or(format!("line {line}: {attributes} is not name=\"value\""))?;
            let value = value.trim_start();
            let quote = value.chars().next().filter(|quote| "\"'".contains(*quote)).ok_or(format!("line {line}: the value of {key} is not in quotes"))?;
            let close = value[1..].find(quote).ok_or(format!("line {line}: the value of {key} does not end"))?;
            let text = value[1..1 + close].replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&");
            tag.2.push((key.trim().to_string(), text));
            attributes = &value[close + 2..];
        }
        line += rest[..end].matches('\n').count();
        out.push(tag);
        rest = &rest[end + 1..];
    }
    if rest.trim().is_empty() { Ok(out) } else { Err(format!("line {line}: text outside a tag")) }
}

fn tile_named(name: &str) -> Result<Tile, String> {
    Ok(match name {
        "focused" => Tile::Focused,
        "first" => Tile::First,
        "last" => Tile::Last,
        "emptiest" => Tile::Emptiest,
        "emptiest-side" => Tile::EmptiestSide,
        _ => return Err(format!("\"{name}\" is not a tile: focused, first, last, emptiest or emptiest-side")),
    })
}

fn value_of(words: &[&str]) -> Result<Value, String> {
    Ok(match words {
        [number] if number.parse::<i64>().is_ok() => Value::Number(number.parse().unwrap_or(0)),
        ["tiles"] => Value::Tiles,
        ["windows"] => Value::Windows,
        ["siblings"] => Value::Siblings,
        ["columns"] => Value::Columns,
        ["rows"] => Value::Rows,
        ["split-count"] => Value::SplitCount,
        ["width"] => Value::Width,
        ["height"] => Value::Height,
        ["aspect"] => Value::Aspect,
        ["portrait"] => Value::Portrait,
        ["rows", "of", tile] => Value::RowsOf(tile_named(tile)?),
        _ => return Err(format!("\"{}\" is not a number or something that can be counted", words.join(" "))),
    })
}

/// "tiles below columns and rows of focused below rows".
fn tests(when: &str) -> Result<Vec<(Value, Compare, Value)>, String> {
    let compare = |word: &str| [("is", Compare::Is), ("below", Compare::Below), ("above", Compare::Above), ("at-least", Compare::AtLeast), ("at-most", Compare::AtMost)].into_iter().find(|c| c.0 == word).map(|c| c.1);
    let test = |text: &str| {
        let words: Vec<&str> = text.split_whitespace().collect();
        let (at, how) = words.iter().enumerate().find_map(|(i, word)| Some((i, compare(word)?))).ok_or(format!("\"{text}\" compares nothing: is, below, above, at-least or at-most"))?;
        Ok((value_of(&words[..at])?, how, value_of(&words[at + 1..])?))
    };
    when.split(" and ").map(test).collect()
}

impl Rules {
    /// The rules of a layout that is built in (those of the first for a name that is not one).
    pub fn built_in(name: &str) -> Rules {
        let text = |name: &str| built_in(name).map(String::from);
        Rules::parse(built_in(name).unwrap_or(LAYOUTS[0].2), &text).expect("the layouts that are built in can be read")
    }

    /// What the display suggests, with the direction of the top level the layout asks for, if it does.
    pub fn hints(&self, work_area: Rect, scaling: f64) -> Hints {
        let hints = Hints::for_display(work_area, scaling);
        Hints { orientation: self.main.unwrap_or(hints.orientation), ..hints }
    }

    /// Reads the rules of a layout; `layout` gives a `<use>` the rules of another one, by name.
    /// What is wrong with them is said with the line it is on.
    pub fn parse(xml: &str, layout: &dyn Fn(&str) -> Option<String>) -> Result<Rules, String> {
        Rules::read(xml, layout, 0)
    }

    fn read(xml: &str, layout: &dyn Fn(&str) -> Option<String>, depth: usize) -> Result<Rules, String> {
        let tags = tags(xml)?;
        let [(line, open, attributes), inner @ .., (_, close, _)] = tags.as_slice() else { return Err("a layout is <layout> ... </layout>".into()) };
        if open != "layout" || close != "/layout" {
            return Err("a layout is <layout> ... </layout>".into());
        }
        let mut rules = Rules::default();
        for (name, value) in attributes {
            rules.main = Some(match (name.as_str(), value.as_str()) {
                ("main", "row") => Orientation::Horizontal,
                ("main", "column") => Orientation::Vertical,
                _ => return Err(format!("line {line}: a layout can have main=\"row\" or main=\"column\", not {name}=\"{value}\"")),
            });
        }
        for (line, tag, attributes) in inner {
            let at = |problem: String| format!("line {line}: {problem}");
            let (mut when, mut main, mut action, mut along) = (Vec::new(), None, None, Along::Longer);
            for (name, value) in attributes {
                let one = match (tag.as_str(), name.as_str(), value.as_str()) {
                    (_, "when", _) => {
                        when = tests(value).map_err(at)?;
                        continue;
                    }
                    ("place", "main", "auto") => {
                        main = Some(None);
                        continue;
                    }
                    ("place", "main", share) => {
                        let percent: f64 = share.strip_suffix('%').and_then(|n| n.trim().parse().ok()).filter(|n| (10.0..=90.0).contains(n)).ok_or(at(format!("main=\"{share}\" is not auto or 10% to 90%")))?;
                        main = Some(Some(percent / 100.0));
                        continue;
                    }
                    ("place", "along", how) => {
                        let ways = [("longer", Along::Longer), ("main", Along::Main), ("cross", Along::Cross), ("other", Along::Other), ("row", Along::Row), ("column", Along::Column)];
                        along = ways.into_iter().find(|way| way.0 == how).map(|way| way.1).ok_or(at(format!("along=\"{how}\" is not longer, main, cross, other, row or column")))?;
                        continue;
                    }
                    ("place", "new", "tile") => Action::NewTile,
                    ("place", "into", tile) => Action::Into(tile_named(tile).map_err(at)?),
                    ("place", "beside", "focused") => Action::Beside,
                    ("place", "split", "focused") => Action::Split(Window::Focused, Along::Longer),
                    ("place", "split", "last") => Action::Split(Window::Last, Along::Longer),
                    ("place", "split", "newest") => Action::Split(Window::Newest, Along::Longer),
                    ("use", "layout", other) if depth < 8 => {
                        let other = current_name(other);
                        let text = layout(other).ok_or(at(format!("there is no layout \"{other}\"")))?;
                        Action::Use(Rules::read(&text, layout, depth + 1).map_err(|problem| at(format!("in {other}: {problem}")))?)
                    }
                    ("use", "layout", _) => return Err(at("layouts that use each other without end".into())),
                    _ => return Err(at(format!("<{tag}> has no {name}=\"{value}\""))),
                };
                if action.replace(one).is_some() {
                    return Err(at(format!("<{tag}> says where to twice")));
                }
            }
            let action = match action.ok_or(at(if tag == "use" { "<use> needs layout=\"...\"".into() } else if tag == "place" { "<place> needs one of new, into, beside or split".into() } else { format!("<{tag}> is not <place> or <use>") }))? {
                Action::Split(window, _) => Action::Split(window, along),
                action => action,
            };
            rules.rules.push(Rule { when, action, main });
        }
        Ok(rules)
    }

    /// What the first rule that applies says.
    fn choose(&self, scene: &Scene) -> Option<(Placement, Option<f64>)> {
        let (tree, hints) = (scene.tree, scene.hints);
        self.rules.iter().find_map(|rule| {
            let holds = |(left, how, right): &(Value, Compare, Value)| {
                let (Some(left), Some(right)) = (scene.value(left), scene.value(right)) else { return false };
                match how {
                    Compare::Is => left == right,
                    Compare::Below => left < right,
                    Compare::Above => left > right,
                    Compare::AtLeast => left >= right,
                    Compare::AtMost => left <= right,
                }
            };
            if !rule.when.iter().all(holds) {
                return None;
            }
            let placement = match &rule.action {
                Action::Use(other) => return other.choose(scene),
                Action::NewTile => Placement::Into(tree.root),
                Action::Beside => Placement::Into(scene.anchor.and_then(|anchor| tree.parent(anchor)).unwrap_or(tree.root)),
                // Across the top level: a lone window is split in two, a row or column grows.
                Action::Into(tile) => {
                    let tile = scene.tile(*tile)?;
                    if tree.is_window(tile) { Placement::Split(tile, cross(hints.orientation)) } else { Placement::Into(tile) }
                }
                Action::Split(window, along) => {
                    let window = scene.window(*window)?;
                    let parent = tree.parent(window);
                    let wanted = match along {
                        Along::Longer => {
                            let size = Some(tree.computed_rect(window)).filter(|r| r.width() > 0 && r.height() > 0).unwrap_or(tree.work_area);
                            if side_by_side(size, hints) { Orientation::Horizontal } else { Orientation::Vertical }
                        }
                        Along::Main => hints.orientation,
                        Along::Cross => cross(hints.orientation),
                        Along::Row => Orientation::Horizontal,
                        Along::Column => Orientation::Vertical,
                        // Not the way the row or column it is in runs.
                        Along::Other => match parent.map(|parent| &tree.node(parent).kind) {
                            Some(Kind::Split { orientation, .. }) => cross(*orientation),
                            _ => return None,
                        },
                    };
                    match parent {
                        // Alone in a row or column that runs that way already: the two share it.
                        Some(parent) if tree.can_resize_in(parent, wanted) && tiles(tree, parent).len() == 1 => Placement::Into(parent),
                        _ => Placement::Split(window, wanted),
                    }
                }
            };
            Some((placement, rule.main.map(|share| share.unwrap_or(hints.master_ratio))))
        })
    }
}

/// What the rules are asked about: the tree, the focused window, and what the display suggests.
struct Scene<'a> {
    tree: &'a Tree,
    anchor: Option<NodeId>,
    /// The tiles of the top level.
    top: Vec<NodeId>,
    hints: &'a Hints,
    split_count: usize,
}

impl Scene<'_> {
    fn rows(&self, tile: NodeId) -> usize {
        self.tree.windows(tile).len()
    }

    fn tile(&self, which: Tile) -> Option<NodeId> {
        match which {
            Tile::Focused => self.anchor.and_then(|anchor| self.top.iter().copied().find(|&tile| self.tree.nodes(tile).contains(&anchor))),
            Tile::First => self.top.first().copied(),
            Tile::Last => self.top.last().copied(),
            Tile::Emptiest => self.top.iter().copied().min_by_key(|&tile| self.rows(tile)),
            Tile::EmptiestSide => self.top.first().into_iter().chain(self.top.last()).copied().min_by_key(|&tile| self.rows(tile)),
        }
    }

    fn window(&self, which: Window) -> Option<NodeId> {
        match which {
            Window::Focused => self.anchor,
            Window::Last => self.top.last().copied().filter(|&tile| self.tree.is_window(tile)),
            Window::Newest => self.tree.windows(self.tree.root).into_iter().max(),
        }
    }

    /// None where the tile that is asked about does not exist: a rule that needs it does not apply.
    fn value(&self, value: &Value) -> Option<i64> {
        let size = self.hints.size;
        Some(match *value {
            Value::Number(number) => number,
            Value::Tiles => self.top.len() as i64,
            Value::Windows => self.tree.windows(self.tree.root).len() as i64,
            Value::Siblings => self.anchor.and_then(|anchor| self.tree.parent(anchor)).map_or(self.top.len(), |group| tiles(self.tree, group).len()) as i64,
            Value::RowsOf(tile) => self.rows(self.tile(tile)?) as i64,
            Value::Columns => self.hints.max_main as i64,
            Value::Rows => self.hints.max_cross as i64,
            Value::SplitCount => self.split_count as i64,
            Value::Width => size.x as i64,
            Value::Height => size.y as i64,
            Value::Aspect => size.x as i64 * 100 / size.y.max(1) as i64,
            Value::Portrait => (size.x < size.y) as i64,
        })
    }
}

/// The children of a group that are not empty cells.
fn tiles(tree: &Tree, group: NodeId) -> Vec<NodeId> {
    tree.children(group).iter().copied().filter(|&c| !tree.is_empty_cell(c)).collect()
}

fn cross(orientation: Orientation) -> Orientation {
    match orientation {
        Orientation::Horizontal => Orientation::Vertical,
        Orientation::Vertical => Orientation::Horizontal,
    }
}

/// Where a new window goes, given the focused node, and the share of the display the first tile
/// is to have afterwards, if the rule that placed it says so. `split_count` is `AutoSplitCount`.
pub fn place(tree: &Tree, focused: Option<NodeId>, hints: &Hints, rules: &Rules, split_count: usize) -> (Placement, Option<f64>) {
    let anchor = focused.filter(|&f| tree.contains(f) && tree.is_window(f) && tree.is_attached(f));
    let anchor_parent = anchor.and_then(|a| tree.parent(a));
    let root = tree.root;
    // The empty cells of a grid come first, whatever the rules: one in the focused window's column,
    // else the largest anywhere, by the grid's proportions (an empty cell takes no room on screen).
    // Of those that are as good as equal, the one nearest the middle, and of those the first.
    let cell_in = |group: NodeId| tree.children(group).iter().copied().find(|&c| tree.is_empty_cell(c));
    let area = |cell: &NodeId| tree.share_rect(*cell).width() * tree.share_rect(*cell).height();
    let largest = || {
        let (empty, middle): (Vec<NodeId>, RectF) = (tree.nodes(root).into_iter().filter(|&n| tree.is_empty_cell(n)).collect(), tree.work_area.into());
        let most = empty.iter().map(area).reduce(f64::max)?;
        let off = |cell: &&NodeId| {
            let at = tree.share_rect(**cell);
            (((at.left + at.right - middle.left - middle.right).abs() + (at.top + at.bottom - middle.top - middle.bottom).abs()) / 32.0) as i64
        };
        empty.iter().filter(|cell| area(cell) * 20.0 >= most * 19.0).min_by_key(off).copied()
    };
    if let Some(cell) = anchor_parent.filter(|&p| p != root).and_then(cell_in).or_else(largest) {
        return (Placement::Fill(cell), None);
    }
    let scene = Scene { tree, anchor, top: tiles(tree, root), hints, split_count };
    rules.choose(&scene).unwrap_or((Placement::Into(root), None))
}

/// Whether a tile of this size is better halved into a left and a right half than into an upper and
/// a lower one: side by side, unless that leaves the halves much taller than wide, or cramped.
pub fn side_by_side(size: Rect, hints: &Hints) -> bool {
    let (half_width, half_height) = (size.width() / 2, size.height() / 2);
    if half_width < hints.min_tile.x && half_height >= hints.min_tile.y {
        false
    } else if half_height < hints.min_tile.y && half_width >= hints.min_tile.x {
        true
    } else {
        size.width() as f64 >= size.height() as f64 * 1.2
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::TilingWorkspace;

    fn hints(width: i32, height: i32, scaling: f64) -> Hints {
        Hints::for_display(Rect::new(0, 0, width, height), scaling)
    }

    /// On any display, wherever it is and however it is scaled: every area lies within the work
    /// area, the halves and the quarters meet with nothing between them, nothing outside the display
    /// is at one of its edges, and the hints are ones a layout can be made from.
    #[test]
    fn areas_and_hints_suit_any_display() {
        crate::prop::check(3000, |rng| {
            let work = Rect::offset_and_size(rng.range(-5000, 5000), rng.range(-5000, 5000), rng.range(1, 8000), rng.range(1, 5000));
            for area in [Area::Full, Area::Left, Area::Right, Area::Middle, Area::TopLeft, Area::TopRight, Area::BottomLeft, Area::BottomRight] {
                let r = area.of(work);
                assert!(work.left <= r.left && r.left <= r.right && r.right <= work.right && work.top <= r.top && r.top <= r.bottom && r.bottom <= work.bottom, "{area:?} of {work:?} is {r:?}");
            }
            let of = |area: Area| area.of(work);
            assert_eq!((work.left, of(Area::Left).right, work.right), (of(Area::Left).left, of(Area::Right).left, of(Area::Right).right));
            assert_eq!((of(Area::TopLeft).right, of(Area::TopLeft).bottom, of(Area::TopRight).bottom), (of(Area::TopRight).left, of(Area::BottomLeft).top, of(Area::BottomRight).top));
            let cursor = Point::new(rng.range(-6000, 14000), rng.range(-6000, 11000));
            assert!(work.contains(cursor) || Area::at_edge(cursor, work, work, 16).is_none());
            let hints = Hints::for_display(work, [0.0, 1.0, 1.25, 1.5, 2.0, 3.5][rng.below(6)]);
            assert!(hints.max_main >= 1 && hints.max_cross >= 1 && hints.min_tile.x > 0 && hints.min_tile.y > 0 && hints.size.x > 0 && hints.size.y > 0, "{hints:?}");
            assert!((0.5..=0.6).contains(&hints.master_ratio), "{hints:?}");
        });
    }

    /// Whatever the display and the layout, however many windows are open: left to itself, a layout
    /// that is built in fills the display.
    #[test]
    fn every_layout_fills_the_display() {
        crate::prop::check(300, |rng| {
            let (width, height, count) = (rng.range(800, 5120), rng.range(600, 2880), rng.range(1, 9) as isize);
            let layout = LAYOUTS[rng.below(LAYOUTS.len())].0;
            let tiles = tile(layout, width, height, count);
            let covered: i64 = tiles.iter().map(|r| r.width() as i64 * r.height() as i64).sum();
            assert!(covered * 100 >= width as i64 * height as i64 * 98, "{layout} on {width}x{height} with {count} windows: {tiles:?}");
        });
    }

    /// Whatever is typed as a layout is read or refused, with a reason: never anything else.
    #[test]
    fn any_text_is_a_layout_or_is_refused() {
        const WORDS: &[&str] = &["<layout", "</layout>", "<place", "<use", "/>", ">", "<", "<!--", "-->", " when=", " new=", " into=", " split=", " main=", " layout=", "\"", "'", "tiles", " below ", " and ", "rows of", " focused", "emptiest", "3", "tile", "auto", "60%", "=", "\n", " ", "é", "&lt;", "&"];
        crate::prop::check(5000, |rng| {
            let text: String = (0..rng.below(30)).map(|_| WORDS[rng.below(WORDS.len())]).collect();
            if let Err(problem) = Rules::parse(&text, &|name| built_in(name).map(String::from)) {
                assert!(!problem.is_empty());
            }
        });
    }

    #[test]
    fn rules_are_read_and_say_what_is_wrong_with_them() {
        let built_in = |name: &str| built_in(name).map(String::from);
        for (name, _, xml) in LAYOUTS {
            assert!(Rules::parse(xml, &built_in).is_ok(), "{name}");
        }
        let problem = |xml: &str| Rules::parse(xml, &built_in).unwrap_err();
        assert_eq!("a layout is <layout> ... </layout>", problem("<place new=\"tile\"/>"));
        assert!(problem("<layout>\n  <place when=\"tiles beneath 2\" new=\"tile\"/>\n</layout>").starts_with("line 2: \"tiles beneath 2\" compares nothing"));
        assert!(problem("<layout>\n\n<place/>\n</layout>").starts_with("line 3: <place> needs one of"));
        assert!(problem("<layout><place new=\"tile\" into=\"last\"/></layout>").contains("says where to twice"));
        assert!(problem("<layout><use layout=\"Nowhere\"/></layout>").contains("there is no layout \"Nowhere\""));
        assert!(problem("<layout><place into=\"biggest\"/></layout>").contains("is not a tile"));
        // A layout that uses itself is told so, not followed for ever.
        let itself = |_: &str| Some("<layout><use layout=\"Loop\"/></layout>".to_string());
        assert!(Rules::parse("<layout><use layout=\"Loop\"/></layout>", &itself).unwrap_err().contains("without end"));
    }

    /// One of the user's own: the top level a column whatever the display, a main window with 70%
    /// of the height above, the others side by side below it.
    #[test]
    fn a_layout_of_the_users_own_is_followed() {
        let xml = "<?xml version=\"1.0\"?>\n<layout main='column'>\n  <!-- mine -->\n  <place when=\"tiles below 2\" new=\"tile\" main=\"70%\"/>\n  <place into=\"last\"/>\n</layout>\n";
        let rules = Rules::parse(xml, &|_| None).unwrap();
        assert_eq!(vec![Rect::new(0, 0, 1000, 700), Rect::new(0, 700, 500, 1000), Rect::new(500, 700, 1000, 1000)], tile_by(rules, 1000, 1000, 3));
    }

    #[test]
    fn hints_follow_resolution_and_aspect() {
        let full_hd = hints(1920, 1080, 1.0);
        assert_eq!((Orientation::Horizontal, 2, 2, Point::new(1920, 1080)), (full_hd.orientation, full_hd.max_main, full_hd.max_cross, full_hd.size));
        assert!((full_hd.master_ratio - 0.533).abs() < 0.01);
        assert!((hints(1600, 1200, 1.0).master_ratio - 0.6).abs() < 0.001);
        let ultrawide = hints(3440, 1440, 1.0);
        assert_eq!((4, 3, 0.5), (ultrawide.max_main, ultrawide.max_cross, ultrawide.master_ratio));
        let portrait = hints(1080, 1920, 1.0);
        assert_eq!((Orientation::Vertical, 4, 1), (portrait.orientation, portrait.max_main, portrait.max_cross));
        // A 4K display at 150% is a 2560x1440 desktop: three columns, and sizes scale with the DPI.
        let scaled = hints(3840, 2160, 1.5);
        assert_eq!((3, 3, Point::new(720, 450), Point::new(2560, 1440)), (scaled.max_main, scaled.max_cross, scaled.min_tile, scaled.size));
    }

    /// Automatic goes by the display: a main window and a column on an ordinary one, columns on one
    /// that is large or upright.
    #[test]
    fn automatic_goes_by_the_shape_of_the_display() {
        assert_eq!(tile("MainAndColumn", 1920, 1080, 4), tile("Auto", 1920, 1080, 4));
        assert_eq!(tile("Columns", 2560, 1440, 5), tile("Auto", 2560, 1440, 5));
        assert_eq!(tile("Columns", 1080, 1920, 3), tile("Auto", 1080, 1920, 3));
        assert_ne!(tile("Columns", 1920, 1080, 4), tile("Auto", 1920, 1080, 4));
    }

    #[test]
    fn an_ultrawide_display_is_filled_whatever_is_open() {
        // One window has all of it, two have a half each, three a column each: nothing is left empty.
        assert_eq!(vec![Rect::new(0, 0, 3440, 1440)], tile("Auto", 3440, 1440, 1));
        assert_eq!(vec![Rect::new(0, 0, 1720, 1440), Rect::new(1720, 0, 3440, 1440)], tile("Auto", 3440, 1440, 2));
        assert_eq!(vec![Rect::new(0, 0, 1146, 1440), Rect::new(1146, 0, 2293, 1440), Rect::new(2293, 0, 3440, 1440)], tile("Auto", 3440, 1440, 3));
        // From then on the columns at the sides are split; the middle one stays whole.
        let five = tile("Auto", 3440, 1440, 5);
        assert_eq!(Rect::new(1146, 0, 2293, 1440), five[1]);
        assert_eq!(4, five.iter().filter(|r| r.height() == 720).count());
        let covered: i64 = five.iter().map(|r| r.width() as i64 * r.height() as i64).sum();
        assert!(covered > 3440 * 1440 * 99 / 100, "{five:?}");
    }

    #[test]
    fn areas_and_the_edges_that_ask_for_them() {
        let (bounds, work) = (Rect::new(0, 0, 3440, 1440), Rect::new(0, 0, 3440, 1392));
        assert_eq!(Rect::new(1720, 0, 3440, 1392), Area::Right.of(work));
        assert_eq!(Rect::new(860, 0, 2580, 1392), Area::Middle.of(work));
        assert_eq!(Rect::new(0, 696, 1720, 1392), Area::BottomLeft.of(work));
        let at = |x, y| Area::at_edge(Point::new(x, y), bounds, work, 16);
        assert_eq!((Some(Area::Right), Some(Area::Left)), (at(3439, 700), at(3, 700)));
        assert_eq!((Some(Area::TopLeft), Some(Area::BottomRight)), (at(0, 100), at(3430, 1300)));
        assert_eq!((Some(Area::Full), Some(Area::Middle)), (at(1700, 2), at(1700, 1380)));
        assert_eq!((None, None), (at(1700, 700), at(4000, 700)));
    }

    /// Registers `count` windows under a layout that is built in, each focused after it arrives, and returns their tiles.
    fn tile(layout: &str, width: i32, height: i32, count: isize) -> Vec<Rect> {
        tile_by(Rules::built_in(layout), width, height, count)
    }

    fn tile_by(rules: Rules, width: i32, height: i32, count: isize) -> Vec<Rect> {
        let area = Rect::new(0, 0, width, height);
        let mut ws = TilingWorkspace::new(|_| None);
        ws.layout = rules.hints(area, 1.0);
        ws.rules = rules;
        ws.register_desktop(1, area, ws.layout.orientation).unwrap();
        let mut nodes = Vec::new();
        for hwnd in 1..=count {
            let node = ws.register_window(hwnd, Some(1), area, 2).unwrap();
            ws.set_focus(node);
            let tree = ws.tree_mut(1).unwrap();
            tree.measure(&|_| None);
            tree.arrange().unwrap();
            nodes.push(node);
        }
        let tree = ws.tree(1).unwrap();
        nodes.into_iter().map(|n| tree.computed_rect(n)).collect()
    }

    #[test]
    fn main_and_column_gives_the_first_window_the_larger_share() {
        let tiles = tile("MainAndColumn", 1600, 1200, 3);
        assert_eq!(Rect::new(0, 0, 960, 1200), tiles[0]); // 60% on 4:3
        assert_eq!(Rect::new(960, 0, 1600, 600), tiles[1]);
        assert_eq!(Rect::new(960, 600, 1600, 1200), tiles[2]);
    }

    /// A layout of the user's own written before the one it uses was renamed still uses it.
    #[test]
    fn a_layout_that_uses_an_old_name_still_works() {
        let old = Rules::parse("<layout>\n  <use layout=\"MasterStack\"/>\n</layout>\n", &|name| built_in(name).map(String::from)).unwrap();
        assert_eq!(tile("MainAndColumn", 1600, 1200, 3), tile_by(old, 1600, 1200, 3));
        assert_eq!(("MainAndColumn", "Spiral"), (current_name("masterstack"), current_name("Spiral")));
    }

    #[test]
    fn columns_fill_the_width_before_rows() {
        let tiles = tile("Columns", 2400, 1000, 4);
        // Three 800px columns; the fourth window joins the focused (third) column.
        assert_eq!(vec![Rect::new(0, 0, 800, 1000), Rect::new(800, 0, 1600, 1000), Rect::new(1600, 0, 2400, 500), Rect::new(1600, 500, 2400, 1000)], tiles);
        // On a portrait display the same layout makes rows.
        assert_eq!(vec![Rect::new(0, 0, 1000, 800), Rect::new(0, 800, 1000, 1600)], tile("Columns", 1000, 1600, 2));
    }

    #[test]
    fn spiral_halves_the_focused_tile_along_its_longer_side() {
        let tiles = tile("Spiral", 1920, 1080, 4);
        assert_eq!(vec![Rect::new(0, 0, 960, 1080), Rect::new(960, 0, 1920, 540), Rect::new(960, 540, 1440, 1080), Rect::new(1440, 540, 1920, 1080)], tiles);
    }

    #[test]
    fn classic_splits_at_the_fixed_count() {
        let tiles = tile("Classic", 1920, 1080, 3);
        assert_eq!(vec![Rect::new(0, 0, 960, 1080), Rect::new(960, 0, 1920, 540), Rect::new(960, 540, 1920, 1080)], tiles);
    }
}
