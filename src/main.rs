//! A tiling window manager.
//!
//! `platform` is the only module that talks to the operating system; everything else is portable.
#![cfg_attr(windows, windows_subsystem = "windows")]
// Without a backend nothing drives the application, so most of it looks unused.
#![cfg_attr(not(windows), allow(dead_code))]

mod app;
mod flex;
mod geom;
mod grid;
mod keys;
mod layout;
mod log;
mod platform;
#[cfg(test)]
mod prop;
mod render;
mod service;
mod settings;
mod theme;
mod tree;
mod ui;
mod workspace;
mod world;

/// How tiler is started, as `--help` and the README say it.
const USAGE: &str = "tiler [-v] [--action NAME]\n\n    -v               log debug messages to tiler.log, next to settings.json\n    --action NAME    run a command in the running tiler";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    if has("--help") || has("-h") || has("--version") {
        platform::attach_console();
        println!("\ntiler {} - a tiling window manager", env!("CARGO_PKG_VERSION"));
        if !has("--version") {
            println!("\nUSAGE: {USAGE}\n\nCOMMANDS:");
            keys::Action::all().iter().for_each(|a| println!("    {:<28}{}", a.name, a.label));
            println!("    {:<28}Open the settings window", "Settings");
        }
        return;
    }
    if let Some(action) = args.iter().position(|a| a == "--action").and_then(|i| args.get(i + 1)) {
        if !platform::send_action(action) {
            platform::attach_console();
            eprintln!("\ntiler isn't running, so it can't run {action}");
            std::process::exit(1);
        }
        return;
    }
    if platform::is_already_running() {
        // Started again by someone looking for it: show the settings, like a click on the tray icon.
        if !platform::send_action("Settings") {
            platform::message_box("Tiler is already running.");
        }
        return;
    }
    if settings::administrator_mode().exists() && platform::elevate() {
        return;
    }
    log::init(has("-v"));
    info!("tiler {} starting", env!("CARGO_PKG_VERSION"));
    theme::keep_old_sheet();
    layout::keep_old_files();
    platform::run(app::App::new);
    if app::RESTART.load(std::sync::atomic::Ordering::Relaxed) {
        // Through the shell, which starts us without administrator rights whether or not we have them now.
        platform::open_path(&std::env::current_exe().unwrap_or_default());
    }
}

#[cfg(test)]
mod tests {
    /// The README says how tiler is started as `--help` does.
    #[test]
    fn the_readme_says_what_help_says() {
        assert!(include_str!("../README.md").replace("\r\n", "\n").contains(super::USAGE));
    }
}
