//! The application: glues the observed world, the per-display tiling services, input and the
//! overlay together. Portable; everything OS-specific sits behind `crate::platform`.

use std::collections::{BTreeSet, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use crate::config::ConfigWindow;
use crate::geom::{Point, Rect};
use crate::keys::{self, Action, HookEvent, Key};
use crate::layout;
use crate::platform::{self, window as win, Display, Handler, Msg, Overlay, Timer, WinState};
use crate::service::Service;
use crate::settings::{self, Keybinding, Settings};
use crate::theme::{self, ink, Theme};
use crate::tree::{Direction, Orientation, WindowId};
use crate::ui::{Clock, ConfigOutcome, Frame, Glide, MenuItem, ToastRow, UiEvent};
use crate::workspace::{DesktopId, TilingError};
use crate::world::{Event, World};

const TOAST_MS: u32 = 3000;
const RESIZE_DISPLAY_PERCENTAGE: f64 = 1.0 / 12.0;
/// The safety-net poll runs often while things are happening and rarely otherwise.
const TICK_BUSY_MS: u32 = 200;
const TICK_IDLE_MS: u32 = 1000;
const BUSY_PERIOD: Duration = Duration::from_secs(2);
/// Only for backends that cannot pace `Timer::Frame` by the display's refresh.
const FRAME_MS: u32 = 10;

const MENU_TOGGLE: usize = 1;
const MENU_SETTINGS: usize = 2;
const MENU_EXIT: usize = 3;
const MENU_SETTINGS_FILE: usize = 4;
const MENU_THEMES: usize = 5;
const MENU_RETILE: usize = 6;
const MENU_LOG: usize = 7;
const MENU_ABOUT: usize = 8;
const MENU_ADMIN: usize = 9;

/// The exit under way is a restart: `main` starts tiler again once this instance is gone.
pub static RESTART: AtomicBool = AtomicBool::new(false);

fn modified(path: std::path::PathBuf) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Reads settings.json, creating it with the defaults on first run. Fails with the line that cannot be parsed.
fn load_settings() -> Result<Settings, usize> {
    let path = settings::path();
    if !path.exists() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&path, settings::default_json());
    }
    match std::fs::read_to_string(&path) {
        Ok(text) => Settings::parse(&text).map_err(|error| {
            crate::info!("settings.json: {error}");
            error.line()
        }),
        // Unreadable (e.g. no profile): run on defaults.
        Err(_) => Ok(Settings::default()),
    }
}

fn headline(text: impl Into<String>) -> Vec<ToastRow> {
    vec![(String::new(), text.into())]
}

/// What the start-up message teaches: how to give a command, and what dragging a window does.
pub(crate) fn startup_rows(settings: &Settings) -> Vec<ToastRow> {
    let hotkey = settings.activation_hotkey.as_ref().map(keys::keys_label).or(settings.activate_on_caps_lock.then(|| "Caps Lock".to_string()));
    let mut rows = headline("Tiler is running");
    rows.push(match hotkey {
        Some(hotkey) => (hotkey, "then a command key".into()),
        // Without one, the keys page of the settings is where to give it one.
        None => ("Tray icon".into(), "click it, then set a hotkey on the keys page".into()),
    });
    rows.push(("Drag".into(), "a window onto another to swap, onto an edge to go beside it".into()));
    rows.push(("Shift + drag".into(), "moves its whole row or column".into()));
    rows
}

/// What the pop-up after the hotkey shows, as the settings ask for it: the prompt, the commands under
/// it (those `available`), both, or nothing at all. Without the prompt the commands start at the top.
pub(crate) fn activation_rows(settings: &Settings, available: &[Action]) -> Option<Vec<ToastRow>> {
    let mut rows = headline(if settings.show_command_prompt { "Press a command key..." } else { "" });
    if settings.show_context_hints {
        rows.extend(command_rows(&settings.keybindings, available));
    }
    (rows.len() > 1 || settings.show_command_prompt).then_some(rows)
}

/// The commands that can be used now, as the command list shows them: in the order of the keys
/// page, cancel last. Commands that go together are one row where their keys follow one pattern:
/// the four directions on the arrow keys, the numbered ones (of those there are) on keys in a row,
/// each way of resizing on a pair. A family whose keys were made to differ is listed one by one.
pub(crate) fn command_rows(bindings: &[(Action, Option<Keybinding>)], available: &[Action]) -> Vec<ToastRow> {
    use crate::tree::Direction::*;
    use Action::*;
    enum Pattern {
        Arrows,
        Numbers,
        Pair,
    }
    const ARROWS: [Key; 4] = [0x25, 0x26, 0x27, 0x28]; // in the order of `ways`
    let ways = [Left, Up, Right, Down];
    let numbered = |of: fn(usize) -> Action| (0..9).map(of).collect::<Vec<_>>();
    let families = [
        (ways.map(MoveFocus).to_vec(), Pattern::Arrows, "Move focus"),
        (ways.map(Move).to_vec(), Pattern::Arrows, "Move window"),
        (ways.map(Swap).to_vec(), Pattern::Arrows, "Swap with the window beside it"),
        (vec![DecreaseWidth, IncreaseWidth], Pattern::Pair, "Make window narrower / wider"),
        (vec![DecreaseHeight, IncreaseHeight], Pattern::Pair, "Make window shorter / taller"),
        (numbered(SwitchToDesktop), Pattern::Numbers, "Switch to desktop"),
        (numbered(MoveToDesktop), Pattern::Numbers, "Move window to desktop"),
        (numbered(SwitchToDisplay), Pattern::Numbers, "Switch to display"),
        (numbered(MoveToDisplay), Pattern::Numbers, "Move window to display"),
    ];
    let bound = |action: &Action| bindings.iter().find(|(a, _)| a == action)?.1.as_ref().filter(|_| available.contains(action)).map(|b| &b.keys);
    // The modifiers of a binding, and the one other key it needs.
    let split = |keys: &BTreeSet<Key>| {
        let (modifiers, others): (Vec<Key>, Vec<Key>) = keys.iter().map(|&k| keys::normalize(k)).partition(|&k| keys::is_modifier(k));
        (others.len() == 1).then(|| (modifiers.into_iter().collect::<BTreeSet<Key>>(), others[0]))
    };
    // A digit or a function key: what numbers go on.
    let row = |key: Key| if (0x30..=0x39).contains(&key) { 1 } else if (0x70..=0x87).contains(&key) { 2 } else { 0 };
    // The keys of a family's one row, if its members that can be used (two at least) follow its pattern.
    let collapsed = |(members, pattern, _): &(Vec<Action>, Pattern, &str)| -> Option<String> {
        let used = members.iter().enumerate().filter_map(|(i, a)| bound(a).map(|keys| Some((i, split(keys)?)))).collect::<Option<Vec<_>>>()?;
        let (&(first, (ref modifiers, key)), &(_, (_, last))) = (used.first()?, used.last()?);
        if used.len() < 2 || used.iter().any(|(_, (m, _))| m != modifiers) {
            return None;
        }
        let prefix = if modifiers.is_empty() { String::new() } else { keys::keys_label(modifiers) + " + " };
        let follows = |&(i, (_, k)): &(usize, (BTreeSet<Key>, Key))| match pattern {
            Pattern::Arrows => k == ARROWS[i],
            Pattern::Numbers => k == key + (i - first) as Key && row(key) != 0 && row(key) == row(last),
            Pattern::Pair => true,
        };
        used.iter().all(follows).then(|| match pattern {
            Pattern::Arrows => prefix + "Arrows",
            Pattern::Numbers => format!("{prefix}{} - {}", keys::key_label(key), keys::key_label(last)),
            Pattern::Pair => format!("{prefix}{} / {}", keys::key_label(key), keys::key_label(last)),
        })
    };
    let rows: Vec<Option<ToastRow>> = families.iter().map(|family| collapsed(family).map(|keys| (keys, family.2.to_string()))).collect();
    let mut shown = vec![false; families.len()];
    let mut order: Vec<Action> = Action::all().iter().map(|info| info.action).collect();
    order.sort_by_key(|&a| if a == Cancel { usize::MAX } else { a.section() });
    let mut out = Vec::new();
    for action in order {
        match families.iter().position(|family| family.0.contains(&action)).filter(|&f| rows[f].is_some()) {
            // The family's row where its first member would be, and nothing for the others.
            Some(family) => out.extend(rows[family].clone().filter(|_| !std::mem::replace(&mut shown[family], true))),
            None => out.extend(bound(&action).map(|keys| (keys::keys_label(keys), action.label().to_string()))),
        }
    }
    out
}

