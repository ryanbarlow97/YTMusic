//! Starts the app again once it has ended, after an update or a change that needs it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
static WANTED: AtomicBool = AtomicBool::new(false);

/// Has to be called at the start, as nobody can tell after an update where the program was.
pub fn remember_program() {
    if let Ok(program) = std::env::current_exe() {
        ytmusic_integrations::install::tidy(&program);
        let _ = PROGRAM.set(program);
    }
}

pub fn program() -> Option<&'static Path> {
    PROGRAM.get().map(PathBuf::as_path)
}

/// The app still has to be ended.
pub fn want() {
    WANTED.store(true, Ordering::Relaxed);
}

/// Called last of all. `leave` lets the new one find no other that runs.
pub fn if_wanted(leave: impl FnOnce()) {
    let Some(program) = program().filter(|_| WANTED.load(Ordering::Relaxed)) else {
        return;
    };
    leave();
    let mut again = Command::new(program);
    #[cfg(unix)]
    let failed = std::os::unix::process::CommandExt::exec(&mut again);
    #[cfg(not(unix))]
    let Err(failed) = again.spawn() else {
        return;
    };
    tracing::error!("the app does not start again: {failed}");
}
