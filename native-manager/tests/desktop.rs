use std::{fs, io, os::unix::fs::symlink, process::Command};

#[test]
fn symlinked_tdnext_finds_desktop_and_core_beside_its_target() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let release = temp.path().join("release");
    let bin = temp.path().join("bin");
    let state = temp.path().join("state");
    for dir in [&release, &bin, &state] {
        fs::create_dir(dir)?;
    }
    fs::copy(env!("CARGO_BIN_EXE_tdnext"), release.join("tdnext"))?;
    fs::write(release.join("tdnext-desktop"), "")?;
    fs::write(release.join("tdnext-core"), "")?;
    fs::write(
        state.join("plugins.json"),
        r#"{"installed":["desktop"],"enabled":["desktop"]}"#,
    )?;
    let link = bin.join("tdnext");
    symlink("../release/tdnext", &link)?;

    // The nested-session guard runs after both sibling checks, before spawning.
    let output = Command::new(link)
        .arg("desktop")
        .arg(temp.path())
        .env("TDNEXT_STATE_DIR", state)
        .env("ZELLIJ", "1")
        .output()?;

    assert_eq!(
        String::from_utf8_lossy(&output.stderr).trim_end(),
        "tdnext: cannot start a desktop inside an existing Zellij session"
    );
    assert_eq!(output.status.code(), Some(1));
    Ok(())
}