pub struct App {
    world: World,
    services: Vec<Service>,
    settings: Settings,
    settings_modified: Option<SystemTime>,
    theme_modified: Option<SystemTime>,
    layout_modified: Option<SystemTime>,
    prev_desktop: Option<DesktopId>,
    prev_display: Option<String>,
    current_display: Option<String>,
    overlay: Overlay,
    theme: Option<Theme>,
    /// The accent colour and whether the taskbar is light, as the icon was last drawn for them.
    icon_look: Option<(u32, bool)>,
    overlay_dirty: bool,
    /// The focus outline or drop preview, and the cards (every tile while dragging, where the others
    /// go), as they are drawn right now. Each keeps its place for as long as it lasts: by its place the
    /// overlay knows an outline from one frame to the next, and one that changed places would be taken
    /// down and put up again, which flickers.
    highlight: Option<Glide>,
    cards: Vec<Option<Glide>>,
    /// Runs while the outlines are on their way.
    outline_clock: Clock,
    config: Option<ConfigWindow>,
    /// The activation hotkey was pressed and no command has arrived yet.
    command_pending: bool,
    /// A drag from anywhere in progress: the window, where in it the cursor grabbed, and where the window was then.
    drag: Option<(WindowId, i32, i32, Rect)>,
    frame_timer: bool,
    /// Whether tiled geometry/membership changed since we last pushed grips and square corners.
    tiling_changed: bool,
    /// Cached `keys::watch_shift` state so `settle()` avoids locking the input mutex on idle frames.
    watching_shift: bool,
    /// True while a drop preview is waiting for the 150 ms settle window before showing affected windows.
    waiting_affected: bool,
    /// Whether the poll currently runs at the busy rate, and until when it should.
    tick_busy: bool,
    busy_until: Instant,
}

impl App {
    pub fn new() -> App {
        // The first start, which makes the file, opens the tour in place of the reminder of the hotkey.
        let first = !settings::path().exists();
        let loaded = load_settings();
        let first = first && settings::path().exists();
        let mut app = App {
            world: World::new(),
            services: Vec::new(),
            settings: loaded.clone().unwrap_or_default(),
            settings_modified: modified(settings::path()),
            theme_modified: None,
            layout_modified: None,
            prev_desktop: None,
            prev_display: None,
            current_display: None,
            overlay: Overlay::new(),
            theme: None,
            icon_look: None,
            overlay_dirty: true,
            highlight: None,
            cards: Vec::new(),
            outline_clock: Clock::default(),
            config: None,
            command_pending: false,
            drag: None,
            frame_timer: false,
            tiling_changed: true,
            watching_shift: false,
            waiting_affected: false,
            tick_busy: false,
            busy_until: Instant::now(),
        };
        app.apply_settings();
        app.show_tiling();
        app.stay_alert();
        if app.settings.notify_virtual_desktop_service_incompatibility && !app.world.vd.can_switch() {
            app.toast(headline(TilingError::CannotSwitchDesktops.text()), 2 * TOAST_MS);
        } else if app.settings.show_startup_window && !first {
            app.toast(startup_rows(&app.settings), 2 * TOAST_MS);
        }
        if first {
            app.open_settings();
            app.config.iter_mut().for_each(ConfigWindow::show_tour);
        }
        if let Err(line) = loaded {
            app.fail(&format!("settings.json has an error near line {line}, so tiler is using the defaults until it's fixed"));
        }
        app
    }

    /// Something is going on: poll at the busy rate for a while.
    fn stay_alert(&mut self) {
        self.busy_until = Instant::now() + BUSY_PERIOD;
        if !std::mem::replace(&mut self.tick_busy, true) {
            platform::set_timer(Timer::Tick, Some(TICK_BUSY_MS));
        }
    }

    /// Pushes the current settings to everything that depends on them.
    fn apply_settings(&mut self) {
        // With the command list on screen there is more to read before choosing.
        let timeout = if self.settings.show_context_hints { 3 * keys::COMMAND_TIMEOUT } else { keys::COMMAND_TIMEOUT };
        keys::configure(self.settings.hotkeys(), timeout, self.settings.drag_modifier.clone());
        for service in &mut self.services {
            service.apply_settings(&mut self.world, &self.settings);
        }
        self.layout_modified = modified(layout::path(&self.settings.layout));
        self.sync_displays();
        self.reload_theme();
        self.tiling_changed = true;
    }

    /// Rebuilds the theme from the system colours and its style sheet.
    fn reload_theme(&mut self) {
        // The system look follows the system: accent, and light or dark.
        let (dark, accent) = (win::is_dark_mode(), theme::accent_of(&self.settings, win::accent_color()));
        let mut theme = Theme::from_settings(&self.settings, accent, dark, theme::rounded(&self.settings, win::has_rounded_corners()));
        let sheet = theme::path(&self.settings.theme);
        self.theme_modified = modified(sheet.clone());
        if let Ok(css) = std::fs::read_to_string(sheet) {
            theme.apply_css(&css);
        }
        // What is painted without the theme at hand, the settings window and the icon, takes its palette.
        ink::set(&theme.palette);
        platform::set_menu_dark(!ink::light(theme.palette.background));
        // The icon is drawn in the accent colour, to stand out on the taskbar as that is now.
        let icon_look = Some((ink::accent(), win::is_taskbar_light()));
        if self.icon_look != icon_look {
            self.icon_look = icon_look;
            platform::refresh_icon();
        }
        // Only when something changed: the overlay starts over with a new theme.
        if self.theme.as_ref() != Some(&theme) {
            self.overlay.set_theme(theme.clone());
            self.theme = Some(theme);
            self.overlay_dirty = true;
        }
    }

    /// The display the user is working on.
    fn active_display(&self) -> Option<Display> {
        self.display_named(self.current_display.clone()).or(self.world.primary_display().cloned())
    }

