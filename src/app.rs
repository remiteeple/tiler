//! The application: glues the observed world, the per-display tiling services, input and the
//! overlay together. Portable; everything OS-specific sits behind `crate::platform`.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use crate::geom::{Point, Rect};
use crate::keys::{self, Action, HookEvent, Key};
use crate::layout;
use crate::platform::{self, window as win, ConfigWindow, Display, Handler, Msg, Overlay, Timer, WinState, WindowEvent};
use crate::service::Service;
use crate::settings::{self, Settings};
use crate::theme::{self, ink, Theme};
use crate::tree::{Direction, NodeId, Orientation, WindowId};
use crate::ui::{Button, Clock, ConfigOutcome, Frame, Glide, MenuItem, ToastRow, UiEvent};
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
const MENU_PULL_UP: usize = 10;
const MENU_HORIZONTAL: usize = 11;
const MENU_VERTICAL: usize = 12;
const MENU_STACK: usize = 13;
const MENU_FLOAT: usize = 14;
const MENU_CLOSE: usize = 15;
const MENU_IGNORE_PROCESS: usize = 16;
const MENU_IGNORE_CLASS: usize = 17;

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
    /// The bar font size the overlay was last given.
    theme_font: i32,
    /// The accent colour and whether the taskbar is light, as the icon was last drawn for them.
    icon_look: Option<(u32, bool)>,
    overlay_dirty: bool,
    /// The focus outline or drop preview, and the empty slots, as they are drawn right now. Each keeps
    /// its place for as long as it lasts: by its place the overlay knows an outline from one frame to
    /// the next, and one that changed places would be taken down and put up again, which flickers.
    highlight: Option<Glide>,
    slots: Vec<Option<Glide>>,
    /// Runs while the outlines are on their way.
    outline_clock: Clock,
    config: Option<ConfigWindow>,
    /// The activation hotkey was pressed and no command has arrived yet.
    command_pending: bool,
    /// Alt-drag in progress: the window, where in it the cursor grabbed, and where the window was then.
    drag: Option<(WindowId, i32, i32, Rect)>,
    /// That drag began on a tab and lasts for as long as the button is down (no hook watches for it).
    drag_by_tab: bool,
    frame_timer: bool,
    /// Whether the poll currently runs at the busy rate, and until when it should.
    tick_busy: bool,
    busy_until: Instant,
}

impl App {
    pub fn new() -> App {
        let loaded = load_settings();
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
            theme_font: 0,
            icon_look: None,
            overlay_dirty: true,
            highlight: None,
            slots: Vec::new(),
            outline_clock: Clock::default(),
            config: None,
            command_pending: false,
            drag: None,
            drag_by_tab: false,
            frame_timer: false,
            tick_busy: false,
            busy_until: Instant::now(),
        };
        app.apply_settings();
        app.stay_alert();
        if app.settings.notify_virtual_desktop_service_incompatibility && !app.world.vd.can_switch() {
            app.toast(headline("Tiler can't switch virtual desktops on this version of the system"), 2 * TOAST_MS);
        } else if app.settings.show_startup_window {
            let hotkey = app.settings.activation_hotkey.as_ref().map_or("the tray icon".to_string(), keys::keys_label);
            app.toast(headline(format!("Tiler is running. Press {hotkey}, then a command key.")), 2 * TOAST_MS);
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
        // With hints on screen there is more to read before choosing.
        let timeout = if self.settings.show_context_hints { 3 * keys::COMMAND_TIMEOUT } else { keys::COMMAND_TIMEOUT };
        keys::configure(self.settings.hotkeys(), timeout, self.settings.modifier_move_window);
        for service in &mut self.services {
            service.apply_settings(&mut self.world, &self.settings);
        }
        self.layout_modified = modified(layout::path(&self.settings.layout));
        self.sync_displays();
        self.reload_theme();
    }

