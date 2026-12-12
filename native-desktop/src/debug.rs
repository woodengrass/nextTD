use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::Command;

use anyhow::Result;

const LOG_DIR_ENV: &str = "TDNEXT_SERVICE_LOG_DIR";

pub fn configure(command: &mut Command) -> Option<File> {
    let path = std::env::var_os(LOG_DIR_ENV)?;
    let path = Path::new(&path);
    match prepare(path) {
        Ok(directory) => {
            eprintln!("Plugin debug logs: {}", path.display());
            Some(directory)
        }
        Err(error) => {
            eprintln!(
                "Plugin debug logging unavailable at {}: {error}",
                path.display()
            );
            command.env_remove(LOG_DIR_ENV);
            None
        }
    }
}

fn prepare(path: &Path) -> Result<File> {
    super::private_dir(path, rustix::process::getuid().as_raw())?;
    // Keep the lock until the desktop exits so concurrent sessions cannot
    // replace logs that the running desktop still has open.
    let directory = File::open(path)?;
    match directory.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => {
            anyhow::bail!("another debug desktop is already running")
        }
        Err(fs::TryLockError::Error(error)) => return Err(error.into()),
    }
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == "services.log"
            || name
                .to_str()
                .is_some_and(|name| name.starts_with("plugin-") && name.ends_with(".log"))
        {
            fs::remove_file(entry.path())?;
        }
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path.join("services.log"))?;
    Ok(directory)
}
