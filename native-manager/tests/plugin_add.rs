use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use anyhow::Result;
use fs2::FileExt;
use serde_json::json;
use wait_timeout::ChildExt as _;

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
    Ok(cli(state).args(["add"]).arg(input).output()?)
}

fn cli(state: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tdnext"));
    command.env("TDNEXT_STATE_DIR", state);
    command
}

fn view(dir: &Path, id: &str, name: &str, extra: &str) -> Result<()> {
    fs::create_dir_all(dir)?;
    fs::write(
        dir.join("plugin.toml"),
        format!(
            r#"
id = "{id}"
manifest_version = 1
api_version = 1
name = "{name}"
version = "1"
description = "Custom view"
capabilities = ["desktop.view"]
view_interfaces = ["tdnext.terminal-view.v1"]
command = "./view"
{extra}
"#
        ),
    )?;
    let program = dir.join("view");
    fs::write(&program, b"#!/bin/sh\nprintf 'Custom view\\n'\n")?;
    fs::set_permissions(program, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

fn seed_views(state: &Path) -> Result<()> {
    let dir = state.join("plugins/desktop");
    fs::create_dir_all(&dir)?;
    fs::write(
        dir.join("plugin.toml"),
        include_str!("../../plugins/desktop/plugin.toml"),
    )?;
    view(&state.join("plugins/files"), "files", "Files", "")
}

#[test]
fn shortcut_conflict_rejects_add_without_replacing_the_owner() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = root.path().join("state");
    seed_views(&state)?;
    fs::write(
        state.join("plugins.json"),
        br#"{"installed":["desktop"],"enabled":["desktop"]}"#,
    )?;
    let candidate = root.path().join("candidate");
    view(
        &candidate,
        "first",
        "First",
        r#"bindings = { open = "Alt+a" }"#,
    )?;
    let result = add(&state, &candidate)?;
    assert!(result.status.success(), "{result:?}");
    let snapshot = fs::read(state.join("plugins.json"))?;
    view(
        &candidate,
        "second",
        "Second",
        r#"bindings = { open = "Alt+a" }"#,
    )?;
    let result = add(&state, &candidate)?;
    assert!(!result.status.success());
    let error = String::from_utf8(result.stderr)?;
    for expected in ["Alt+a", "first", "second"] {
        assert!(error.contains(expected), "{error}");
    }
    assert_eq!(fs::read(state.join("plugins.json"))?, snapshot);
    assert!(!state.join("plugins/second").exists());
    Ok(())
}

#[test]
fn add_rejects_tab_collisions_and_control_characters_before_publishing() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = root.path().join("state");
    fs::create_dir(&state)?;
    let state_file = state.join("plugins.json");
    seed_views(&state)?;
    let snapshot = br#"{"installed":["desktop","files"],"enabled":["desktop","files"]}"#;
    fs::write(&state_file, snapshot)?;
    let candidate = root.path().join("candidate");
    for (name, error) in [
        ("Files", "view ids and tab names must be unique"),
        (
            r"Other\nTab",
            "view fields cannot contain control characters",
        ),
    ] {
        view(&candidate, "custom", name, "")?;
        let result = add(&state, &candidate)?;
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        assert!(String::from_utf8(result.stderr)?.contains(error));
        assert_eq!(fs::read(&state_file)?, snapshot);
        assert!(!state.join("plugins/custom").exists());
    }
    // Header tabs use their IDs instead of their display names.
    view(&candidate, "custom", "Files", r#"placement = "header""#)?;
    let result = add(&state, &candidate)?;
    assert!(result.status.success(), "{result:?}");
    Ok(())
}

#[test]
fn existing_opencode_view_retains_its_enabled_state_and_program() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = root.path();
    view(
        &state.join("plugins/custom-folder"),
        "opencode",
        "My OpenCode",
        "",
    )?;
    seed_views(state)?;
    let snapshot = br#"{"installed":["desktop","opencode"],"enabled":["desktop","opencode"]}"#;
    fs::write(state.join("plugins.json"), snapshot)?;
    let result = cli(state).arg("list").output()?;
    assert!(result.status.success(), "{result:?}");
    let listing = String::from_utf8(result.stdout)?;
    assert!(
        listing.lines().any(|line| line.contains("opencode")
            && line.contains("enabled")
            && line.contains("Custom view")),
        "{listing}"
    );
    let result = cli(state).args(["run", "opencode"]).output()?;
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"Custom view\n");
    assert_eq!(fs::read(state.join("plugins.json"))?, snapshot);
    Ok(())
}

