use std::{env, io, process::Command};

fn main() -> io::Result<()> {
    let core = env::var_os("TDNEXT_ZELLIJ").ok_or_else(|| io::Error::other("no desktop core"))?;
    tdnext_sdk::open_with::serve("Directory listing", |directory| {
        let output = Command::new(&core)
            .args(["action", "new-pane", "--floating", "--cwd"])
            .arg(directory)
            .args(["--", "ls", "-la"])
            .output()?;
        if output.status.success() {
            Ok(())
        } else {
            Err(io::Error::other(
                String::from_utf8_lossy(&output.stderr).into_owned(),
            ))
        }
    })
}
