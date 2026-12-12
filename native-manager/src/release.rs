//! Release version, desktop update notices, and the official installer entry point.

use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::ops::ControlFlow::{self, Break, Continue};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, ensure};
use fs2::FileExt;
use rustix::fs::OFlags;
use semver::Version;
use serde::{Deserialize, Serialize};

const LATEST: &str = "https://github.com/woodengrass/nextTD/releases/latest";
const TAG_URL: &str = "https://github.com/woodengrass/nextTD/releases/tag/";
const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const CACHE: &str = "update-check.json";

pub fn tag() -> Option<&'static str> {
    option_env!("TDNEXT_RELEASE_TAG").filter(|tag| !tag.is_empty())
}

#[derive(Deserialize, Serialize)]
struct Check {
    checked_at: SystemTime,
    latest: Option<String>,
}

impl Check {
    fn read_fresh(root: &Path) -> Option<Self> {
        let path = root.join(CACHE);
        if !path.symlink_metadata().ok()?.is_file() {
            return None;
        }
        // A replacement between the metadata check and open must not block.
        let file = OpenOptions::new()
            .read(true)
            .custom_flags((OFlags::NONBLOCK | OFlags::NOFOLLOW).bits() as i32)
            .open(path)
            .ok()?;
        if !file.metadata().ok()?.is_file() {
            return None;
        }
        let mut bytes = Vec::new();
        file.take(4096).read_to_end(&mut bytes).ok()?;
        let check: Self = serde_json::from_slice(&bytes).ok()?;
        (check.checked_at.elapsed().ok()? < CHECK_INTERVAL).then_some(check)
    }

    fn save(&self, root: &Path) -> Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(root)?;
        serde_json::to_writer(&mut file, self)?;
        file.persist(root.join(CACHE))?;
        Ok(())
    }
}

fn version(tag: &str) -> Option<Version> {
    Version::parse(tag.strip_prefix('v')?).ok()
}

fn latest_request() -> Command {
    // Ask GitHub for the redirect target without following it or loading the page.
    let mut command = curl();
    command.args([
        "--head",
        "--fail",
        "--silent",
        "--max-time",
        "2",
        "--output",
        "/dev/null",
        "--write-out",
        "%{redirect_url}",
        LATEST,
    ]);
    command
}

fn latest_tag(output: Output) -> Option<String> {
    if !output.status.success() {
        return None;
    }
    let redirect = std::str::from_utf8(&output.stdout).ok()?;
    let tag = redirect.strip_prefix(TAG_URL)?;
    version(tag)?;
    Some(tag.to_owned())
}