    /// Shows a headline (and optional rows) on the display in use for `ms` milliseconds.
    fn toast(&mut self, rows: Vec<ToastRow>, ms: u32) {
        // Lower case throughout, like the settings window.
        let rows = rows.into_iter().map(|(keys, text)| (keys.to_lowercase(), text.to_lowercase())).collect();
        if let Some(display) = self.active_display() {
            self.overlay.show_toast(rows, display.work_area, display.scaling);
            platform::set_timer(Timer::Toast, Some(ms));
        }
    }

    fn hide_toast(&mut self) {
        platform::set_timer(Timer::Toast, None);
        self.overlay.hide_toast();
    }

    fn beep(&self) {
        if self.settings.sound_on_failure {
            win::beep();
        }
    }

    fn fail(&mut self, message: &str) {
        self.beep();
        self.toast(headline(message), TOAST_MS);
    }

    /// Redraws the outlines if anything may have changed.
    fn update_overlay(&mut self) {
        let (true, Some(theme)) = (std::mem::take(&mut self.overlay_dirty), &self.theme) else { return };
        let w = &self.world;
        let force = self.command_pending && self.settings.show_focus_during_action;
        let width = theme.focus_border_width;
        let grown = |r: Rect, by: i32| Rect::new(r.left - by, r.top - by, r.right + by, r.bottom + by);
        // Two things that must not be mistaken for each other: the place a dragged window would take is a
        // tinted card, and the focus outline runs around the outside of the window, where it covers nothing.
        // A tile has the corners windows usually have here; the outline has those of its own window.
        let tile_radius = theme.focus_radius.unwrap_or(if theme::rounded(&self.settings, win::has_rounded_corners()) { 8 } else { 0 });
        let card = |r: Rect, width: i32, fill: u8, scale: f64| {
            let inset = (4.0 * scale) as i32;
            Frame { rect: grown(r, -inset), color: theme.preview_border, width, radius: tile_radius, fill, opacity: 255, icon: None, scale }
        };
        let mut wanted: Vec<Frame> = Vec::new();
        // Faint, while something is dragged: the tiles as they are.
        if self.settings.show_tiles {
            for s in &self.services {
                let scale = s.display.scaling;
                wanted.extend(s.tiles(w).into_iter().map(|r| Frame { opacity: 96, ..card(r, 1, 0, scale) }));
            }
        }
        // Where the drop would send the windows it displaces, each card with the icon of its window: in
        // a neutral colour, so that the accent stays with the window that is held.
        for s in &self.services {
            let scale = s.display.scaling;
            for &(r, window) in s.affected(self.settings.show_affected_windows) {
                wanted.push(Frame { rect: r, color: theme.palette.muted, icon: Some(window), ..card(r, 1, 40, scale) });
            }
            for &(r, window) in s.carried() {
                wanted.push(Frame { rect: r, icon: Some(window), ..card(r, width, 64, scale) });
            }
        }
        let highlight = self.services.iter().find_map(|s| {
            let rect = s.highlight(w, force)?;
            let scale = s.display.scaling;
            if s.preview.is_some() {
                // Edge to edge where the window will be: an outline that is a little off looks like a mistake.
                return Some(Frame { rect, icon: s.shown.window, ..card(rect, width, 64, scale) });
            }
            // It runs outside the window, so its corners are wider by its thickness; square ones stay square.
            let radius = theme.focus_radius.or(w.focused.map(win::corner_radius)).filter(|&r| r > 0).map_or(0, |r| r + width);
            Some(Frame { rect: grown(rect, ((width as f64 * scale) as i32).max(1)), color: theme.focus_border, width, radius, fill: 0, opacity: 255, icon: None, scale })
        });
        // These are where the outlines should be; `step_outlines` takes them there. Cards fade in and
        // out in place, while the one highlight travels (and turns from outline into card and back).
        for glide in self.cards.iter_mut().flatten() {
            glide.leaving = !wanted.contains(&glide.target);
        }
        for card in wanted {
            if !self.cards.iter().flatten().any(|glide| glide.target == card) {
                match self.cards.iter_mut().find(|entry| entry.is_none()) {
                    Some(empty) => *empty = Some(Glide::new(card)),
                    None => self.cards.push(Some(Glide::new(card))),
                }
            }
        }
        match (&mut self.highlight, highlight) {
            (Some(glide), Some(target)) => (glide.target, glide.leaving) = (target, false),
            (Some(glide), None) => glide.leaving = true,
            (none, target) => *none = target.map(Glide::new),
        }
        // Under way, they are drawn with the frames, right after the screen was composed: all the
        // windows of an outline then change in one picture, and none of them is drawn twice in it.
        if !self.outline_clock.is_running() {
            self.step_outlines();
        }
    }

    /// Draws the outlines one frame further along their way.
    fn step_outlines(&mut self) {
        // Just set in motion, the first step is no step at all: the frame timer takes it from there.
        let seconds = if self.settings.animate_window_movement { self.outline_clock.tick() } else { f64::INFINITY };
        let mut arrived = true;
        for glide in self.cards.iter_mut().flatten().chain(&mut self.highlight) {
            arrived &= glide.step(seconds);
        }
        // One that is gone leaves its place in the list empty; the others stay where they are.
        for entry in self.cards.iter_mut().chain([&mut self.highlight]) {
            entry.take_if(|glide| glide.is_gone());
        }
        while self.cards.last().is_some_and(Option::is_none) {
            self.cards.pop();
        }
        let frames = [&self.highlight].into_iter().chain(&self.cards).map(|glide| glide.as_ref().map_or(Frame::default(), Glide::frame)).collect();
        self.overlay.set_frames(frames, self.world.primary_display().map_or(1.0, |d| d.scaling));
        if arrived {
            self.outline_clock.stop();
        }
    }

    /// One tiling service per display (or only for the primary one without multi-monitor support).
    fn sync_displays(&mut self) {
        let wanted: Vec<Display> = if self.settings.multi_monitor_support {
            self.world.displays.clone()
        } else {
            self.world.primary_display().cloned().into_iter().collect()
        };
        let active = self.services.first().is_none_or(|s| s.active);
        let (kept, removed): (Vec<Service>, Vec<Service>) =
            std::mem::take(&mut self.services).into_iter().partition(|s| wanted.iter().any(|d| d.name == s.display.name));
        self.services = kept;
        for mut service in removed {
            service.stop(&mut self.world);
        }
        for display in wanted {
            match self.services.iter_mut().find(|s| s.display.name == display.name) {
                Some(service) => service.set_display(display),
                None => {
                    let mut service = Service::new(&mut self.world, display, &self.settings);
                    if active {
                        service.start();
                    }
                    self.services.push(service);
                }
            }
        }
    }

    fn reload_settings(&mut self) {
        let changed = modified(settings::path());
        if changed == self.settings_modified {
            return;
        }
        self.settings_modified = changed;
        match load_settings() {
            Ok(settings) if settings != self.settings => {
                crate::info!("settings.json changed");
                if let Some(config) = &mut self.config {
                    config.reload(&settings);
                }
                self.settings = settings;
                self.apply_settings();
            }
            Ok(_) => {}
            Err(line) => self.fail(&format!("settings.json has an error near line {line}, so tiler is keeping your previous settings")),
        }
    }

