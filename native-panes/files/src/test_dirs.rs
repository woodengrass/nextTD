use std::{io, path::Path};
use tempfile::TempDir;

pub struct ScratchDir {
    dir: TempDir,
    #[cfg(target_os = "macos")]
    _volume: Option<std::sync::Arc<Volume>>,
}

impl ScratchDir {
    pub fn path(&self) -> &Path {
        self.dir.path()
    }
}

pub fn scratch_dir(cross_device: bool) -> io::Result<ScratchDir> {
    let base = std::env::temp_dir();
    #[cfg(target_os = "linux")]
    let base = if cross_device {
        Path::new("/dev/shm")
    } else {
        &base
    };
    #[cfg(target_os = "macos")]
    let volume = cross_device.then(Volume::shared).transpose()?;
    #[cfg(target_os = "macos")]
    let base = volume
        .as_ref()
        .map_or(base, |v| v.root.path().join("mount"));
    let dir = tempfile::tempdir_in(base)?;
    if cross_device {
        use std::os::unix::fs::MetadataExt;
        assert_ne!(
            dir.path().metadata()?.dev(),
            std::env::temp_dir().metadata()?.dev()
        );
    }
    Ok(ScratchDir {
        dir,
        #[cfg(target_os = "macos")]
        _volume: volume,
    })
}

#[cfg(target_os = "macos")]
struct Volume {
    root: TempDir,
}

#[cfg(target_os = "macos")]
impl Volume {
    fn shared() -> io::Result<std::sync::Arc<Self>> {
        use std::sync::{Arc, Mutex, Weak};
        static ACTIVE: Mutex<Weak<Volume>> = Mutex::new(Weak::new());
        let mut active = ACTIVE.lock().unwrap();
        if let Some(volume) = active.upgrade() {
            return Ok(volume);
        }
        let root = tempfile::tempdir()?;
        let image = root.path().join("scratch.dmg");
        let mount = root.path().join("mount");
        std::fs::create_dir(&mount)?;
        Self::hdiutil(
            &[
                "create",
                "-size",
                "32m",
                "-fs",
                "APFS",
                "-volname",
                "tdnext-test",
            ],
            &[&image],
        )?;
        Self::hdiutil(
            &["attach", "-nobrowse", "-owners", "on", "-mountpoint"],
            &[&mount, &image],
        )?;
        let volume = Arc::new(Self { root });
        *active = Arc::downgrade(&volume);
        Ok(volume)
    }

    fn hdiutil(args: &[&str], paths: &[&Path]) -> io::Result<()> {
        let output = std::process::Command::new("/usr/bin/hdiutil")
            .args(args)
            .args(paths)
            .output()?;
        if !output.status.success() {
            return Err(io::Error::other(format!(
                "hdiutil {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            )));
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
impl Drop for Volume {
    fn drop(&mut self) {
        Self::hdiutil(&["detach"], &[&self.root.path().join("mount")])
            .expect("detach private test volume");
    }
}
