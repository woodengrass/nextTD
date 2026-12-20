use tdnext_sdk::open_with::{new_pane, serve};
fn main() -> std::io::Result<()> {
    let executable = std::env::current_exe()?;
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("shell-here")) {
        use std::os::unix::process::CommandExt;
        let shell = std::env::var_os("SHELL")
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "/bin/sh".into());
        return Err(std::process::Command::new(shell).arg("-i").exec());
    }
    serve("Shell", |directory| {
        if !directory.is_dir() {
            return Err(std::io::Error::other("directory no longer exists"));
        }
        new_pane(directory, &executable, &["shell-here"])
    })
}