    /// The safety net: some changes (window styles, files) raise no events.
    fn tick(&mut self) {
        self.world.refresh();
        self.reload_settings();
        if modified(theme::path(&self.settings.theme)) != self.theme_modified {
            self.reload_theme();
        }
        // The rules of the layout were edited outside the settings window.
        let rules = modified(layout::path(&self.settings.layout));
        if rules != self.layout_modified {
            self.layout_modified = rules;
            self.services.iter_mut().for_each(Service::reload_layout);
        }
        // A drop preview that has stayed put for a moment shows more (see `Service::affected`), and no event says when.
        self.overlay_dirty |= self.services.iter().any(|s| s.preview.is_some());
        for service in &mut self.services {
            if service.discover_windows(&mut self.world) {
                service.refresh(&mut self.world);
            }
        }
        if self.tick_busy && Instant::now() > self.busy_until && self.world.events.is_empty() {
            self.tick_busy = false;
            platform::set_timer(Timer::Tick, Some(TICK_IDLE_MS));
        }
    }

    fn on_input(&mut self, event: HookEvent) {
        match event {
            HookEvent::Direct(action) => self.execute(action),
            HookEvent::Activated => self.on_activated(),
            HookEvent::Command(keys) => {
                self.hide_toast();
                self.command_pending = false;
                self.overlay_dirty = true;
                self.on_command(keys);
            }
            HookEvent::Cancelled => {
                if self.command_pending {
                    self.hide_toast();
                    self.command_pending = false;
                    self.overlay_dirty = true;
                }
            }
            HookEvent::Captured(keys) => {
                if let Some(outcome) = self.config.as_mut().map(|config| config.on_captured(keys)) {
                    self.on_config(outcome);
                }
            }
            HookEvent::Shift(down) => {
                let cursor = win::cursor();
                let dragging_owner = self.services.iter().position(|s| s.is_dragging() && s.shown.window.is_some_and(|h| s.has_window(h)) || s.is_dragging() && self.world.focused.is_some_and(|h| s.has_window(h)));
                for (i, service) in self.services.iter_mut().enumerate() {
                    self.overlay_dirty |= service.review_drag(&self.world, down, cursor, dragging_owner.is_some_and(|o| o != i));
                }
            }
            HookEvent::DragStart(x, y) => self.begin_drag(Point::new(x, y)),
            HookEvent::SeamStart(hwnd, edges, at) => _ = self.services.iter_mut().any(|service| service.grab_seam(hwnd, edges, at)),
            HookEvent::DragEnd => {
                if let Some((hwnd, ..)) = self.drag.take() {
                    self.world.events.push_back(Event::MoveSizeEnd(hwnd));
                }
                let cursor = win::cursor();
                self.services.iter_mut().for_each(|service| service.let_go_seam(&mut self.world, Some(cursor)));
            }
            // Esc: the window goes back to where it was grabbed, which says that nothing is dropped
            // (see `Service::move_size_end`). The button comes up later, and ends nothing then.
            HookEvent::DragCancel => {
                if let Some((hwnd, _, _, from)) = self.drag.take() {
                    self.world.set_position(hwnd, from, false);
                    self.world.events.push_back(Event::MoveSizeEnd(hwnd));
                }
                self.services.iter_mut().for_each(|service| service.let_go_seam(&mut self.world, None));
            }
        }
    }

    /// Whether tiling is on, as the main display has it (showing the desktop pauses only its own display).
    fn tiling(&self) -> bool {
        self.services.iter().find(|s| s.display.primary).or(self.services.first()).is_some_and(|s| s.active)
    }

    /// Syncs tray tooltip, paused icon state, and OS snap suppression with whether tiling is active.
    fn show_tiling(&self) {
        let active = self.tiling();
        platform::set_tray_tooltip(if active { "tiler" } else { "tiler: tiling paused" });
        platform::set_tray_paused(!active);
        platform::set_tiling_active(active);
    }

    /// Returns false to exit.
    fn tray_menu(&mut self) -> bool {
        let active = self.tiling();
        let admin = settings::administrator_mode();
        let mut items: Vec<MenuItem> = vec![
            Some((MENU_SETTINGS, "Settings...", false, true)),
            Some((MENU_TOGGLE, if active { "Pause tiling" } else { "Resume tiling" }, false, true)),
            Some((MENU_RETILE, "Tile this desktop again", false, active)),
        ];
        if platform::CAPABILITIES.elevation {
            items.push(Some((MENU_ADMIN, "Run as administrator", admin.exists(), true)));
        }
        items.extend([
            None,
            Some((MENU_SETTINGS_FILE, "Open settings.json", false, true)),
            Some((MENU_THEMES, "Open themes folder", false, true)),
            Some((MENU_LOG, "Open log", false, true)),
            Some((MENU_ABOUT, "About", false, true)),
            None,
            Some((MENU_EXIT, "Quit tiler", false, true)),
        ]);
        match platform::popup_menu(&items) {
            MENU_TOGGLE => self.execute(Action::ToggleTiling),
            MENU_RETILE => self.execute(Action::RetileDesktop),
            MENU_SETTINGS => self.open_settings(),
            MENU_SETTINGS_FILE => platform::open_path(&settings::path()),
            MENU_THEMES => {
                // one style sheet for each theme
                let folder = theme::dir();
                let _ = std::fs::create_dir_all(&folder);
                platform::open_path(&folder);
            }
            MENU_LOG => platform::open_path(&settings::path().with_file_name("tiler.log")),
            MENU_ABOUT => {
                self.open_settings();
                if let Some(config) = &mut self.config {
                    config.show_about();
                }
            }
            MENU_ADMIN => {
                // The file is the setting, and `main` reads it when tiler starts: start again.
                match if admin.exists() { std::fs::remove_file(&admin) } else { std::fs::write(&admin, "") } {
                    Ok(()) => {
                        RESTART.store(true, Ordering::Relaxed);
                        return false;
                    }
                    Err(error) => self.fail(&format!("Couldn't change administrator mode: {error}")),
                }
            }
            MENU_EXIT => return false,
            _ => {}
        }
        true
    }

    /// The activation hotkey was pressed: say so, and list what can be done, as far as the settings
    /// ask for either. What was showing goes all the same: it is about what was before.
    fn on_activated(&mut self) {
        self.command_pending = true;
        self.overlay_dirty = true;
        // With the list there is more to read before choosing (see `apply_settings`).
        let ms = keys::COMMAND_TIMEOUT.as_millis() as u32 * if self.settings.show_context_hints { 3 } else { 1 };
        match activation_rows(&self.settings, &self.available_actions()) {
            Some(rows) => self.toast(rows, ms),
            None => self.hide_toast(),
        }
    }

