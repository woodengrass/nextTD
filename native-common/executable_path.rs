use std::{env, io, path::PathBuf};

/// Locate the executable itself; macOS can report the symlink used to launch it.
pub fn current_exe() -> io::Result<PathBuf> {
    env::current_exe()?.canonicalize()
}
