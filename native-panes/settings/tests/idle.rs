#![cfg(target_os = "linux")]

use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    pty::{OpenptFlags, grantpt, ioctl_tiocgptpeer, openpt, unlockpt},
    termios::{Winsize, tcsetwinsize},
};
use std::{
    fs::File,
    io::Read,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[test]
fn settings_does_not_redraw_while_its_pty_is_idle() -> anyhow::Result<()> {
    let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
    let mut master = File::from(openpt(flags)?);
    grantpt(&master)?;
    unlockpt(&master)?;
    let slave = File::from(ioctl_tiocgptpeer(&master, flags)?);
    tcsetwinsize(
        &slave,
        Winsize {
            ws_row: 38,
            ws_col: 120,
            ws_xpixel: 0,
            ws_ypixel: 0,
        },
    )?;
    let state = tempfile::tempdir()?;
    let mut child = Command::new(env!("CARGO_BIN_EXE_tdnext-settings"))
        .env_clear()
        .env("TERM", "xterm-256color")
        .env("HOME", state.path())
        .env("TDNEXT_STATE_DIR", state.path())
        .stdin(slave.try_clone()?)
        .stdout(slave.try_clone()?)
        .stderr(Stdio::null())
        .spawn()?;
    drop(slave);

    // Ratatui hides the cursor at the end of a rendered frame.
    let hide_cursor = b"\x1b[?25l";
    let mut output = Vec::new();
    let result = (|| -> anyhow::Result<()> {
        let started = Instant::now();
        while !output
            .windows(hide_cursor.len())
            .any(|bytes| bytes == hide_cursor)
        {
            if !read_until(&mut master, started + Duration::from_secs(5), &mut output)? {
                anyhow::bail!("Settings did not render its first frame");
            }
        }
        let idle_until = Instant::now() + Duration::from_millis(350);
        while read_until(&mut master, idle_until, &mut output)? {}
        Ok(())
    })();
    let _ = child.kill();
    child.wait()?;
    result?;
    assert_eq!(
        output
            .windows(hide_cursor.len())
            .filter(|bytes| *bytes == hide_cursor)
            .count(),
        1,
        "Settings rendered another frame while idle"
    );
    Ok(())
}

fn read_until(master: &mut File, deadline: Instant, output: &mut Vec<u8>) -> anyhow::Result<bool> {
    let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
        return Ok(false);
    };
    let timeout = Timespec::try_from(remaining)?;
    if poll(&mut [PollFd::new(master, PollFlags::IN)], Some(&timeout))? == 0 {
        return Ok(false);
    }
    let mut chunk = [0; 8192];
    let len = master.read(&mut chunk)?;
    anyhow::ensure!(len > 0, "Settings closed its PTY");
    output.extend_from_slice(&chunk[..len]);
    Ok(true)
}