#[test]
fn legacy_relative_requirement_can_use_the_original_working_directory() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = root.path().join("state");
    view(
        &state.join("plugins/custom-folder"),
        "custom",
        "Custom",
        r#"requires_executables = ["./my-dep"]"#,
    )?;
    let source = root.path().join("source");
    fs::create_dir(&source)?;
    seed_views(&state)?;
    fs::write(
        state.join("plugins.json"),
        br#"{"installed":["desktop","custom"],"enabled":["desktop"]}"#,
    )?;
    let dep = source.join("my-dep");
    fs::write(&dep, b"#!/bin/sh\nexit 0\n")?;
    fs::set_permissions(dep, fs::Permissions::from_mode(0o755))?;
    let result = cli(&state)
        .current_dir(&source)
        .args(["enable", "custom"])
        .output()?;
    assert!(result.status.success(), "{result:?}");
    Ok(())
}

#[test]
fn add_rejects_an_invalid_monitor_binary_just_like_enable() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = root.path().join("state");
    fs::create_dir_all(state.join("bin"))?;
    let btop = state.join("bin/btop");
    fs::write(&btop, b"#!/bin/sh\nprintf 'htop 1.0\\n'\n")?;
    fs::set_permissions(&btop, fs::Permissions::from_mode(0o755))?;
    seed_views(&state)?;
    let snapshot = br#"{"installed":["desktop","monitor"],"enabled":["desktop"]}"#;
    fs::write(state.join("plugins.json"), snapshot)?;
    let enable = cli(&state).args(["enable", "monitor"]).output()?;
    let add = cli(&state).args(["add", "monitor"]).output()?;
    for output in [enable, add] {
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(String::from_utf8(output.stderr)?.contains("not a working btop"));
    }
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(state.join("plugins.json"))?)?["enabled"],
        json!(["desktop"])
    );
    assert!(!state.join("plugins/custom").exists());
    Ok(())
}

