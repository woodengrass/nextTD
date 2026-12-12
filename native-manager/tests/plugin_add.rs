use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

use anyhow::Result;
use serde_json::json;

const PLATFORM: &str = if cfg!(target_os = "macos") {
    "macos-arm64"
} else {
    "linux-x86_64"
};
const OTHER_PLATFORM: &str = if cfg!(target_os = "macos") {
    "linux-x86_64"
} else {
    "macos-arm64"
};

fn package(dir: &Path, id: &str, version: &str, platform: &str, program: &str) -> Result<()> {
    fs::create_dir_all(dir)?;
    fs::write(
        dir.join("plugin.toml"),
        format!(
            r#"
id = "{id}"
manifest_version = 2
api_version = 1
name = "Local test"
version = "{version}"
description = "Test service"
platform = "{platform}"
capabilities = ["desktop.service"]

[ipc]
companion = ["{program}"]
provides = ["local.test.v1"]
"#
        ),
    )?;
    let executable = dir.join("handler");
    fs::write(
        &executable,
        format!("#!/bin/sh\nprintf '%s\\n' '{version}'\n"),
    )?;
    fs::set_permissions(executable, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

fn archive(source: &Path, path: &Path) -> Result<()> {
    let output = Command::new("tar")
        .args(["-czf"])
        .arg(path)
        .arg("-C")
        .arg(source)
        .arg(".")
        .output()?;
    assert!(output.status.success(), "{output:?}");
    Ok(())
}

fn add(state: &Path, input: &Path) -> Result<Output> {
    Ok(Command::new(env!("CARGO_BIN_EXE_tdnext"))
        .args(["plugin", "add"])
        .arg(input)
        .env("TDNEXT_STATE_DIR", state)
        .output()?)
}

#[test]
fn directory_install_and_archive_update_preserve_user_settings() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = root.path().join("state");
    let source = root.path().join("source");
    package(&source, "local-test", "1", PLATFORM, "./handler")?;
    let output = add(&state, &source)?;
    assert!(output.status.success(), "{output:?}");
    let installed = state.join("plugins/local-test");
    let state_file = state.join("plugins.json");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(&state_file)?)?,
        json!({"installed": ["local-test"], "enabled": ["local-test"]})
    );
    assert_eq!(
        Command::new(installed.join("handler")).output()?.stdout,
        b"1\n"
    );

    let preferences = state.join("editor.json");
    let saved_preferences = br#"{"editor":"nvim"}"#;
    fs::write(&preferences, saved_preferences)?;
    fs::write(installed.join("obsolete"), b"old release file")?;
    package(&source, "local-test", "2", PLATFORM, "./handler")?;
    let release = root.path().join("release.tar.gz");
    archive(&source, &release)?;
    let output = add(&state, &release)?;
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        Command::new(installed.join("handler")).output()?.stdout,
        b"2\n"
    );
    assert!(!installed.join("obsolete").exists());
    assert_eq!(fs::read(preferences)?, saved_preferences);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(state_file)?)?,
        json!({"installed": ["local-test"], "enabled": ["local-test"]})
    );
    Ok(())
}

#[test]
fn rejected_packages_leave_the_installed_plugin_and_settings_intact() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = root.path().join("state");
    let installed = state.join("plugins/local-test");
    package(&installed, "local-test", "1", PLATFORM, "./handler")?;
    let state_file = state.join("plugins.json");
    let saved_state = br#"{"installed":["local-test"],"enabled":["local-test"]}"#;
    fs::write(&state_file, saved_state)?;
    let before = fs::read(installed.join("plugin.toml"))?;
    let source = root.path().join("source");
    fs::write(root.path().join("handler"), b"outside the plugin")?;

    package(&source, "local-test", "2", PLATFORM, "../handler")?;
    let escape = add(&state, &source)?;
    package(&source, "local-test", "2", OTHER_PLATFORM, "./handler")?;
    let release = root.path().join("release.tar.gz");
    archive(&source, &release)?;
    let wrong_platform = add(&state, &release)?;
    package(&source, "files", "2", PLATFORM, "./handler")?;
    let clash = add(&state, &source)?;
    package(&source, "local-test", "2", PLATFORM, "./absent")?;
    let missing = add(&state, &source)?;
    package(&source, "local-test", "2", PLATFORM, "./handler")?;
    let manifest = source.join("plugin.toml");
    let body = fs::read_to_string(&manifest)?;
    fs::write(
        &manifest,
        body.replace(
            "version = \"2\"",
            "version = \"2\"\nrequires_plugins = [\"missing-plugin\"]",
        ),
    )?;
    let dependency = add(&state, &source)?;

    for (result, diagnostic) in [
        (escape, "inside the plugin directory"),
        (wrong_platform, "does not match"),
        (clash, "bundled plugin"),
        (missing, "not executable"),
        (dependency, "missing-plugin"),
    ] {
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert_eq!(result.status.code(), Some(1), "{stderr}");
        assert!(stderr.contains(diagnostic), "{stderr}");
    }
    assert_eq!(fs::read(installed.join("plugin.toml"))?, before);
    assert_eq!(
        Command::new(installed.join("handler")).output()?.stdout,
        b"1\n"
    );
    assert_eq!(fs::read(state_file)?, saved_state);
    assert_eq!(fs::read_dir(state.join("plugins"))?.count(), 1);
    Ok(())
}
