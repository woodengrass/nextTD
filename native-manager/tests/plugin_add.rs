use std::fs;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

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

#[test]
fn rejects_non_https_urls_before_downloading() -> Result<()> {
    let root = tempfile::tempdir()?;
    for url in [
        "http://example.invalid/plugin.tar.gz",
        "file:///tmp/plugin.tar.gz",
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_tdnext"))
            .args(["plugin", "add", url])
            .env("PATH", root.path())
            .env("TDNEXT_STATE_DIR", root.path().join("state"))
            .output()?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{stderr}");
        assert!(stderr.contains("Only https://"), "{stderr}");
        assert!(!root.path().join("state").exists());
    }
    Ok(())
}

fn add_url(root: &Path, checksum_status: &str, answer: &str, yes: bool) -> Result<Output> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tdnext"));
    command.args(["plugin", "add"]);
    if yes {
        command.arg("--yes");
    }
    let mut child = command
        .arg("https://example.invalid/plugin.tar.gz?download=1")
        .env("PATH", root)
        .env("FIXTURE", root)
        .env("CHECKSUM_STATUS", checksum_status)
        .env("TDNEXT_STATE_DIR", root.join("state"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(answer.as_bytes())?;
    }
    Ok(child.wait_with_output()?)
}

fn download_fixture(root: &Path) -> Result<()> {
    let source = root.join("source");
    package(&source, "web-plugin", "1", PLATFORM, "./handler")?;
    let release = root.join("plugin.tar.gz");
    archive(&source, &release)?;
    let mut checksum = if cfg!(target_os = "macos") {
        let mut command = Command::new("shasum");
        command.args(["-a", "256"]);
        command
    } else {
        Command::new("sha256sum")
    };
    let checksum = checksum.current_dir(root).arg("plugin.tar.gz").output()?;
    assert!(checksum.status.success(), "{checksum:?}");
    fs::write(root.join("plugin.tar.gz.sha256"), checksum.stdout)?;
    let curl = root.join("curl");
    fs::write(
        &curl,
        r#"#!/bin/sh
strict_protocol=
strict_redirect=
while [ "$#" -gt 0 ]; do
  case "$1" in
    --proto) strict_protocol="$2"; shift ;;
    --proto-redir) strict_redirect="$2"; shift ;;
    --output) destination="$2"; shift ;;
    --url) url="$2"; shift ;;
  esac
  shift
done
[ "$strict_protocol" = '=https' ] && [ "$strict_redirect" = '=https' ] || exit 2
case "$url" in
  https://example.invalid/plugin.tar.gz?download=1)
    /bin/cat "$FIXTURE/plugin.tar.gz" > "$destination"
    printf 200 ;;
  https://example.invalid/plugin.tar.gz.sha256?download=1)
    if [ "$CHECKSUM_STATUS" = 200 ]; then
      /bin/cat "$FIXTURE/plugin.tar.gz.sha256" > "$destination"
    fi
    printf '%s' "$CHECKSUM_STATUS" ;;
  *) exit 2 ;;
esac
"#,
    )?;
    fs::set_permissions(curl, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

#[test]
fn verifies_published_checksum_before_confirmation() -> Result<()> {
    let root = tempfile::tempdir()?;
    download_fixture(root.path())?;
    let valid = add_url(root.path(), "200", "y\n", false)?;
    assert!(valid.status.success(), "{valid:?}");
    let stdout = String::from_utf8(valid.stdout)?;
    assert!(stdout.contains("Verified SHA-256"), "{stdout}");
    let state_file = root.path().join("state/plugins.json");
    let saved = fs::read(&state_file)?;

    fs::write(
        root.path().join("plugin.tar.gz.sha256"),
        format!("{}  plugin.tar.gz\n", "0".repeat(64)),
    )?;
    let mismatch = add_url(root.path(), "200", "", true)?;
    assert_eq!(mismatch.status.code(), Some(1), "{mismatch:?}");
    let stderr = String::from_utf8(mismatch.stderr)?;
    assert!(stderr.contains("SHA-256 mismatch"), "{stderr}");
    assert_eq!(fs::read(state_file)?, saved);
    Ok(())
}

#[test]
fn missing_checksum_is_reported_and_installation_needs_consent_or_yes() -> Result<()> {
    let root = tempfile::tempdir()?;
    download_fixture(root.path())?;
    let declined = add_url(root.path(), "404", "yes\n", false)?;
    assert_eq!(declined.status.code(), Some(1), "{declined:?}");
    let stdout = String::from_utf8(declined.stdout)?;
    for text in [
        "No .sha256",
        "https://example.invalid/plugin.tar.gz?download=1",
        "web-plugin",
        "Local test",
        "Companion: \"./handler\"",
        "[y/N]",
    ] {
        assert!(stdout.contains(text), "{stdout}");
    }
    assert!(!root.path().join("state").exists());

    let accepted = add_url(root.path(), "404", "", true)?;
    assert!(accepted.status.success(), "{accepted:?}");
    let stdout = String::from_utf8(accepted.stdout)?;
    assert!(stdout.contains("No .sha256"), "{stdout}");
    assert!(!stdout.contains("[y/N]"), "{stdout}");
    assert!(
        root.path()
            .join("state/plugins/web-plugin/handler")
            .is_file()
    );
    Ok(())
}