    /// The commands that would do something now: those of the display in use, and those that go
    /// to another desktop or display that is there.
    fn available_actions(&self) -> Vec<Action> {
        use Action::*;
        let mut out = self.active_service().map(|i| self.services[i].available_actions(&self.world)).unwrap_or_default();
        let focused = self.world.focused.is_some();
        let mut add = |switch: Action, move_to: Action| {
            out.push(switch);
            out.extend(focused.then_some(move_to));
        };
        let desktops = self.world.vd.ordered().len();
        if desktops > 1 {
            let there = [(SwitchToPreviousDesktop, MoveToPreviousDesktop, self.previous_desktop()), (SwitchToLeftDesktop, MoveToLeftDesktop, self.desktop_at(-1)), (SwitchToRightDesktop, MoveToRightDesktop, self.desktop_at(1))];
            there.into_iter().filter(|there| there.2.is_some()).for_each(|(switch, move_to, _)| add(switch, move_to));
            (0..desktops).for_each(|i| add(SwitchToDesktop(i), MoveToDesktop(i)));
        }
        let displays = self.world.displays.len();
        if displays > 1 {
            if self.display_named(self.prev_display.clone()).is_some() {
                add(SwitchToPreviousDisplay, MoveToPreviousDisplay);
            }
            (0..displays).for_each(|i| add(SwitchToDisplay(i), MoveToDisplay(i)));
        }
        out
    }

    /// The left button went down with the drag keys held: grab the window under the cursor.
    fn begin_drag(&mut self, pt: Point) {
        let w = &self.world;
        let under_cursor = |h: &WindowId| w.windows.get(h).is_some_and(|x| x.state != WinState::Minimized && x.position.contains(pt));
        let Some(hwnd) = win::top_level_windows().into_iter().find(|h| under_cursor(h) && w.vd.has_window(w.vd.current, *h)) else { return };
        if self.world.state(hwnd) != WinState::Restored {
            self.world.set_state(hwnd, WinState::Restored);
        }
        // Ctrl focuses it too, unless Ctrl is one of the drag keys.
        if self.settings.modifier_move_window_auto_focus || win::is_ctrl_down() && !self.settings.drag_modifier.contains(&keys::LCTRL) {
            win::force_activate(hwnd);
        }
        let position = self.world.position(hwnd);
        self.drag = Some((hwnd, pt.x - position.left, pt.y - position.top, position));
        self.world.begin_move_size(hwnd);
    }

    /// Something happened in the settings window.
    fn on_ui(&mut self, event: UiEvent) {
        self.overlay_dirty = true;
        match event {
            UiEvent::Config(event) => {
                if let Some(outcome) = self.config.as_mut().map(|config| config.on_event(event)) {
                    self.on_config(outcome);
                }
            }
        }
    }

    /// The settings window changed something (it saves by itself) or wants to go away.
    fn on_config(&mut self, outcome: ConfigOutcome) {
        match outcome {
            ConfigOutcome::Nothing => {}
            ConfigOutcome::Close => self.config = None,
            ConfigOutcome::Saved { settings, close } => {
                if close {
                    self.config = None;
                }
                self.settings = *settings;
                self.settings_modified = modified(settings::path());
                self.apply_settings();
            }
        }
    }

    fn open_settings(&mut self) {
        match &self.config {
            Some(config) => config.focus(),
            None => self.config = Some(ConfigWindow::open(&self.settings, self.world.primary_display().map_or(1.0, |d| d.scaling))),
        }
    }

    // ---- commands ----

    /// The keys pressed after the activation hotkey.
    fn on_command(&mut self, pressed: BTreeSet<Key>) {
        if let Some(action) = self.settings.command(&pressed) {
            return self.execute(action);
        }
        // Alt+Shift and friends switch the keyboard layout; that is not a mistyped command.
        let is_layout_switch = pressed.len() == 2 && pressed.contains(&keys::LALT);
        if !is_layout_switch {
            self.fail(&format!("{} isn't assigned to anything", keys::keys_label(&pressed)));
        }
    }

    fn execute(&mut self, action: Action) {
        crate::debug!("Executing {action:?}");
        if let Err(reason) = self.try_execute(action) {
            // Commands work on the focused tiled window: a window that floats can have the focus.
            let reason = if reason == TilingError::MissingTarget && self.world.focused.is_some() { TilingError::NotTiled } else { reason };
            self.fail(reason.text());
        }
        // Pausing, or showing the desktop, which pauses its display: the tray icon says which it is now.
        if matches!(action, Action::ToggleTiling | Action::ShowDesktop) {
            self.show_tiling();
        }
        self.tiling_changed = true;
        self.overlay_dirty = true;
    }

    /// The service of the display the focused window is on.
    fn active_service(&self) -> Option<usize> {
        let focused_center = self.world.focused.map(|h| self.world.position(h).center());
        let by_focus = focused_center.and_then(|c| self.services.iter().position(|s| s.display.bounds.contains(c)));
        by_focus.or_else(|| self.services.iter().position(|s| s.display.primary)).or((!self.services.is_empty()).then_some(0))
    }

    fn try_execute(&mut self, action: Action) -> Result<(), TilingError> {
        use Action::*;
        let active = self.active_service().ok_or(TilingError::NoDisplay)?;
        let (w, service) = (&mut self.world, &mut self.services[active]);
        // What works on tiles (the first sections of the keys page) changes nothing while tiling is paused.
        if !service.active && action.section() <= 4 && !matches!(action, Cancel | ShowDesktop | ToggleTiling) {
            return Err(TilingError::Paused);
        }
        match action {
            Cancel => Ok(()),
            OpenNextBeside | OpenNextBelow => {
                let along = if matches!(action, OpenNextBeside) { Orientation::Horizontal } else { Orientation::Vertical };
                let told = service.open_next(w, along)?;
                self.toast(headline(told), TOAST_MS);
                Ok(())
            }
            MoveOutOfGroup => service.move_out_of_group(w),
            ToggleFloating => service.float(w),
            SnapLeft => service.snap_focused(w, layout::Area::Left),
            SnapRight => service.snap_focused(w, layout::Area::Right),
            Move(direction) => service.move_window(w, direction),
            Swap(direction) => service.swap_focus(w, direction),
            IncreaseWidth => service.resize(w, Orientation::Horizontal, RESIZE_DISPLAY_PERCENTAGE),
            DecreaseWidth => service.resize(w, Orientation::Horizontal, -RESIZE_DISPLAY_PERCENTAGE),
            IncreaseHeight => service.resize(w, Orientation::Vertical, RESIZE_DISPLAY_PERCENTAGE),
            DecreaseHeight => service.resize(w, Orientation::Vertical, -RESIZE_DISPLAY_PERCENTAGE),
            ShowDesktop => service.toggle_desktop(w),
            NextGrid => {
                let split = service.next_grid(w);
                self.toast(headline(split), TOAST_MS);
                Ok(())
            }
            MoveFocus(direction) => self.move_focus(active, direction),
            RetileDesktop => {
                self.services.iter_mut().for_each(|service| service.retile(&mut self.world));
                Ok(())
            }
            ToggleTiling => {
                let active = self.tiling();
                for service in &mut self.services {
                    if active {
                        service.stop(&mut self.world);
                    } else {
                        service.start();
                        service.refresh(&mut self.world); // windows changed while it was not looking
                    }
                }
                self.toast(headline(if active { "Tiling paused" } else { "Tiling resumed" }), TOAST_MS / 2);
                Ok(())
            }
            SwitchToPreviousDesktop => self.switch_to_desktop(self.previous_desktop(), TilingError::NoPreviousDesktop),
            SwitchToLeftDesktop => self.switch_to_desktop(self.desktop_at(-1), TilingError::NoDesktopThatWay),
            SwitchToRightDesktop => self.switch_to_desktop(self.desktop_at(1), TilingError::NoDesktopThatWay),
            SwitchToDesktop(index) => self.switch_to_desktop(self.world.vd.ordered().get(index).copied(), TilingError::NoSuchDesktop),
            MoveToPreviousDesktop => self.move_to_desktop(self.previous_desktop(), TilingError::NoPreviousDesktop),
            MoveToLeftDesktop => self.move_to_desktop(self.desktop_at(-1), TilingError::NoDesktopThatWay),
            MoveToRightDesktop => self.move_to_desktop(self.desktop_at(1), TilingError::NoDesktopThatWay),
            MoveToDesktop(index) => self.move_to_desktop(self.world.vd.ordered().get(index).copied(), TilingError::NoSuchDesktop),
            SwitchToPreviousDisplay => self.switch_to_display(self.display_named(self.prev_display.clone()), TilingError::NoPreviousDisplay),
            SwitchToDisplay(index) => self.switch_to_display(self.world.displays.get(index).cloned(), TilingError::NoSuchDisplay),
            MoveToPreviousDisplay => self.move_to_display(self.display_named(self.prev_display.clone()), TilingError::NoPreviousDisplay),
            MoveToDisplay(index) => self.move_to_display(self.world.displays.get(index).cloned(), TilingError::NoSuchDisplay),
        }
    }

