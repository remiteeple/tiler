//! A tiling window manager.
//!
//! `platform` is the only module that talks to the operating system; everything else is portable.
#![cfg_attr(windows, windows_subsystem = "windows")]
// Without a backend nothing drives the application, so most of it looks unused.
#![cfg_attr(not(windows), allow(dead_code))]

mod app;
mod flex;
mod geom;
mod keys;
mod layout;
mod log;
mod platform;
mod service;
mod settings;
mod theme;
mod tree;
mod ui;
mod workspace;
mod world;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    if has("--help") || has("-h") || has("--version") {
        platform::attach_console();
        println!("\ntiler {} - a tiling window manager", env!("CARGO_PKG_VERSION"));
        if !has("--version") {
            println!("\nUSAGE: tiler [-v] [--action NAME]\n\n    -v               log debug messages to tiler.log, next to settings.json\n    --action NAME    run an action in the running instance\n\nACTIONS:");
            keys::Action::all().iter().for_each(|a| println!("    {:<28}{}", a.name, a.label));
        }
        return;
    }
    if let Some(action) = args.iter().position(|a| a == "--action").and_then(|i| args.get(i + 1)) {
        platform::send_action(action);
        return;
    }
    if platform::is_already_running() {
        return platform::message_box("Tiler is already running.");
    }
    // An empty file named "administrator-mode" next to the settings requests elevation.
    if settings::path().with_file_name("administrator-mode").exists() && platform::elevate() {
        return;
    }
    log::init(has("-v"));
    info!("tiler {} starting", env!("CARGO_PKG_VERSION"));
    platform::run(app::App::new);
}