#[test]
fn add_times_out_when_the_catalog_is_locked() -> Result<()> {
    let state = tempfile::tempdir()?;
    let source = tempfile::tempdir()?;
    package(source.path(), "custom", "1", PLATFORM, "./handler")?;
    let lock = fs::File::open(state.path())?;
    FileExt::lock_shared(&lock)?;
    let mut child = cli(state.path())
        .args(["add"])
        .arg(source.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if child.wait_timeout(Duration::from_secs(2))?.is_none() {
        child.kill()?;
        child.wait()?;
        anyhow::bail!("plugin add was still blocked after 2 seconds");
    }
    let output = child.wait_with_output()?;
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(String::from_utf8(output.stderr)?.contains("locked by another operation"));
    assert!(!state.path().join("plugins").exists());
    Ok(())
}

#[test]
fn interrupted_add_keeps_package_and_enabled_state_in_sync() -> Result<()> {
    for updating in [true, false] {
        let root = tempfile::tempdir()?;
        let state = root.path().join("state");
        let source = root.path().join("source");
        let temp = root.path().join("tmp");
        fs::create_dir(&temp)?;
        if updating {
            package(&source, "local-test", "1", PLATFORM, "./handler")?;
            let output = add(&state, &source)?;
            assert!(output.status.success(), "{output:?}");
        } else {
            fs::create_dir(&state)?;
        }
        let installed = state.join("plugins/local-test");
        let mut snapshot = json!({"installed": [], "enabled": []});
        if updating {
            snapshot["installed"] = json!(["local-test"]);
            snapshot["enabled"] = json!(["local-test"]);
        }
        let ids = snapshot["installed"]
            .as_array_mut()
            .ok_or_else(|| anyhow::anyhow!("expected installed IDs"))?;
        ids.extend((0..300).map(|number| json!(format!("other-{number}"))));
        let state_file = state.join("plugins.json");
        let saved = serde_json::to_vec(&snapshot)?;
        fs::write(&state_file, &saved)?;
        package(&source, "local-test", "2", PLATFORM, "./handler")?;
        let output = add_with_file_limit(&state, &temp, &source)?;
        assert!(output.status.signal().is_some(), "{output:?}");

        let listed = list(&state, &temp)?;
        assert!(listed.status.success(), "{listed:?}");
        assert_eq!(fs::read(state_file)?, saved);
        if updating {
            assert_eq!(
                Command::new(installed.join("handler")).output()?.stdout,
                b"1\n"
            );
        } else {
            assert!(!String::from_utf8(listed.stdout)?.contains("local-test"));
            assert!(!installed.exists());
        }
        assert_no_staging(&state, &temp, usize::from(updating))?;
    }
    Ok(())
}

fn add_with_file_limit(state: &Path, temp: &Path, input: &Path) -> Result<Output> {
    // The kernel sends SIGXFSZ on writing a file past the process's limit.
    Ok(Command::new("sh")
        .args([
            "-c",
            "ulimit -f 2; exec \"$@\"",
            "sh",
            env!("CARGO_BIN_EXE_tdnext"),
            "add",
        ])
        .arg(input)
        .env("TDNEXT_STATE_DIR", state)
        .env("TMPDIR", temp)
        .output()?)
}

fn list(state: &Path, temp: &Path) -> Result<Output> {
    Ok(Command::new(env!("CARGO_BIN_EXE_tdnext"))
        .arg("list")
        .env("TDNEXT_STATE_DIR", state)
        .env("TMPDIR", temp)
        .output()?)
}

fn assert_no_staging(state: &Path, temp: &Path, plugins: usize) -> Result<()> {
    assert_eq!(fs::read_dir(temp)?.count(), 0, "staging leaked into TMPDIR");
    if state.exists() {
        for entry in fs::read_dir(state)? {
            let entry = entry?;
            assert!(
                matches!(
                    entry.file_name().to_str(),
                    Some("plugins" | "plugins.json" | "plugins.json.lock")
                ),
                "unexpected leftover: {}",
                entry.path().display()
            );
        }
    }
    let plugin_dir = state.join("plugins");
    if plugin_dir.exists() {
        assert_eq!(
            fs::read_dir(plugin_dir)?.count(),
            plugins,
            "staging leaked into plugins"
        );
    }
    Ok(())
}

#[test]
fn interrupted_copy_leaves_no_staging() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = root.path().join("state");
    let temp = root.path().join("tmp");
    fs::create_dir(&temp)?;
    let source = root.path().join("source");
    package(&source, "local-test", "1", PLATFORM, "./handler")?;
    fs::write(source.join("large-file"), vec![b'x'; 4096])?;
    let interrupted = add_with_file_limit(&state, &temp, &source)?;
    assert!(interrupted.status.signal().is_some(), "{interrupted:?}");
    let listed = list(&state, &temp)?;
    assert!(listed.status.success(), "{listed:?}");
    assert!(!String::from_utf8(listed.stdout)?.contains("local-test"));
    assert_no_staging(&state, &temp, 0)
}

#[test]
fn success_output_failure_does_not_fail_the_completed_install() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = root.path().join("state");
    let source = root.path().join("source");
    package(&source, "local-test", "1", PLATFORM, "./handler")?;
    let (reader, writer) = UnixStream::pair()?;
    drop(reader);
    let output = Command::new(env!("CARGO_BIN_EXE_tdnext"))
        .args(["add"])
        .arg(&source)
        .env("TDNEXT_STATE_DIR", &state)
        .stdout(OwnedFd::from(writer))
        .output()?;
    assert!(state.join("plugins/local-test/handler").is_file());
    assert!(output.status.success(), "{output:?}");
    Ok(())
}

