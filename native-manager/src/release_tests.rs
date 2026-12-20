use std::env;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process, kill_process_group, test_kill_process};
use wait_timeout::ChildExt;

const RELEASE: &str = "v0.2.1";
const START_DESKTOP: &str = "printf 'desktop exited\\n' >&2\n";
const WAIT_FOR_CACHE: &str = r#"
attempts=0
while [ "$attempts" -lt 100 ]; do
    cache=''
    IFS= read -r cache 2>/dev/null < "$TDNEXT_STATE_DIR/update-check.json" || :
    case "$cache" in
        *v0.2.2*) printf 'desktop exited\n' >&2; exit 0 ;;
    esac
    attempts=$((attempts + 1))
    sleep 0.05
done
echo 'desktop never saw a completed update check' >&2
exit 1
"#;

// Run the real dispatcher with a release stamp in a separate process, including
// when Cargo built the ordinary CLI as a development build.
#[test]
fn release_command_process() -> Result<()> {
    let Some(command) = env::var_os("TEST_RELEASE_COMMAND") else {
        return Ok(());
    };
    assert_eq!(
        super::dispatch(&[command], Some(RELEASE))?,
        std::process::ExitCode::SUCCESS
    );
    let state =
        env::var_os(crate::local_env::STATE_DIR_ENV).context("missing test state directory")?;
    let pid_file = PathBuf::from(state).join("curl.pid");
    if pid_file.try_exists()? {
        // Check while the launcher is still alive, before an orphaned curl
        // could be adopted and reaped by the operating system.
        assert_eq!(
            test_kill_process(read_pid(&pid_file)?),
            Err(Errno::SRCH),
            "curl was not reaped by tdnext"
        );
    }
    Ok(())
}

struct Installation {
    _temp: tempfile::TempDir,
    dest: PathBuf,
    bin: PathBuf,
    home: PathBuf,
    state: PathBuf,
}

impl Installation {
    fn new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let dest = root.join("dest");
        let bin = root.join("bin");
        let state = root.join("state");
        let home = root.join("home");
        let active = PathBuf::from("releases").join("a".repeat(64));
        let release = dest.join(&active);
        for directory in [&bin, &state, &home, &release] {
            fs::create_dir_all(directory)?;
        }
        let executable = env::current_exe()?;
        let installed = release.join("tdnext");
        // A concurrent spawn can inherit a writable copy's descriptor until
        // exec, making the installed executable temporarily busy on Linux.
        match fs::hard_link(&executable, &installed) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::CrossesDevices => {
                ensure!(
                    Command::new("cp")
                        .arg(&executable)
                        .arg(&installed)
                        .status()?
                        .success(),
                    "copying the test executable into the release failed"
                );
            }
            Err(error) => {
                return Err(error).context("linking the test executable into the release");
            }
        }
        fs::write(release.join("tdnext-core"), "")?;
        fs::write(
            state.join("plugins.json"),
            r#"{"installed":["desktop"],"enabled":["desktop"]}"#,
        )?;
        symlink(active, dest.join("current"))?;
        symlink(dest.join("current/tdnext"), bin.join("tdnext"))?;
        Ok(Self {
            _temp: temp,
            dest,
            bin,
            home,
            state,
        })
    }

    fn desktop(&self, body: &str) -> Result<()> {
        let host = self.state.join("plugins/desktop");
        fs::create_dir_all(&host)?;
        fs::write(
            host.join("plugin.toml"),
            include_str!("../../plugins/desktop/plugin.toml"),
        )?;
        script(&host.join("tdnext-desktop"), body)
    }

    fn curl(&self, body: &str) -> Result<()> {
        script(&self.bin.join("curl"), body)
    }

    fn invoke(&self, command: &str) -> Result<String> {
        let mut child = Command::new(self.bin.join("tdnext"))
            .env(
                "PATH",
                env::join_paths([self.bin.as_path(), Path::new("/usr/bin"), Path::new("/bin")])?,
            )
            .args([
                "--exact",
                "release_tests::release_command_process",
                "--nocapture",
            ])
            .current_dir(&self.bin)
            .env("TEST_RELEASE_COMMAND", command)
            .env("HOME", &self.home)
            .env("TDNEXT_STATE_DIR", &self.state)
            .env_remove("TDNEXT_NO_UPDATE_CHECK")
            .env_remove("ZELLIJ")
            .process_group(0)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let timed_out = child.wait_timeout(Duration::from_secs(8))?.is_none();
        if timed_out {
            let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
        }
        let Output {
            status,
            stdout,
            stderr,
        } = child.wait_with_output()?;
        let (stdout, stderr) = (String::from_utf8(stdout)?, String::from_utf8(stderr)?);
        ensure!(
            !timed_out,
            "tdnext {command} did not return: {stdout}{stderr}"
        );
        ensure!(
            status.success(),
            "tdnext {command} exited with {status}: {stdout}{stderr}"
        );
        Ok(format!("{stdout}{stderr}"))
    }
}

