//! Shared POSIX / Unix helpers used by both the macOS and Linux backends:
//! single-instance detection and `--action` IPC over a Unix domain socket, process spawning
//! and fallback config path resolution.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Command;

/// Path of the local IPC socket used for single-instance detection and `--action`.
pub fn ipc_socket_path() -> PathBuf {
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
        return PathBuf::from(runtime).join("tiler.sock");
    }
    let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
    std::env::temp_dir().join(format!("tiler-{user}.sock"))
}

/// True if another tiler process is actively listening on the IPC socket.
pub fn is_already_running() -> bool {
    UnixStream::connect(ipc_socket_path()).is_ok()
}

/// Sends an `--action NAME` request to the running tiler instance over the IPC socket.
pub fn send_action(action: &str) -> bool {
    let Ok(mut stream) = UnixStream::connect(ipc_socket_path()) else {
        return false;
    };
    stream.write_all(action.as_bytes()).is_ok()
}

/// Launches a fresh instance of the current executable.
pub fn restart_self() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = Command::new(exe).spawn();
    }
}