    /// Rebuilds the theme from the system colours and custom.css.
    fn reload_theme(&mut self) {
        // The Windows look follows the system: accent, light or dark, and the size of text.
        let (dark, accent) = (win::is_dark_mode(), theme::accent_of(&self.settings, win::accent_color()));
        // Settings window, toasts and the terminal look are dark whatever the system is: there it has to be legible.
        ink::set_accent(accent);
        // The icon is drawn in the accent colour, to stand out on the taskbar as that is now.
        let icon_look = Some((ink::accent(), win::is_taskbar_light()));
        if self.icon_look != icon_look {
            self.icon_look = icon_look;
            platform::refresh_icon();
        }
        let mut theme = Theme::from_settings(&self.settings, accent, dark, win::has_rounded_corners(), win::text_scale());
        let sheet = theme::path(&self.settings.theme);
        self.theme_modified = modified(sheet.clone());
        if let Ok(css) = std::fs::read_to_string(sheet) {
            theme.apply_css(&css);
        }
        let font_size = theme.font_size.unwrap_or(self.settings.panel_font_size);
        // Only when something changed: the overlay starts over with a new theme.
        if self.theme.as_ref() != Some(&theme) || self.theme_font != font_size {
            self.overlay.set_theme(theme.clone(), font_size, dark);
            self.theme = Some(theme);
            self.theme_font = font_size;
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

    /// Redraws panel bars and outlines if anything may have changed.
    fn update_overlay(&mut self) {
        let (true, Some(theme)) = (std::mem::take(&mut self.overlay_dirty), &self.theme) else { return };
        let w = &self.world;
        self.overlay.set_bars(self.services.iter().flat_map(|s| s.bars(w)).collect());
        let force = self.command_pending && self.settings.show_focus_during_action;
        let scale = w.primary_display().map_or(1.0, |d| d.scaling);
        let (inset, width) = ((4.0 * scale) as i32, theme.focus_border_width);
        let grown = |r: Rect, by: i32| Rect::new(r.left - by, r.top - by, r.right + by, r.bottom + by);
        // Three things that must not be mistaken for each other: an empty slot is a faint card, the place a
        // dragged window would take is a tinted card, and the focus outline runs around the outside of the
        // window, where it covers nothing.
        // A tile has the corners windows usually have here; the outline has those of its own window.
        let tile_radius = theme.focus_radius.unwrap_or(if win::has_rounded_corners() { 8 } else { 0 });
        let card = |r: Rect, width: i32, fill: u8| Frame { rect: grown(r, -inset), color: theme.preview_border, width, radius: tile_radius, fill, opacity: 255 };
        let mut cards: Vec<Frame> = self.services.iter().flat_map(|s| s.placeholders(w)).map(|r| card(r, 1, 24)).collect();
        // Fainter still, while something is dragged: the tiles as they are, and where the drop would
        // send the windows it displaces.
        if self.settings.show_tiles {
            cards.extend(self.services.iter().flat_map(|s| s.tiles(w)).map(|r| Frame { opacity: 96, ..card(r, 1, 0) }));
        }
        if self.settings.show_affected_windows {
            cards.extend(self.services.iter().flat_map(|s| s.affected().to_vec()).map(|r| Frame { rect: r, opacity: 160, ..card(r, 1, 20) }));
        }
        let highlight = self.services.iter().find_map(|s| {
            let rect = s.highlight(w, force)?;
            if s.preview.is_some() {
                // Edge to edge where the window will be: an outline that is a little off looks like a mistake.
                return Some(Frame { rect, ..card(rect, width, 64) });
            }
            // It runs outside the window, so its corners are wider by its thickness; square ones stay square.
            let radius = theme.focus_radius.or(w.focused.map(win::corner_radius)).filter(|&r| r > 0).map_or(0, |r| r + width);
            Some(Frame { rect: grown(rect, ((width as f64 * scale) as i32).max(1)), color: theme.focus_border, width, radius, fill: 0, opacity: 255 })
        });
        // These are where the outlines should be; `step_outlines` takes them there. Slots fade in and
        // out in place, while the one highlight travels (and turns from outline into card and back).
        for slot in self.slots.iter_mut().flatten() {
            slot.leaving = !cards.contains(&slot.target);
        }
        for card in cards {
            if !self.slots.iter().flatten().any(|slot| slot.target == card) {
                match self.slots.iter_mut().find(|slot| slot.is_none()) {
                    Some(free) => *free = Some(Glide::new(card)),
                    None => self.slots.push(Some(Glide::new(card))),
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
        for glide in self.slots.iter_mut().flatten().chain(&mut self.highlight) {
            arrived &= glide.step(seconds);
        }
        // One that is gone leaves its place free; the others stay where they are.
        for slot in self.slots.iter_mut().chain([&mut self.highlight]) {
            slot.take_if(|glide| glide.is_gone());
        }
        while self.slots.last().is_some_and(Option::is_none) {
            self.slots.pop();
        }
        let frames = [&self.highlight].into_iter().chain(&self.slots).map(|glide| glide.as_ref().map_or(Frame::default(), Glide::frame)).collect();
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
            HookEvent::Captured(keys) => {
                if let Some(outcome) = self.config.as_mut().map(|config| config.on_captured(keys)) {
                    self.on_config(outcome);
                }
            }
            HookEvent::Shift(down) => {
                for service in &mut self.services {
                    self.overlay_dirty |= service.review_drag(&self.world, down);
                }
            }
            HookEvent::DragStart(x, y) => self.begin_drag(Point::new(x, y)),
            HookEvent::DragEnd => {
                if let Some((hwnd, ..)) = self.drag.take() {
                    self.world.events.push_back(Event::MoveSizeEnd(hwnd));
                }
            }
            // Esc: the window goes back to where it was grabbed, which says that nothing is dropped
            // (see `Service::move_size_end`). The button comes up later, and ends nothing then.
            HookEvent::DragCancel => {
                if let Some((hwnd, _, _, from)) = self.drag.take() {
                    self.world.set_position(hwnd, from, false);
                    self.world.events.push_back(Event::MoveSizeEnd(hwnd));
                }
            }
        }
    }

    /// Returns false to exit.
    fn tray_menu(&mut self) -> bool {
        let active = self.services.first().is_some_and(|s| s.active);
        let admin = settings::administrator_mode();
        let items: [MenuItem; 11] = [
            Some((MENU_SETTINGS, "Settings...", false)),
            Some((MENU_TOGGLE, "Tiling on", active)),
            Some((MENU_RETILE, "Re-tile now", false)),
            Some((MENU_ADMIN, "Run as administrator", admin.exists())),
            None,
            Some((MENU_SETTINGS_FILE, "Open settings.json", false)),
            Some((MENU_THEMES, "Open themes folder", false)),
            Some((MENU_LOG, "View log", false)),
            Some((MENU_ABOUT, "About", false)),
            None,
            Some((MENU_EXIT, "Exit", false)),
        ];
        match platform::popup_menu(&items) {
            MENU_TOGGLE => self.execute(Action::ToggleManager),
            MENU_RETILE => self.execute(Action::RefreshWorkspace),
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
                let line = |text: String| (String::new(), text);
                let rows = vec![
                    line(format!("tiler {}", env!("CARGO_PKG_VERSION"))),
                    line("a tiling window manager".into()),
                    line("open source under the MIT license - see the LICENSE file".into()),
                ];
                self.toast(rows, 4 * TOAST_MS);
            }
            MENU_ADMIN => {
                // The file is the setting, and `main` reads it when tiler starts: start again.
                let changed = if admin.exists() { std::fs::remove_file(&admin) } else { std::fs::write(&admin, "") };
                if changed.is_ok() {
                    RESTART.store(true, Ordering::Relaxed);
                    return false;
                }
                self.fail("Couldn't change administrator mode");
            }
            MENU_EXIT => return false,
            _ => {}
        }
        true
    }

    /// The activation hotkey was pressed: say so, and list what can be done.
    fn on_activated(&mut self) {
        self.command_pending = true;
        self.overlay_dirty = true;
        let mut rows = headline("Press a command key...");
        let mut ms = keys::COMMAND_TIMEOUT.as_millis() as u32;
        if self.settings.show_context_hints {
            ms *= 3;
            let available = self.active_service().map(|i| self.services[i].available_actions(&self.world)).unwrap_or_default();
            for (action, binding) in &self.settings.keybindings {
                if let Some(binding) = binding.as_ref().filter(|_| available.contains(action)) {
                    rows.push((keys::keys_label(&binding.keys), action.label().to_string()));
                }
            }
        }
        self.toast(rows, ms);
    }

    /// Alt + left button went down: grab the window under the cursor.
    fn begin_drag(&mut self, pt: Point) {
        let w = &self.world;
        let under_cursor = |h: &WindowId| w.windows.get(h).is_some_and(|x| x.state != WinState::Minimized && x.position.contains(pt));
        let Some(hwnd) = win::top_level_windows().into_iter().find(|h| under_cursor(h) && w.vd.has_window(w.vd.current, *h)) else { return };
        if self.world.state(hwnd) != WinState::Restored {
            self.world.set_state(hwnd, WinState::Restored);
        }
        if self.settings.modifier_move_window_auto_focus || win::is_ctrl_down() {
            win::force_activate(hwnd);
        }
        let position = self.world.position(hwnd);
        (self.drag, self.drag_by_tab) = (Some((hwnd, pt.x - position.left, pt.y - position.top, position)), false);
        self.world.begin_move_size(hwnd);
    }

    /// A tab was carried off its bar: its window comes to the cursor, which holds it by the title bar
    /// until the button is let go, as in an Alt-drag.
    fn tear_off(&mut self, hwnd: WindowId) {
        self.overlay.let_go();
        win::force_activate(hwnd); // in a stack it may have been behind the others
        let (cursor, position) = (win::cursor(), self.world.position(hwnd));
        let scale = self.world.primary_display().map_or(1.0, |d| d.scaling);
        // Left of the middle, where no title bar has its buttons.
        let dx = (cursor.x - position.left).clamp(position.width() / 8, position.width() / 2);
        (self.drag, self.drag_by_tab) = (Some((hwnd, dx, (14.0 * scale) as i32, position)), true);
        self.world.begin_move_size(hwnd);
    }

    /// Something happened on a panel bar or in the settings window.
    fn on_ui(&mut self, event: UiEvent) {
        self.overlay_dirty = true;
        match event {
            UiEvent::Bar { panel, tab, button } => {
                let Some(service) = self.services.iter_mut().find(|s| s.owns(panel)) else { return };
                match (button, tab) {
                    (Button::Left, Some(tab)) => service.focus_node(tab),
                    (Button::Middle, Some(tab)) => service.close_node(tab),
                    (Button::Right, Some(tab)) => self.tab_menu(tab),
                    _ => {}
                }
            }
            UiEvent::BarDragging { panel, tab, to } => {
                self.overlay.wake();
                let Some(service) = self.services.iter_mut().find(|s| s.owns(panel)) else { return };
                // Carried off its bar, a tab that stands for one window lets that window loose.
                let loose = tab.filter(|_| to.is_none()).and_then(|tab| service.node_window(tab)).filter(|_| win::is_left_button_down());
                match loose {
                    Some(hwnd) => {
                        service.tear_off(hwnd);
                        self.tear_off(hwnd);
                    }
                    None => service.preview_bar_drag(panel, tab, to),
                }
            }
            UiEvent::BarDropped { panel, tab, to } => {
                self.overlay.wake();
                if let Some(service) = self.services.iter_mut().find(|s| s.owns(panel)) {
                    service.drop_bar_drag(&mut self.world, panel, tab, to);
                }
            }
            UiEvent::BarLetGo { panel } => {
                self.overlay.wake();
                if let Some(service) = self.services.iter_mut().find(|s| s.owns(panel)) {
                    service.preview = None;
                }
            }
            UiEvent::Config(id, code) => {
                if let Some(outcome) = self.config.as_mut().map(|config| config.on_event(id, code)) {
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

    /// The context menu of a tab: what can be done with its window or panel.
    fn tab_menu(&mut self, node: NodeId) {
        let Some(index) = self.services.iter().position(|s| s.owns(node)) else { return };
        let window = self.services[index].node_window(node);
        let mut items: Vec<MenuItem> = vec![
            Some((MENU_PULL_UP, "Move out of this panel", false)),
            Some((MENU_HORIZONTAL, "Put in a side-by-side panel", false)),
            Some((MENU_VERTICAL, "Put in a top-and-bottom panel", false)),
            Some((MENU_STACK, "Put in a tab stack", false)),
            None,
            Some((MENU_CLOSE, "Close", false)),
        ];
        if window.is_some() {
            items.extend([Some((MENU_FLOAT, "Float this window", false)), None, Some((MENU_IGNORE_PROCESS, "Never tile this process", false)), Some((MENU_IGNORE_CLASS, "Never tile this window class", false))]);
        }
        let command = platform::popup_menu(&items);
        let (w, service) = (&mut self.world, &mut self.services[index]);
        if !service.select_node(node) {
            return; // gone while the menu was open
        }
        let result = match (command, window) {
            (MENU_PULL_UP, _) => service.pull_up(w),
            (MENU_HORIZONTAL, _) => service.split(w, false),
            (MENU_VERTICAL, _) => service.split(w, true),
            (MENU_STACK, _) => service.stack(w),
            (MENU_FLOAT, Some(hwnd)) => service.float_window(w, hwnd),
            _ => Ok(()),
        };
        match (command, window) {
            (MENU_CLOSE, _) => self.services[index].close_node(node),
            (MENU_IGNORE_PROCESS, Some(hwnd)) => self.ignore(Some(win::process_name(hwnd)), None),
            (MENU_IGNORE_CLASS, Some(hwnd)) => self.ignore(None, Some(win::class_name(hwnd))),
            _ => {}
        }
        if let Err(reason) = result {
            self.fail(reason.text());
        }
    }

    /// Adds an entry to an ignore list and saves the settings.
    fn ignore(&mut self, process: Option<String>, class: Option<String>) {
        self.settings.process_ignore_list.extend(process.filter(|p| !p.is_empty()));
        self.settings.class_ignore_list.extend(class.filter(|c| !c.is_empty()));
        if self.settings.save().is_err() {
            self.beep();
        }
        self.settings_modified = modified(settings::path());
        self.apply_settings();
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
            self.fail(reason.text());
        }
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
        let active = self.active_service().ok_or(TilingError::Failed)?;
        let (w, service) = (&mut self.world, &mut self.services[active]);
        match action {
            Cancel => Ok(()),
            CreateHorizontalPanel => service.split(w, false),
            CreateVerticalPanel => service.split(w, true),
            CreateStackPanel => service.stack(w),
            PullWindowUp => service.pull_up(w),
            ToggleFloatingMode => service.float(w),
            Move(direction) => service.move_window(w, direction),
            Swap(direction) => service.swap_focus(w, direction),
            IncreaseWidth => service.resize(w, Orientation::Horizontal, RESIZE_DISPLAY_PERCENTAGE),
            DecreaseWidth => service.resize(w, Orientation::Horizontal, -RESIZE_DISPLAY_PERCENTAGE),
            IncreaseHeight => service.resize(w, Orientation::Vertical, RESIZE_DISPLAY_PERCENTAGE),
            DecreaseHeight => service.resize(w, Orientation::Vertical, -RESIZE_DISPLAY_PERCENTAGE),
            ShowDesktop => service.toggle_desktop(w),
            NextSegmentation => {
                let split = service.next_segmentation(w);
                self.toast(headline(split), TOAST_MS);
                Ok(())
            }
            MoveFocus(direction) => self.move_focus(active, direction),
            RefreshWorkspace => {
                self.services.iter_mut().for_each(|service| service.retile(&mut self.world));
                Ok(())
            }
            ToggleManager => {
                let active = self.services.iter().find(|s| s.display.primary).or(self.services.first()).is_some_and(|s| s.active);
                for service in &mut self.services {
                    if active {
                        service.stop(&mut self.world);
                    } else {
                        service.start();
                        service.refresh(&mut self.world); // windows changed while it was not looking
                    }
                }
                platform::set_tray_tooltip(if active { "Tiler (paused)" } else { "Tiler" });
                self.toast(headline(if active { "Tiling paused" } else { "Tiling resumed" }), TOAST_MS / 2);
                Ok(())
            }
            SwitchToPreviousDesktop => self.switch_to_desktop(self.prev_desktop),
            SwitchToLeftDesktop => self.switch_to_desktop(self.desktop_at(-1)),
            SwitchToRightDesktop => self.switch_to_desktop(self.desktop_at(1)),
            SwitchToDesktop(index) => self.switch_to_desktop(self.world.vd.ordered().get(index).copied()),
            MoveToPreviousDesktop => self.move_to_desktop(self.prev_desktop),
            MoveToLeftDesktop => self.move_to_desktop(self.desktop_at(-1)),
            MoveToRightDesktop => self.move_to_desktop(self.desktop_at(1)),
            MoveToDesktop(index) => self.move_to_desktop(self.world.vd.ordered().get(index).copied()),
            SwitchToPreviousDisplay => self.switch_to_display(self.display_named(self.prev_display.clone())),
            SwitchToDisplay(index) => self.switch_to_display(self.world.displays.get(index).cloned()),
            MoveToPreviousDisplay => self.move_to_display(self.display_named(self.prev_display.clone())),
            MoveToDisplay(index) => self.move_to_display(self.world.displays.get(index).cloned()),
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

    fn switch_to_desktop(&mut self, desktop: Option<DesktopId>) -> Result<(), TilingError> {
        let desktop = desktop.ok_or(TilingError::Failed)?;
        self.world.vd.switch_to(desktop).then_some(()).ok_or(TilingError::Failed)
    }

    fn move_to_desktop(&mut self, desktop: Option<DesktopId>) -> Result<(), TilingError> {
        let (desktop, hwnd) = (desktop.ok_or(TilingError::Failed)?, self.world.focused.ok_or(TilingError::MissingTarget)?);
        if self.world.vd.has_window(desktop, hwnd) || !self.world.vd.move_window(hwnd, desktop) {
            return Err(TilingError::Failed);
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

    /// Focuses the topmost window on `display`.
    fn switch_to_display(&mut self, display: Option<Display>) -> Result<(), TilingError> {
        let display = display.ok_or(TilingError::Failed)?;
        let w = &self.world;
        let on_display = |h: &WindowId| w.windows.get(h).is_some_and(|x| x.state != WinState::Minimized && display.bounds.contains(x.position.center()));
        let top = win::top_level_windows().into_iter().find(|h| on_display(h) && w.vd.has_window(w.vd.current, *h));
        win::force_activate(top.ok_or(TilingError::Failed)?);
        self.refresh_all();
        self.set_current_display(&display);
        Ok(())
    }

    /// Moves the focused window to the centre of `display`.
    fn move_to_display(&mut self, display: Option<Display>) -> Result<(), TilingError> {
        let (display, hwnd) = (display.ok_or(TilingError::Failed)?, self.world.focused.ok_or(TilingError::MissingTarget)?);
        let position = self.world.position(hwnd);
        if display.bounds.contains(position.center()) {
            return Err(TilingError::Failed); // already there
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
            // Titles are only shown, never acted on.
            Msg::Window(WindowEvent::Renamed) => self.overlay_dirty = true,
            Msg::Window(event) => self.world.on_window_event(event),
            Msg::Tick => self.tick(),
            Msg::ShellRestarted => self.world.reconnect_desktops(),
            Msg::SystemChanged => {
                self.world.refresh_displays();
                self.world.refresh();
                self.reload_theme();
            }
            Msg::Frame => {
                if let Some((hwnd, ..)) = self.drag.filter(|_| self.drag_by_tab && !win::is_left_button_down()) {
                    // Let go: the window is dropped where it is.
                    self.drag = None;
                    self.world.events.push_back(Event::MoveSizeEnd(hwnd));
                } else if let Some((hwnd, dx, dy, _)) = self.drag {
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
                // Bars, toasts and the settings window move on the same clock and the same curve.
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
                None => self.fail(&format!("Unknown action: {}", name.trim())),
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
                for service in &mut self.services {
                    service.handle(&mut self.world, &event);
                }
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
        }
        if let Some(&reason) = self.world.failures.last() {
            // A window that merely does not fit where it was dropped is not worth a beep.
            if self.world.failures.drain(..).any(|reason| reason != TilingError::TargetCannotFit) {
                self.beep();
            }
            self.toast(headline(reason.text()), TOAST_MS);
        }
        self.update_overlay();
        // While a window is dragged, Shift changes what a drop does: the hook says when.
        keys::watch_shift(self.services.iter().any(Service::is_dragging));
        // The frame timer runs only while something is moving.
        let moving = self.drag.is_some()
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