#[test]
fn yes_without_source_prints_usage() -> Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_tdnext"))
        .args(["add", "--yes"])
        .output()?;
    let stderr = String::from_utf8(output.stderr)?;
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("missing source"), "{stderr}");
    assert!(stderr.contains("usage: tdnext"), "{stderr}");
    Ok(())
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
        json!({"installed": ["local-test"], "enabled": ["local-test"],"sources":{"local-test":source.canonicalize()?}})
    );
    assert_eq!(
        Command::new(installed.join("handler")).output()?.stdout,
        b"1\n"
    );

    let preferences = state.join("editor.json");
    let saved_preferences = br#"{"editor":"nvim"}"#;
    fs::write(&preferences, saved_preferences)?;
    let obsolete = installed.join("obsolete");
    fs::create_dir(&obsolete)?;
    fs::write(obsolete.join("old"), b"old release file")?;
    fs::set_permissions(&obsolete, fs::Permissions::from_mode(0o555))?;
    package(&source, "local-test", "2", PLATFORM, "./handler")?;
    let release = root.path().join("release.tar.gz");
    archive(&source, &release)?;
    let output = add(&state, &release)?;
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        Command::new(installed.join("handler")).output()?.stdout,
        b"2\n"
    );
    let listed = cli(&state).arg("list").output()?;
    let version = cli(&state).arg("version").output()?;
    let leftover = state.join("plugins/.tdnext-plugin-add/package/obsolete");
    if leftover.exists() {
        fs::set_permissions(leftover, fs::Permissions::from_mode(0o755))?;
    }
    assert!(listed.status.success(), "{listed:?}");
    assert!(version.status.success(), "{version:?}");
    assert_eq!(fs::read_dir(state.join("plugins"))?.count(), 1);
    assert!(!obsolete.exists());
    assert_eq!(fs::read(preferences)?, saved_preferences);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(state_file)?)?,
        json!({"installed": ["local-test"], "enabled": ["local-test"],"sources":{"local-test":release.canonicalize()?}})
    );
    Ok(())
}

#[test]
fn committed_state_is_readable_even_if_staging_cannot_be_removed() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = root.path();
    package(
        &state.join("plugins/local-test"),
        "local-test",
        "2",
        PLATFORM,
        "./handler",
    )?;
    fs::write(
        state.join("plugins.json"),
        br#"{"installed":["local-test"],"enabled":["local-test"]}"#,
    )?;
    let debris = state.join("plugins/.tdnext-plugin-add");
    fs::create_dir(&debris)?;
    fs::write(debris.join("tdnext-workspace-v1"), "")?;
    fs::write(debris.join("old-file"), "")?;
    fs::set_permissions(&debris, fs::Permissions::from_mode(0o500))?;
    let listed = cli(state).arg("list").output();
    let version = cli(state).arg("version").output();
    fs::set_permissions(&debris, fs::Permissions::from_mode(0o700))?;
    let listed = listed?;
    let version = version?;
    assert!(listed.status.success(), "{listed:?}");
    assert!(String::from_utf8(listed.stdout)?.contains("local-test"));
    assert!(version.status.success(), "{version:?}");
    assert!(String::from_utf8(version.stderr)?.contains("Cannot clean plugin staging"));
    Ok(())
}

