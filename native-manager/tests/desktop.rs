use std::os::unix::fs::PermissionsExt as _;
use std::sync::Mutex;
use std::{fs, io, os::unix::fs::symlink, process::Command};

// A concurrent fork can inherit the other fixture's writable executable
// descriptor until exec, causing ETXTBSY when the fixture tries to launch.
static DESKTOP_FIXTURE: Mutex<()> = Mutex::new(());

#[test]
fn symlinked_tdnext_finds_desktop_and_core_beside_its_target() -> io::Result<()> {
    let _fixture = DESKTOP_FIXTURE
        .lock()
        .map_err(|_| io::Error::other("desktop fixture lock poisoned"))?;
    let temp = tempfile::tempdir()?;
    let release = temp.path().join("release");
    let bin = temp.path().join("bin");
    let state = temp.path().join("state");
    for dir in [&release, &bin, &state] {
        fs::create_dir(dir)?;
    }
    fs::copy(env!("CARGO_BIN_EXE_tdnext"), release.join("tdnext"))?;
    fs::create_dir_all(release.join("plugins/desktop"))?;
    fs::write(
        release.join("plugins/desktop/plugin.toml"),
        include_str!("../../plugins/desktop/plugin.toml"),
    )?;
    fs::copy(
        env!("CARGO_BIN_EXE_tdnext"),
        release.join("plugins/desktop/tdnext-desktop"),
    )?;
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

#[test]
fn desktop_uses_text_icons_when_the_selected_provider_is_missing() -> anyhow::Result<()> {
    let _fixture = DESKTOP_FIXTURE
        .lock()
        .map_err(|_| io::Error::other("desktop fixture lock poisoned"))?;
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let manager = dir.join("tdnext");
    fs::copy(env!("CARGO_BIN_EXE_tdnext"), &manager)?;
    fs::write(dir.join("tdnext-core"), "")?;
    let host = dir.join("plugins/desktop");
    let files = dir.join("plugins/files");
    fs::create_dir_all(&host)?;
    fs::create_dir_all(&files)?;
    fs::write(
        host.join("plugin.toml"),
        include_str!("../../plugins/desktop/plugin.toml"),
    )?;
    fs::write(
        files.join("plugin.toml"),
        include_str!("../../plugins/files/plugin.toml"),
    )?;
    fs::copy(&manager, files.join("tdnext-files"))?;
    let desktop = host.join("tdnext-desktop");
    fs::write(&desktop, "#!/bin/sh\ncat \"$4\"\n")?;
    fs::set_permissions(desktop, fs::Permissions::from_mode(0o755))?;
    let state = dir.join("state");
    fs::create_dir(&state)?;
    fs::write(
        state.join("plugins.json"),
        r#"{"installed":["desktop","files","custom"],"enabled":["desktop","files","custom"]}"#,
    )?;
    let appearance = r#"{"provider_id":"custom","icon_mode":"codicons"}"#;
    fs::write(state.join("appearance.json"), appearance)?;

    let output = Command::new(manager)
        .arg("desktop")
        .arg(dir)
        .env("TDNEXT_STATE_DIR", &state)
        .env_remove("ZELLIJ")
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let config: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(config["views"][0]["id"], "files");
    assert_eq!(config["views"][0]["icon"], "▤");
    assert_eq!(
        fs::read_to_string(state.join("appearance.json"))?,
        appearance
    );
    Ok(())
}