    fn refresh_all(&mut self) {
        for service in &mut self.services {
            service.refresh(&mut self.world);
        }
    }

    /// Moves focus within the display, or on to the nearest display in that direction.
    fn move_focus(&mut self, active: usize, direction: Direction) -> Result<(), TilingError> {
        let w = &mut self.world;
        if self.services[active].can_move_focus(w, direction) {
            return self.services[active].move_focus(w, direction);
        }
        let from = self.services[active].display.bounds.center();
        let distance = |s: &&Service| {
            let to = s.display.bounds.center();
            let in_direction = match direction {
                Direction::Left => to.x < from.x,
                Direction::Right => to.x > from.x,
                Direction::Up => to.y < from.y,
                Direction::Down => to.y > from.y,
            };
            in_direction.then(|| (from.x - to.x) as i64 * (from.x - to.x) as i64 + (from.y - to.y) as i64 * (from.y - to.y) as i64)
        };
        let target = self.services.iter().filter(|s| distance(s).is_some()).min_by_key(distance).ok_or(TilingError::MissingAdjacentWindow)?;
        let focused = self.services[active].focused_window(w).ok_or(TilingError::MissingTarget)?;
        let closest = target.find_closest(w, w.position(focused).center()).ok_or(TilingError::MissingAdjacentWindow)?;
        win::force_activate(closest);
        Ok(())
    }

    /// The desktop `offset` places away from the current one.
    fn desktop_at(&self, offset: isize) -> Option<DesktopId> {
        let desktops = self.world.vd.ordered();
        let current = desktops.iter().position(|&d| d == self.world.vd.current)?;
        desktops.get(current.checked_add_signed(offset)?).copied()
    }

    /// The desktop that was in use before this one, while it is still there.
    fn previous_desktop(&self) -> Option<DesktopId> {
        self.prev_desktop.filter(|desktop| self.world.vd.ordered().contains(desktop))
    }

    /// The desktop a command asks for, or why there is none: `missing`, where desktops can be switched at all.
    fn desktop(&self, found: Option<DesktopId>, missing: TilingError) -> Result<DesktopId, TilingError> {
        if !self.world.vd.can_switch() {
            return Err(TilingError::CannotSwitchDesktops);
        }
        found.ok_or(missing)
    }

    fn switch_to_desktop(&mut self, desktop: Option<DesktopId>, missing: TilingError) -> Result<(), TilingError> {
        let desktop = self.desktop(desktop, missing)?;
        self.world.vd.switch_to(desktop).then_some(()).ok_or(TilingError::DesktopSwitchFailed)
    }

    fn move_to_desktop(&mut self, desktop: Option<DesktopId>, missing: TilingError) -> Result<(), TilingError> {
        let (desktop, hwnd) = (self.desktop(desktop, missing)?, self.world.focused.ok_or(TilingError::MissingTarget)?);
        if self.world.vd.has_window(desktop, hwnd) {
            return Err(TilingError::AlreadyOnDesktop);
        }
        if !self.world.vd.move_window(hwnd, desktop) {
            return Err(TilingError::DesktopMoveFailed);
        }
        self.refresh_all();
        let number = self.world.vd.ordered().iter().position(|&d| d == desktop).map_or(0, |i| i + 1);
        self.toast(headline(format!("Moved to desktop {number}")), TOAST_MS / 2);
        Ok(())
    }

    fn display_named(&self, name: Option<String>) -> Option<Display> {
        self.world.displays.iter().find(|d| Some(&d.name) == name.as_ref()).cloned()
    }

    fn set_current_display(&mut self, display: &Display) {
        if self.current_display.as_ref() != Some(&display.name) {
            self.prev_display = self.current_display.replace(display.name.clone());
        }
    }

    /// The display a command asks for, or why there is none: `missing`, where there is another display at all.
    fn display(&self, found: Option<Display>, missing: TilingError) -> Result<Display, TilingError> {
        if self.world.displays.len() < 2 {
            return Err(TilingError::OnlyOneDisplay);
        }
        found.ok_or(missing)
    }

    /// Focuses the topmost window on `display`.
    fn switch_to_display(&mut self, display: Option<Display>, missing: TilingError) -> Result<(), TilingError> {
        let display = self.display(display, missing)?;
        let w = &self.world;
        let on_display = |h: &WindowId| w.windows.get(h).is_some_and(|x| x.state != WinState::Minimized && display.bounds.contains(x.position.center()));
        let top = win::top_level_windows().into_iter().find(|h| on_display(h) && w.vd.has_window(w.vd.current, *h));
        win::force_activate(top.ok_or(TilingError::NoWindowOnDisplay)?);
        self.refresh_all();
        self.set_current_display(&display);
        Ok(())
    }

    /// Moves the focused window to the centre of `display`.
    fn move_to_display(&mut self, display: Option<Display>, missing: TilingError) -> Result<(), TilingError> {
        let (display, hwnd) = (self.display(display, missing)?, self.world.focused.ok_or(TilingError::MissingTarget)?);
        let position = self.world.position(hwnd);
        if display.bounds.contains(position.center()) {
            return Err(TilingError::AlreadyOnDisplay);
        }
        if self.world.state(hwnd) != WinState::Restored {
            self.world.set_state(hwnd, WinState::Restored);
        }
        let Point { x, y } = display.bounds.center();
        self.world.set_position(hwnd, Rect::offset_and_size(x - position.width() / 2, y - position.height() / 2, position.width(), position.height()), false);
        self.refresh_all();
        self.set_current_display(&display);
        let number = self.world.displays.iter().position(|d| d.name == display.name).map_or(0, |i| i + 1);
        self.toast(headline(format!("Moved to display {number}")), TOAST_MS / 2);
        Ok(())
    }
}

