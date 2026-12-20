use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::{Command, Output};

use anyhow::Result;

#[test]
fn version_reports_the_build_stamp_or_explicitly_says_development() -> Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_tdnext"))
        .arg("version")
        .env("TDNEXT_RELEASE_TAG", "v99.99.99")
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let expected = option_env!("TDNEXT_RELEASE_TAG")
        .filter(|tag| !tag.is_empty())
        .unwrap_or("development build (not a release)");
    assert_eq!(String::from_utf8(output.stdout)?.trim_end(), expected);
    Ok(())
}

#[test]
fn update_refuses_an_unmanaged_binary_before_downloading() -> Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_tdnext"))
        .arg("update")
        .env("PATH", "")
        .output()?;
    assert!(!output.status.success());
    let error = String::from_utf8(output.stderr)?;
    assert!(
        error.contains("not an installer-managed release"),
        "{error}"
    );
    Ok(())
}

fn checked(output: Output) -> Result<Output> {
    anyhow::ensure!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output)
}

fn executable(path: &Path, script: &str) -> Result<()> {
    fs::write(path, script)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

#[test]
fn update_verifies_and_replaces_the_release_at_the_existing_install_paths() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let work = temp.path().canonicalize()?;
    let home = work.join("home");
    let state = work.join("state");
    let dest = work.join("custom install");
    let bin = work.join("custom bin");
    let assets = work.join("assets");
    let package = work.join("tdnext");
    let old = format!("releases/{}", "a".repeat(64));
    for dir in [&home, &state, &bin, &assets, &package, &dest.join(&old)] {
        fs::create_dir_all(dir)?;
    }
    fs::write(state.join("plugins.json"), b"settings sentinel")?;
    fs::copy(env!("CARGO_BIN_EXE_tdnext"), dest.join(&old).join("tdnext"))?;
    symlink(&old, dest.join("current"))?;
    let link = bin.join("tdnext");
    symlink(dest.join("current/tdnext"), &link)?;

    let scripts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts");
    checked(
        Command::new("bash")
            .arg(scripts.join("prepare-installers.sh"))
            .arg(&assets)
            .output()?,
    )?;
    for id in [
        "desktop", "files", "settings", "icons", "opencode", "monitor", "shell",
    ] {
        let dir = package.join("plugins").join(id);
        fs::create_dir_all(&dir)?;
        fs::copy(
            scripts.join("../plugins").join(id).join("plugin.toml"),
            dir.join("plugin.toml"),
        )?;
    }
    for name in [
        "tdnext-core",
        "plugins/desktop/tdnext-desktop",
        "plugins/files/tdnext-files",
        "plugins/settings/tdnext-settings",
        "plugins/opencode/opencode-provider",
        "plugins/shell/shell-provider",
    ] {
        executable(&package.join(name), "#!/bin/sh\nexit 0\n")?;
    }
    executable(&package.join("tdnext"), "#!/bin/sh\nprintf 'v99.0.0\\n'\n")?;
    fs::write(package.join("LICENSE.zellij-0.45.1"), b"fixture license")?;
    let (asset, hash_command) = if cfg!(target_os = "macos") {
        ("tdnext-macos-arm64.tar.gz", &["shasum", "-a", "256"][..])
    } else {
        ("tdnext-linux-x86_64.tar.gz", &["sha256sum"][..])
    };
    let archive = assets.join(asset);
    checked(
        Command::new("tar")
            .env("COPYFILE_DISABLE", "1")
            .current_dir(&work)
            .arg("-czf")
            .arg(&archive)
            .arg("tdnext")
            .output()?,
    )?;
    let recorded_hash = checked(
        Command::new(hash_command[0])
            .args(&hash_command[1..])
            .current_dir(&assets)
            .arg(asset)
            .output()?,
    )?;
    let digest = assets.join(format!("{asset}.sha256"));
    fs::write(&digest, format!("{}\n", "0".repeat(64)))?;

    // Replace only GitHub's responses. Both published scripts run for real.
    executable(
        &bin.join("curl"),
        r#"#!/bin/sh
set -eu
while [ "$#" -gt 0 ]; do
    case "$1" in
        -o|--output) output="$2"; shift ;;
        https://github.com/woodengrass/nextTD/releases/latest)
            printf 'https://github.com/woodengrass/nextTD/releases/tag/v99.0.0'; exit 0 ;;
        https://github.com/woodengrass/nextTD/releases/download/v99.0.0/*)
            asset="${1##*/}" ;;
    esac
    shift
done
cp "$TEST_RELEASE_ASSETS/$asset" "$output"
"#,
    )?;
    executable(&bin.join("gh"), "#!/bin/sh\nexit 1\n")?;
    let invoke = |program: &Path| {
        Command::new(program)
            .arg("update")
            .env("HOME", &home)
            .env("TDNEXT_STATE_DIR", &state)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("TEST_RELEASE_ASSETS", &assets)
            .output()
    };
    let rejected = invoke(&link)?;
    assert!(!rejected.status.success());
    let error = String::from_utf8(rejected.stderr)?;
    assert!(error.contains("digest mismatch"), "{error}");
    assert_eq!(fs::read_link(dest.join("current"))?, Path::new(&old));

    fs::write(digest, recorded_hash.stdout)?;
    checked(
        Command::new("/bin/sh")
            .args(["-c", "exec tdnext update"])
            .current_dir(&bin)
            .env("HOME", &home)
            .env("TDNEXT_STATE_DIR", &state)
            .env("PATH", ":/usr/bin:/bin")
            .env("TEST_RELEASE_ASSETS", &assets)
            .output()?,
    )?;
    assert_ne!(fs::read_link(dest.join("current"))?, Path::new(&old));
    assert_eq!(fs::read_link(&link)?, dest.join("current/tdnext"));
    assert_eq!(
        checked(Command::new(link).arg("version").output()?)?.stdout,
        b"v99.0.0\n"
    );
    assert_eq!(fs::read(state.join("plugins.json"))?, b"settings sentinel");
    assert!(
        !home.join(".local").exists(),
        "installer used default paths"
    );
    Ok(())
}