fn script(path: &Path, body: &str) -> Result<()> {
    fs::write(path, format!("#!/bin/sh\nset -eu\n{body}"))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

fn read_pid(path: &Path) -> Result<Pid> {
    Pid::from_raw(fs::read_to_string(path)?.trim().parse()?).context("invalid curl PID")
}

#[test]
fn interrupted_desktop_check_reaps_curl_and_later_launch_retries() -> Result<()> {
    let install = Installation::new()?;
    let ready = install.state.join("curl-started");
    ensure!(
        Command::new("mkfifo").arg(&ready).status()?.success(),
        "mkfifo failed"
    );
    // Keep both FIFO ends open for the first launch. The desktop can read
    // the buffered notification even if the curl writer has already closed.
    let gate_reader = fs::OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
        .open(&ready)
        .context("opening the curl readiness FIFO reader")?;
    let gate_writer = fs::OpenOptions::new()
        .write(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
        .open(&ready)
        .context("opening the curl readiness FIFO writer")?;
    install.desktop(
        r#"
echo 'first desktop: waiting for curl PID' >&2
read -r ready < "$TDNEXT_STATE_DIR/curl-started"
[ "$ready" = ready ]
echo 'first desktop: saw curl PID and is exiting' >&2
"#,
    )?;
    install.curl(
        r#"
printf '%s\n' "$$" > "$TDNEXT_STATE_DIR/curl.pid.tmp"
mv "$TDNEXT_STATE_DIR/curl.pid.tmp" "$TDNEXT_STATE_DIR/curl.pid"
printf 'ready\n' > "$TDNEXT_STATE_DIR/curl-started"
exec sleep 30
"#,
    )?;
    let first = install.invoke("desktop");
    drop((gate_reader, gate_writer));
    let pid_file = install.state.join("curl.pid");
    let pid = read_pid(&pid_file)
        .with_context(|| format!("desktop did not start curl; first launch: {first:?}"))?;
    if test_kill_process(pid) != Err(Errno::SRCH) {
        kill_process(pid, Signal::KILL)?;
    }
    first.context("first launch did not complete cancellation")?;
    assert!(
        !install.state.join("update-check.json").try_exists()?,
        "interrupted check was recorded as complete"
    );
    fs::remove_file(pid_file)?;

    install.curl("printf 'https://github.com/woodengrass/nextTD/releases/tag/v0.2.2'\n")?;
    install.desktop(WAIT_FOR_CACHE)?;
    install
        .invoke("desktop")
        .context("second launch did not complete the retried check")?;
    Ok(())
}

#[test]
fn desktop_starts_with_a_fifo_in_place_of_the_cache() -> Result<()> {
    let install = Installation::new()?;
    install.desktop(START_DESKTOP)?;
    install.curl("exit 1\n")?;
    ensure!(
        Command::new("mkfifo")
            .arg(install.state.join("update-check.json"))
            .status()?
            .success(),
        "mkfifo failed"
    );
    assert!(install.invoke("desktop")?.contains("desktop exited"));
    Ok(())
}

#[test]
fn desktop_checks_for_updates_and_shows_the_cached_notice_on_a_later_exit() -> Result<()> {
    let install = Installation::new()?;
    install.desktop(WAIT_FOR_CACHE)?;
    install.curl("printf 'https://github.com/woodengrass/nextTD/releases/tag/v0.2.2'\n")?;
    let notice = "tdnext v0.2.2 is available. Run `tdnext update`.";
    assert!(!install.invoke("desktop")?.contains(notice));
    install.desktop(START_DESKTOP)?;
    let output = install.invoke("desktop")?;
    let (desktop, _) = output
        .split_once(notice)
        .context("missing update notice after desktop exit")?;
    assert!(desktop.contains("desktop exited"), "{output}");
    Ok(())
}

#[test]
fn update_skips_the_installer_when_the_release_is_current() -> Result<()> {
    let install = Installation::new()?;
    let previous = install.dest.join("releases").join("b".repeat(64));
    fs::create_dir(&previous)?;
    install.curl(
        r#"
case " $* " in
    *" --head "*) printf 'https://github.com/woodengrass/nextTD/releases/tag/v0.2.1' ;;
    *) echo 'unexpected installer download' >&2; exit 1 ;;
esac
"#,
    )?;
    let output = install.invoke("update")?;
    assert!(output.contains("already up to date"), "{output}");
    assert!(previous.is_dir());
    Ok(())
}