impl Handler for App {
    fn handle(&mut self, msg: Msg) -> bool {
        match msg {
            Msg::Window(event) => self.world.on_window_event(event),
            Msg::Tick => self.tick(),
            Msg::ShellRestarted => {
                self.world.reconnect_desktops();
                self.show_tiling(); // the icon was put back as it is at start-up
            }
            Msg::SystemChanged => {
                self.world.refresh_displays();
                self.world.refresh();
                self.reload_theme();
                if let Some(config) = &mut self.config {
                    config.system_changed();
                }
                self.tiling_changed = true;
            }
            Msg::Frame => {
                // A move the pacing held back is applied a frame later at most, however the mouse stops.
                for service in &mut self.services {
                    self.overlay_dirty |= service.catch_up(&mut self.world);
                }
                // While another desktop (the lock screen, a secure one) has the input, the button's release
                // goes there and the hook never sees it: a drag ends where it is, as if let go.
                if !win::has_input() && keys::left_button_event(false, |_| false, 0, 0, 0).1 {
                    self.handle(Msg::Input);
                }
                // Held seams follow the cursor, all that gives way in one update a frame.
                let cursor = win::cursor();
                for service in &mut self.services {
                    if service.drag_seam(&mut self.world, cursor) {
                        self.overlay_dirty = true;
                        self.tiling_changed = true;
                    }
                }
                // Reveal displaced-window drop cards promptly once the 150 ms settle window elapses.
                let still_waiting = self.services.iter().any(|s| s.has_pending_affected(self.settings.show_affected_windows));
                if self.waiting_affected && !still_waiting {
                    self.overlay_dirty = true;
                }
                self.waiting_affected = still_waiting;
                if let Some((hwnd, dx, dy, _)) = self.drag {
                    let (cursor, position) = (win::cursor(), self.world.position(hwnd));
                    let target = Rect::offset_and_size(cursor.x - dx, cursor.y - dy, position.width(), position.height());
                    if target != position {
                        self.world.set_position(hwnd, target, false);
                    }
                }
                self.world.tick_animations();
                if self.outline_clock.is_running() {
                    self.step_outlines();
                }
                // Toasts and the settings window move on the same clock and the same curve.
                let animate = self.settings.animate_window_movement;
                self.overlay.animate(animate);
                if let Some(config) = &mut self.config {
                    config.animate(animate);
                }
            }
            Msg::ToastTimeout => {
                self.hide_toast();
                self.command_pending = false; // the hook gave up waiting at the same moment
                self.overlay_dirty = true;
            }
            Msg::Input => keys::take_events().into_iter().for_each(|event| self.on_input(event)),
            Msg::TrayClick => self.open_settings(),
            Msg::TrayMenu => return self.tray_menu(),
            Msg::Action(name) => match Action::parse(name.trim()) {
                Some(action) => self.execute(action),
                // No key is bound to it: it is what starting tiler a second time asks for.
                None if name.trim().eq_ignore_ascii_case("Settings") => self.open_settings(),
                None => self.fail(&format!("There's no command called {}: tiler --help lists them", name.trim())),
            },
            Msg::Ui(event) => self.on_ui(event),
        }
        true
    }

    /// Delivers pending events and re-tiles until everything has settled.
    fn settle(&mut self) {
        self.world.check_foreground();
        if !self.world.events.is_empty() {
            self.stay_alert();
        }
        // Bounded: windows that fight their placement must not hang us.
        for _ in 0..16 {
            while let Some(event) = self.world.events.pop_front() {
                match event {
                    Event::FocusChanged { new: Some(hwnd), .. } => {
                        let center = self.world.position(hwnd).center();
                        let display = self.world.displays.iter().find(|d| d.bounds.contains(center)).map(|d| d.name.clone());
                        if display.is_some() && display != self.current_display {
                            self.prev_display = std::mem::replace(&mut self.current_display, display);
                        }
                    }
                    Event::DesktopChanged { old } => {
                        self.prev_desktop = Some(old).filter(|&d| d != 0);
                        self.overlay.reset(); // overlay windows stay on the desktop they were created on
                    }
                    Event::DisplaysChanged => self.sync_displays(),
                    _ => {}
                }
                // Coordinate cross-monitor tiled window drags so dragging onto another display previews
                // immediately without Shift, transfers cleanly on drop, and preserves origin on Esc.
                let mut handled_cross = false;
                if let Event::MoveSizeEnd(hwnd) = event {
                    if let Some(origin) = self.services.iter().position(|s| s.has_window(hwnd)) {
                        if self.services[origin].is_dragging() && !self.services[origin].is_called_off(&self.world, hwnd) {
                            let cursor = win::cursor();
                            if let Some(target) = self.services.iter().position(|s| s.active && s.display.bounds.contains(cursor)) {
                                if target != origin && self.services[target].can_accept_drag(&self.world, hwnd) {
                                    let original = self.services[origin].release_to_other_display(hwnd);
                                    self.services[target].accept_from_other_display(&mut self.world, hwnd, cursor, original);
                                    for (i, service) in self.services.iter_mut().enumerate() {
                                        if i != origin && i != target {
                                            service.end_drag(hwnd);
                                        }
                                    }
                                    handled_cross = true;
                                }
                            }
                        }
                    }
                }
                if !handled_cross {
                    let owner = match event {
                        Event::PositionChanged { hwnd, .. } => self.services.iter().position(|s| s.has_window(hwnd)),
                        _ => None,
                    };
                    for (i, service) in self.services.iter_mut().enumerate() {
                        service.handle_event(&mut self.world, &event, owner.is_some_and(|o| o != i));
                    }
                }
                self.tiling_changed = true;
                self.overlay_dirty = true;
            }
            let dirty: Vec<&mut Service> = self.services.iter_mut().filter(|s| s.dirty).collect();
            if dirty.is_empty() {
                break;
            }
            for service in dirty {
                service.dirty = false;
                service.update_layout(&mut self.world);
            }
            self.tiling_changed = true;
        }
        if let Some(&reason) = self.world.failures.last() {
            // A window that merely does not fit where it was dropped is not worth a beep.
            if self.world.failures.drain(..).any(|reason| reason != TilingError::TargetCannotFit) {
                self.beep();
            }
            self.toast(headline(reason.text()), TOAST_MS);
        }
        if std::mem::take(&mut self.tiling_changed) {
            // Tiled windows have the square corners of snapped ones while the tiles are to look like them.
            let tiled: HashSet<WindowId> = self.services.iter().filter(|_| self.settings.native_snap).flat_map(Service::tiled).collect();
            win::square_corners(&tiled);
            // The mouse hook takes a press on a seam between tiles from what it sees here.
            keys::set_grips(self.services.iter().any(|s| s.active), self.services.iter().flat_map(|s| s.grips(&self.world)).collect());
        }
        self.overlay.cover(self.services.iter().find_map(Service::held_seam));
        self.update_overlay();
        // While a window is dragged, Shift changes what a drop does: the hook says when.
        let dragging = self.services.iter().any(Service::is_dragging);
        if dragging != self.watching_shift {
            self.watching_shift = dragging;
            keys::watch_shift(dragging);
        }
        let pending_affected = self.services.iter().any(|s| s.has_pending_affected(self.settings.show_affected_windows));
        self.waiting_affected = pending_affected;
        // The frame timer runs only while something is moving or waiting to fade in affected drop cards.
        let moving = self.drag.is_some()
            || pending_affected
            || self.services.iter().any(|s| s.held_seam().is_some())
            || self.services.iter().any(Service::is_behind)
            || self.world.is_animating()
            || self.outline_clock.is_running()
            || self.overlay.is_animating()
            || self.config.as_ref().is_some_and(|config| config.is_animating());
        if moving != self.frame_timer {
            self.frame_timer = moving;
            platform::set_timer(Timer::Frame, moving.then_some(FRAME_MS));
        }
    }