#[test]
fn updating_cannot_replace_the_directory_that_contains_the_state_target() -> Result<()> {
    let root = tempfile::tempdir()?;
    let state = root.path().join("state");
    let legacy = state.join("plugins/legacy-name");
    package(&legacy, "local-test", "1", PLATFORM, "./handler")?;
    let snapshot = br#"{"installed":["local-test"],"enabled":["local-test"]}"#;
    fs::write(legacy.join("saved.json"), snapshot)?;
    let state_file = state.join("plugins.json");
    std::os::unix::fs::symlink("plugins/legacy-name/saved.json", &state_file)?;
    let source = root.path().join("source");
    package(&source, "local-test", "2", PLATFORM, "./handler")?;
    let output = add(&state, &source)?;
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(fs::read(state_file)?, snapshot, "{output:?}");
    assert!(String::from_utf8(output.stderr)?.contains("contains plugin state"));
    assert!(!legacy.join("saved.json.lock").exists());
    assert_eq!(
        Command::new(legacy.join("handler")).output()?.stdout,
        b"1\n"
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
    let conflict = state.join("plugins/another");
    package(&conflict, "local-test", "3", PLATFORM, "./handler")?;
    package(&source, "local-test", "2", PLATFORM, "./handler")?;
    let clash = add(&state, &source)?;
    fs::remove_dir_all(conflict)?;
    package(&source, "local-test", "2", PLATFORM, "./absent")?;
    let missing = add(&state, &source)?;
    package(&source, "local-test", "2", PLATFORM, "./handler")?;
    fs::set_permissions(source.join("handler"), fs::Permissions::from_mode(0o655))?;
    let cannot_execute = add(&state, &source)?;
    fs::set_permissions(source.join("handler"), fs::Permissions::from_mode(0o755))?;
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
        (clash, "Multiple installed directories"),
        (missing, "not executable"),
        (cannot_execute, "not executable"),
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
            .args(["add", url])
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
    command.args(["add"]);
    if yes {
        command.arg("--yes");
    }
    let mut child = command
        .arg("https://example.invalid/plugin.tar.gz?download=1")
        .env("PATH", root)
        .env("SHELL", "/bin/bash")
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

fn download_fixture(root: &Path, manifest: Option<&str>) -> Result<()> {
    let source = root.join("source");
    package(&source, "web-plugin", "1", PLATFORM, "./handler")?;
    if let Some(body) = manifest {
        fs::write(
            source.join("plugin.toml"),
            format!("platform = \"{PLATFORM}\"\n{body}"),
        )?;
    }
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
fn sigint_at_url_confirmation_leaves_no_download_or_staging() -> Result<()> {
    let root = tempfile::tempdir()?;
    download_fixture(root.path(), None)?;
    let temp = root.path().join("tmp");
    let state = root.path().join("state");
    fs::create_dir(&temp)?;
    let mut child = Command::new(env!("CARGO_BIN_EXE_tdnext"))
        .args(["add", "https://example.invalid/plugin.tar.gz?download=1"])
        .env("PATH", root.path())
        .env("FIXTURE", root.path())
        .env("CHECKSUM_STATUS", "200")
        .env("TMPDIR", &temp)
        .env("TDNEXT_STATE_DIR", &state)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("missing stdout pipe"))?;
    let mut preview = Vec::new();
    BufReader::new(stdout).read_until(b']', &mut preview)?;
    assert!(preview.ends_with(b"[y/N]"), "{preview:?}");
    let pid = rustix::process::Pid::from_raw(child.id().try_into()?)
        .ok_or_else(|| anyhow::anyhow!("missing child PID"))?;
    rustix::process::kill_process(pid, rustix::process::Signal::INT)?;
    assert_eq!(
        child.wait()?.signal(),
        Some(rustix::process::Signal::INT.as_raw())
    );
    let listed = list(&state, &temp)?;
    assert!(listed.status.success(), "{listed:?}");
    assert!(!String::from_utf8(listed.stdout)?.contains("web-plugin"));
    assert_no_staging(&state, &temp, 0)
}

#[test]
fn verifies_published_checksum_before_confirmation() -> Result<()> {
    let root = tempfile::tempdir()?;
    download_fixture(root.path(), None)?;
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
    download_fixture(root.path(), None)?;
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

#[test]
fn url_add_cannot_enable_missing_dependencies() -> Result<()> {
    let root = tempfile::tempdir()?;
    let body = include_str!("../../plugins/opencode/plugin.toml")
        .replace(
            "id = \"opencode\"",
            "id = \"consumer\"\nrequires_plugins = [\"opencode\"]",
        )
        .replace("./opencode-provider", "./handler");
    download_fixture(root.path(), Some(&body))?;
    let result = add_url(root.path(), "200", "y\n", false)?;
    assert!(!result.status.success());
    assert!(String::from_utf8(result.stderr)?.contains("missing dependency: opencode"));
    assert!(!root.path().join("state/plugins.json").exists());
    Ok(())
}

#[test]
fn confirmation_previews_the_users_interactive_shell() -> Result<()> {
    let root = tempfile::tempdir()?;
    let body =
        include_str!("../../plugins/shell/plugin.toml").replace("./shell-provider", "./handler");
    download_fixture(root.path(), Some(&body))?;
    let declined = add_url(root.path(), "200", "n\n", false)?;
    assert_eq!(declined.status.code(), Some(1), "{declined:?}");
    let stdout = String::from_utf8(declined.stdout)?;
    assert!(
        stdout.contains("Plugin: shell (\"Shell\")\nView: \"/bin/bash\" \"-i\"\n"),
        "{stdout}"
    );
    Ok(())
}
