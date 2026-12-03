//! A minimal file log (%APPDATA%\\tiler\\tiler.log), truncated at every start.

use std::fs::File;
use std::io::Write;
use std::sync::Mutex;
use std::time::Instant;

static LOG: Mutex<Option<(File, Instant, bool)>> = Mutex::new(None);

/// `verbose` also records debug messages (`-v` on the command line).
pub fn init(verbose: bool) {
    let path = crate::settings::path().with_file_name("tiler.log");
    if let Ok(file) = File::create(path) {
        *LOG.lock().unwrap_or_else(|e| e.into_inner()) = Some((file, Instant::now(), verbose));
    }
}

pub fn write(is_debug: bool, args: std::fmt::Arguments) {
    if let Some((file, start, verbose)) = LOG.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        if !is_debug || *verbose {
            let _ = writeln!(file, "[{:10.3}] {args}", start.elapsed().as_secs_f64());
        }
    }
}

#[macro_export]
macro_rules! info {
    ($($arg:tt)*) => { $crate::log::write(false, format_args!($($arg)*)) };
}

#[macro_export]
macro_rules! debug {
    ($($arg:tt)*) => { $crate::log::write(true, format_args!($($arg)*)) };
}