    fn shutdown(&mut self) {
        crate::info!("Exiting");
        self.config = None;
        self.overlay.reset();
        for service in &mut self.services {
            service.stop(&mut self.world);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Everything but the numbered commands of desktops and displays, and those of three desktops and two displays.
    pub(crate) fn available() -> Vec<Action> {
        use Action::*;
        let numbered = |a: &Action| matches!(a, SwitchToDesktop(_) | MoveToDesktop(_) | SwitchToDisplay(_) | MoveToDisplay(_));
        let mut out: Vec<Action> = Action::all().iter().map(|info| info.action).filter(|a| !numbered(a)).collect();
        out.extend((0..3).flat_map(|i| [SwitchToDesktop(i), MoveToDesktop(i)]));
        out.extend((0..2).flat_map(|i| [SwitchToDisplay(i), MoveToDisplay(i)]));
        out
    }

    /// The rows of the pop-up as it shows them.
    fn rows(bindings: &[(Action, Option<Keybinding>)], available: &[Action]) -> Vec<String> {
        command_rows(bindings, available).into_iter().map(|(keys, text)| format!("{keys}  {text}").to_lowercase()).collect()
    }

    /// The pop-up with the keys tiler comes with: a family of commands on a pattern of keys is one row.
    const DEFAULT: [&str; 28] = [
        "f11  pause or resume tiling", "r  tile this desktop again", "d  show desktop", "g  switch to the next grid",
        "arrows  move focus",
        "f  float or tile window", "ctrl + arrows  move window", "shift + arrows  swap with the window beside it", ",  snap window to the left half", ".  snap window to the right half",
        "h  open next window beside", "v  open next window below", "enter  take window out of its row or column",
        "[ / ]  make window narrower / wider", "; / '  make window shorter / taller",
        "q  switch to previous desktop", "z  switch to desktop on the left", "x  switch to desktop on the right", "1 - 3  switch to desktop",
        "shift + q  move window to previous desktop", "shift + z  move window to desktop on the left", "shift + x  move window to desktop on the right", "shift + 1 - 3  move window to desktop",
        "e  switch to previous display", "f1 - f2  switch to display",
        "shift + e  move window to previous display", "shift + f1 - f2  move window to display",
        "esc  cancel",
    ];

    fn rebind(bindings: &mut [(Action, Option<Keybinding>)], action: Action, keys: &[&str]) {
        let keys = keys.iter().map(|name| keys::parse_key(name).unwrap()).collect();
        bindings.iter_mut().find(|(a, _)| *a == action).unwrap().1 = Some(Keybinding { keys, is_direct_mode: false });
    }

    /// The prompt and the command list after the hotkey are each there or not as the settings say:
    /// together, the list under the prompt; the list alone starts at the top; neither shows nothing.
    #[test]
    fn the_prompt_and_the_list_come_and_go_on_their_own() {
        let shown = |prompt: bool, list: bool| {
            let settings = Settings { show_command_prompt: prompt, show_context_hints: list, ..Settings::default() };
            activation_rows(&settings, &available()).map(|rows| rows.into_iter().map(|(keys, text)| format!("{keys}  {text}").trim().to_lowercase()).collect::<Vec<_>>())
        };
        let list: Vec<String> = DEFAULT.map(String::from).to_vec();
        assert_eq!(Some([vec!["press a command key...".to_string()], list.clone()].concat()), shown(true, true));
        assert_eq!(Some(vec!["press a command key...".to_string()]), shown(true, false));
        assert_eq!(Some([vec![String::new()], list].concat()), shown(false, true));
        assert_eq!(None, shown(false, false));
    }

    #[test]
    fn the_command_list_puts_families_of_commands_on_one_row() {
        assert_eq!(DEFAULT.to_vec(), rows(&settings::default_keybindings(), &available()));
    }

    /// Every command is in the list: where its keys follow no pattern of its family, on a row of its own.
    #[test]
    fn every_command_is_in_the_list() {
        let all: Vec<Action> = Action::all().iter().map(|info| info.action).collect();
        // Two keys that are not modifiers are no pattern.
        let unlike = |at: usize| Some(Keybinding { keys: BTreeSet::from([0x41 + (at % 26) as Key, 0x30 + (at / 26) as Key]), is_direct_mode: false });
        let bindings: Vec<(Action, Option<Keybinding>)> = all.iter().enumerate().map(|(at, &action)| (action, unlike(at))).collect();
        let shown = rows(&bindings, &all);
        assert_eq!(all.len(), shown.len());
        for info in Action::all() {
            assert!(shown.iter().any(|row| row.ends_with(&format!("  {}", info.label.to_lowercase()))), "{}", info.name);
        }
    }

    /// A key bound to something else breaks the pattern of its family, which is listed command by
    /// command again; the other families stay as they were.
    #[test]
    fn a_rebound_key_breaks_only_its_family() {
        use crate::tree::Direction::*;
        let mut bindings = settings::default_keybindings();
        rebind(&mut bindings, Action::MoveFocus(Up), &["K"]);
        rebind(&mut bindings, Action::SwitchToDesktop(1), &["D5"]);
        rebind(&mut bindings, Action::IncreaseWidth, &["LeftAlt", "OemCloseBrackets"]);
        let expected: Vec<String> = DEFAULT
            .iter()
            .flat_map(|&row| match row {
                "arrows  move focus" => vec!["left  move focus left", "k  move focus up", "right  move focus right", "down  move focus down"],
                "1 - 3  switch to desktop" => vec!["1  switch to desktop 1", "5  switch to desktop 2", "3  switch to desktop 3"],
                // Each where the keys page has it: wider before the heights, narrower after them.
                "[ / ]  make window narrower / wider" => vec!["alt + ]  make window wider"],
                "; / '  make window shorter / taller" => vec![row, "[  make window narrower"],
                row => vec![row],
            })
            .map(String::from)
            .collect();
        assert_eq!(expected, rows(&bindings, &available()));
    }

    /// What cannot be used now neither shows nor counts: a display that is not there does not break
    /// the pattern of the others, two directions are a family still, and half a pair is not one.
    #[test]
    fn only_the_commands_that_can_be_used_count() {
        use crate::tree::Direction::*;
        let mut bindings = settings::default_keybindings();
        rebind(&mut bindings, Action::SwitchToDisplay(5), &["K"]);
        let available: Vec<Action> = available().into_iter().filter(|a| !matches!(a, Action::MoveFocus(Up | Down) | Action::DecreaseHeight)).collect();
        let shown = rows(&bindings, &available);
        assert!(shown.contains(&"f1 - f2  switch to display".to_string()) && shown.contains(&"arrows  move focus".to_string()), "{shown:?}");
        assert!(shown.contains(&"'  make window taller".to_string()) && !shown.iter().any(|row| row.contains("shorter")), "{shown:?}");
        // Commands that cannot be used are not listed at all.
        assert_eq!(vec!["esc  cancel"], rows(&bindings, &[Action::Cancel]));
    }
}