fn check_latest(cancel: &Receiver<()>) -> ControlFlow<(), Option<String>> {
    if cancel.try_recv() != Err(mpsc::TryRecvError::Empty) {
        return Break(());
    }
    let Ok(mut child) = latest_request()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return Continue(None);
    };
    // Bound the child even if it gets stuck writing an oversized redirect.
    let deadline = Instant::now() + Duration::from_secs(2);
    let result = loop {
        match child.try_wait() {
            Ok(Some(_)) => return Continue(child.wait_with_output().ok().and_then(latest_tag)),
            Ok(None) => {}
            Err(_) => break Continue(None),
        }
        if cancel.recv_timeout(Duration::from_millis(20)) != Err(RecvTimeoutError::Timeout) {
            break Break(());
        }
        if Instant::now() >= deadline {
            break Continue(None);
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    result
}

fn refresh(root: &Path, query: impl FnOnce() -> ControlFlow<(), Option<String>>) -> Result<()> {
    fs::create_dir_all(root)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .custom_flags((OFlags::NONBLOCK | OFlags::NOFOLLOW).bits() as i32)
        .open(root.join("update-check.lock"))?;
    if !lock.metadata()?.is_file()
        || FileExt::try_lock_exclusive(&lock).is_err()
        || Check::read_fresh(root).is_some()
    {
        return Ok(());
    }

    // A completed failure is throttled, but an interrupted request is retried.
    let Continue(latest) = query() else {
        return Ok(());
    };
    Check {
        checked_at: SystemTime::now(),
        latest,
    }
    .save(root)
}

fn newer_release(check: Check, installed: &Version) -> Option<String> {
    let tag = check.latest?;
    version(&tag)?
        .cmp_precedence(installed)
        .is_gt()
        .then_some(tag)
}

/// The desktop launcher cancels and joins its check before returning.
pub struct DesktopCheck {
    cancel: Sender<()>,
    worker: JoinHandle<Option<String>>,
}

impl DesktopCheck {
    pub fn finish(self) -> Option<String> {
        drop(self.cancel);
        self.worker.join().ok().flatten()
    }
}

/// Read the cache and refresh it on the worker; the launcher does no cache I/O.
pub fn check_for_desktop(root: &Path, installed: Option<&str>) -> Option<DesktopCheck> {
    schedule(
        root,
        installed,
        env::var_os("TDNEXT_NO_UPDATE_CHECK").as_deref() == Some("1".as_ref()),
        check_latest,
    )
}

fn schedule(
    root: &Path,
    installed: Option<&str>,
    disabled: bool,
    query: impl FnOnce(&Receiver<()>) -> ControlFlow<(), Option<String>> + Send + 'static,
) -> Option<DesktopCheck> {
    if disabled {
        return None;
    }
    let installed = version(installed?)?;
    let root = root.to_owned();
    let (cancel, cancelled) = mpsc::channel();
    let worker = thread::Builder::new()
        .spawn(move || {
            if let Some(check) = Check::read_fresh(&root) {
                return newer_release(check, &installed);
            }
            let _ = refresh(&root, || query(&cancelled));
            None
        })
        .ok()?;
    Some(DesktopCheck { cancel, worker })
}

pub fn print_notice(tag: &str) {
    let _ = writeln!(
        io::stderr().lock(),
        "tdnext {tag} is available. Run `tdnext update`."
    );
}

pub(crate) fn curl() -> Command {
    let mut command = Command::new("curl");
    // -q must come first to ignore ~/.curlrc, including extra URLs or retries.
    command.args(["-q", "--proto", "=https", "--proto-redir", "=https"]);
    command
}

fn install_root(executable: &Path) -> Option<&Path> {
    let release = executable.parent()?;
    let digest = release.file_name()?.to_str()?;
    let releases = release.parent()?;
    if releases.file_name()? != "releases"
        || digest.len() != 64
        || !digest.bytes().all(|ch| ch.is_ascii_hexdigit())
    {
        return None;
    }
    let root = releases.parent()?;
    fs::read_link(root.join("current")).ok()?;
    Some(root)
}

fn install_bin_dir(root: &Path) -> Option<PathBuf> {
    let target = root.join("current/tdnext");
    let invocation = env::args_os().next().map(PathBuf::from);
    let path = env::var_os("PATH").unwrap_or_default();
    let home_bin = env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/bin"));
    invocation
        .filter(|path| path.components().count() > 1)
        .into_iter()
        .chain(env::split_paths(&path).map(|dir| {
            if dir.as_os_str().is_empty() {
                PathBuf::from("./tdnext")
            } else {
                dir.join("tdnext")
            }
        }))
        .chain(home_bin.map(|dir| dir.join("tdnext")))
        .find(|link| {
            link.file_name().is_some_and(|name| name == "tdnext")
                && fs::read_link(link).is_ok_and(|to| to == target)
        })?
        .parent()
        .and_then(|dir| fs::canonicalize(dir).ok())
}

pub fn update(installed: Option<&str>) -> Result<()> {
    let executable = tdnext_manager::current_exe().context("locating the running tdnext binary")?;
    let root = install_root(&executable)
        .context("not an installer-managed release; install tdnext with the official installer")?;
    let output = latest_request()
        .output()
        .context("starting curl to check the latest release")?;
    let latest = latest_tag(output).context("could not determine the latest tdnext release")?;
    if installed == Some(latest.as_str()) {
        println!("tdnext {latest} is already up to date.");
        return Ok(());
    }
    let bin_dir = install_bin_dir(root)
        .context("cannot locate this installation's command link; run `tdnext update` via the link created by the installer")?;
    let work = tempfile::tempdir().context("creating a temporary directory for the installer")?;
    let script = work.path().join("install.sh");
    // Install the same release we compared, even if GitHub's latest changes.
    let url =
        format!("https://github.com/woodengrass/nextTD/releases/download/{latest}/install.sh");
    let status = curl()
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--max-time",
            "60",
            "--output",
        ])
        .arg(&script)
        .arg(&url)
        .status()
        .context("starting curl to download the official installer")?;
    ensure!(status.success(), "could not download {url} ({status})");
    let status = Command::new("bash")
        .arg(&script)
        .arg("--version")
        .arg(&latest)
        .arg("--dest")
        .arg(root)
        .arg("--bin-dir")
        .arg(bin_dir)
        .status()
        .context("starting the official installer with bash")?;
    ensure!(status.success(), "the official installer failed ({status})");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{CACHE, CHECK_INTERVAL, Check, DesktopCheck, refresh, schedule};
    use anyhow::{Context, Result};
    use std::ops::ControlFlow::Continue;
    use std::sync::mpsc::{RecvTimeoutError, channel};
    use std::time::{Duration, SystemTime};

    const WAIT: Duration = Duration::from_secs(5);

    #[test]
    fn desktop_does_not_wait_for_network_and_uses_the_result_on_the_next_launch() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (started, network_started) = channel();
        let (reply, wait_for_reply) = channel();
        let check = schedule(root.path(), Some("v0.2.9"), false, move |_| {
            started.send(()).ok();
            Continue(wait_for_reply.recv_timeout(WAIT).ok())
        })
        .context("release builds should start a check")?;
        network_started.recv_timeout(WAIT)?;
        reply.send("v0.2.10".to_owned())?;
        assert_eq!(
            check.finish(),
            None,
            "the first launch has no cached notice"
        );
        let unexpected_query =
            |_: &std::sync::mpsc::Receiver<()>| panic!("a fresh result should skip the network");
        assert_eq!(
            schedule(root.path(), Some("v0.2.9"), false, unexpected_query)
                .and_then(DesktopCheck::finish)
                .as_deref(),
            Some("v0.2.10")
        );
        assert_eq!(
            schedule(root.path(), Some("v0.2.10"), false, unexpected_query)
                .and_then(DesktopCheck::finish),
            None
        );
        assert_eq!(
            schedule(root.path(), Some("v0.3.0"), false, unexpected_query)
                .and_then(DesktopCheck::finish),
            None
        );
        assert_eq!(
            schedule(root.path(), Some("v0.2.9"), true, unexpected_query)
                .and_then(DesktopCheck::finish),
            None
        );
        assert!(schedule(root.path(), None, false, unexpected_query).is_none());
        Ok(())
    }

    #[test]
    fn opted_out_and_development_launches_do_not_start_a_check() -> Result<()> {
        let root = tempfile::tempdir()?;
        for (installed, disabled) in [(Some("v0.2.0"), true), (None, false)] {
            let (started, network_started) = channel();
            assert!(
                schedule(root.path(), installed, disabled, move |_| {
                    started.send(()).ok();
                    Continue(None)
                })
                .is_none()
            );
            assert_eq!(
                network_started.recv_timeout(WAIT),
                Err(RecvTimeoutError::Disconnected)
            );
        }
        assert!(!root.path().join(CACHE).exists());
        Ok(())
    }

    #[test]
    fn failed_check_replaces_expired_result_and_throttles_other_launches() -> Result<()> {
        let root = tempfile::tempdir()?;
        Check {
            checked_at: SystemTime::now() - CHECK_INTERVAL,
            latest: Some("v0.3.0".to_owned()),
        }
        .save(root.path())?;

        let mut attempted = false;
        refresh(root.path(), || {
            attempted = true;
            // A competing launcher must not send another request.
            assert!(refresh(root.path(), || panic!("concurrent network request")).is_ok());
            Continue(None)
        })?;
        assert!(attempted, "expired result should allow a check");
        let check = Check::read_fresh(root.path()).context("failure was not cached")?;
        assert_eq!(
            check.latest, None,
            "expired release must not survive failure"
        );
        assert_eq!(
            schedule(root.path(), Some("v0.2.0"), false, |_| panic!(
                "early retry"
            ))
            .and_then(DesktopCheck::finish),
            None
        );
        refresh(root.path(), || panic!("early retry after failure"))?;
        Ok(())
    }
}
