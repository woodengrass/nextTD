#![cfg(target_os = "linux")]

use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    pty::{OpenptFlags, grantpt, ioctl_tiocgptpeer, openpt, unlockpt},
    termios::{Winsize, tcsetwinsize},
};
use std::{
    fs::File,
    io::{Read, Write},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

// Ratatui hides the cursor at the end of each emitted frame.
const FRAME_END: &[u8] = b"\x1b[?25l";

#[test]
fn settings_does_not_redraw_while_its_pty_is_idle() -> anyhow::Result<()> {
    with_settings(|master| {
        read_frame(master, b"Icon appearance")?;
        let mut output = Vec::new();
        let idle_until = Instant::now() + Duration::from_millis(350);
        while read_until(master, idle_until, &mut output)? {}
        assert!(
            output.is_empty(),
            "Settings emitted idle output: {output:?}"
        );
        Ok(())
    })
}

#[test]
fn navigation_at_plugin_list_edges_emits_no_bytes() -> anyhow::Result<()> {
    with_settings(|master| {
        read_frame(master, b"Icon appearance")?;
        master.write_all(b"\x1b[Z\r")?;
        read_frame(master, b"Manage trusted local plugins")?;
        assert_quiet_after_keys(master, b"\x1b[A\x1b[D\x1b[C")?;
        for detail in [
            b"Browse and manage local files".as_slice(),
            b"Optional compatibility text",
            b"Launch the real btop",
            b"Manage installed and enabled plugins",
            b"Run an interactive shell",
        ] {
            master.write_all(b"\x1b[B")?;
            read_frame(master, detail)?;
        }
        assert_quiet_after_keys(master, b"\x1b[B")
    })
}

fn assert_quiet_after_keys(master: &mut File, keys: &[u8]) -> anyhow::Result<()> {
    master.write_all(keys)?;
    let mut output = Vec::new();
    let until = Instant::now() + Duration::from_millis(350);
    while read_until(master, until, &mut output)? {}
    assert!(
        output.is_empty(),
        "navigation {keys:?} emitted bytes without changing the selection: {output:?}"
    );
    Ok(())
}

fn with_settings(check: impl FnOnce(&mut File) -> anyhow::Result<()>) -> anyhow::Result<()> {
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

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check(&mut master)));
    let _ = child.kill();
    child.wait()?;
    result.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

fn contains(output: &[u8], marker: &[u8]) -> bool {
    output.windows(marker.len()).any(|bytes| bytes == marker)
}

fn read_frame(master: &mut File, marker: &[u8]) -> anyhow::Result<Vec<u8>> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut output = Vec::new();
    while !contains(&output, marker) || !output.ends_with(FRAME_END) {
        anyhow::ensure!(
            read_until(master, deadline, &mut output)?,
            "Settings did not render {:?}: {}",
            String::from_utf8_lossy(marker),
            String::from_utf8_lossy(&output)
        );
    }
    Ok(output)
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
