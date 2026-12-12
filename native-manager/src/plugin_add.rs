//! Stage and validate a package before publishing it and enabling its plugin.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use flate2::read::MultiGzDecoder;
use rustix::fs::{CWD, RenameFlags, renameat_with};

use crate::{Manager, Manifest, StateStore, catalog, is_executable_file, order_set, state_dir};

/// Add a local directory or `.tar.gz` release to the current state directory.
pub fn add_local_plugin(
    source: &Path,
    before_install: impl FnOnce(&Manifest) -> Result<()>,
) -> Result<String> {
    let staged = tempfile::tempdir().context("creating plugin staging directory")?;
    let archive = stage_local(source, staged.path())
        .with_context(|| format!("staging {}", source.display()))?;
    let manifest = catalog::read_manifest(&staged.path().join("plugin.toml"))
        .with_context(|| format!("reading plugin.toml from {}", source.display()))?;
    ensure!(
        !catalog::builtin_manifests()?.contains_key(&manifest.id),
        "Plugin ID '{}' belongs to a bundled plugin",
        manifest.id
    );
    validate_package(&manifest, staged.path(), archive)?;
    before_install(&manifest)?;
    install_staged(staged.path(), manifest)
}

fn stage_local(source: &Path, target: &Path) -> Result<bool> {
    let metadata = source.metadata()?;
    if metadata.is_dir() {
        let source = source.canonicalize()?;
        ensure!(
            !target.canonicalize()?.starts_with(&source),
            "temporary directory must be outside the source directory"
        );
        copy_directory(&source, target)?;
        return Ok(false);
    }
    ensure!(
        metadata.is_file()
            && source
                .file_name()
                .is_some_and(|name| name.as_encoded_bytes().ends_with(b".tar.gz")),
        "expected a local plugin directory or .tar.gz archive"
    );
    unpack_archive(source, target)?;
    Ok(true)
}

fn copy_directory(source: &Path, target: &Path) -> Result<()> {
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let path = entry.path();
        let destination = target.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            fs::create_dir(&destination)?;
            copy_directory(&path, &destination)?;
        } else {
            ensure!(kind.is_file(), "{} is not a regular file", path.display());
            let mut input = OpenOptions::new()
                .read(true)
                .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
                .open(&path)?;
            let mode = input.metadata()?.permissions().mode();
            write_file(&destination, &mut input, mode)?;
        }
    }
    Ok(())
}

fn write_file(destination: &Path, input: &mut impl io::Read, mode: u32) -> io::Result<()> {
    let mut output = File::create_new(destination)?;
    io::copy(input, &mut output)?;
    output.set_permissions(fs::Permissions::from_mode(mode & 0o777))
}

fn is_relative(path: &Path) -> bool {
    path.components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
}

fn unpack_archive(source: &Path, target: &Path) -> Result<()> {
    let mut archive = tar::Archive::new(MultiGzDecoder::new(File::open(source)?));
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?;
        ensure!(
            is_relative(&path),
            "archive entry {} must stay inside the plugin directory",
            path.display()
        );
        let destination = target.join(&path);
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            fs::create_dir_all(&destination)?;
        } else {
            ensure!(kind.is_file(), "{} is not a regular file", path.display());
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
            }
            let mode = entry.header().mode()?;
            write_file(&destination, &mut entry, mode)?;
        }
    }
    // Tar ends before the gzip trailer; read through it to check integrity.
    io::copy(&mut archive.into_inner(), &mut io::sink())?;
    Ok(())
}

fn validate_package(manifest: &Manifest, directory: &Path, archive: bool) -> Result<()> {
    let host = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "linux-x86_64",
        ("macos", "aarch64") => "macos-arm64",
        (os, arch) => bail!("Plugin installation is unsupported on {os}/{arch}"),
    };
    if let Some(platform) = &manifest.platform {
        ensure!(
            platform == host,
            "Plugin platform '{platform}' does not match this platform ('{host}')"
        );
    } else {
        ensure!(
            !archive,
            "Plugin archives must declare platform in plugin.toml"
        );
    }
    for program in executables(manifest).filter(|program| program.contains('/')) {
        ensure!(
            is_relative(Path::new(program)),
            "Executable path '{program}' must stay inside the plugin directory"
        );
        ensure!(
            is_executable_file(&directory.join(program)),
            "'{program}' is missing or not executable"
        );
    }
    Ok(())
}

fn executables(manifest: &Manifest) -> impl Iterator<Item = &str> {
    manifest
        .command
        .iter()
        .chain(manifest.ipc.iter().filter_map(|ipc| ipc.companion.first()))
        .chain(&manifest.requires_executables)
        .map(String::as_str)
}

fn install_staged(staged: &Path, mut manifest: Manifest) -> Result<String> {
    let root = state_dir::resolve_state_dir()?;
    let plugins = root.join("plugins");
    let store = StateStore::new(root.join("plugins.json"));
    let lock = store.lock()?;
    let mut next = lock.read_state()?;
    let id = manifest.id.clone();
    let destination = destination_for(&plugins, &id)?;
    let mut manager = Manager::at(root)?;
    catalog::absolutize_commands(&staged.join("plugin.toml"), &mut manifest);
    manager.manifests.insert(id.clone(), manifest);
    manager.errors.remove(&id);
    let order = manager.enable_order(&id, &next)?;
    for name in &order {
        for program in executables(&manager.manifests[name]) {
            ensure!(
                manager.executable(program).is_some(),
                "Plugin '{name}' needs '{program}', which is missing or not executable"
            );
        }
    }
    let additions = order_set(&order);
    next.installed.extend(additions.iter().cloned());
    next.enabled.extend(additions);
    publish(&plugins, &destination, staged, &lock, &next)?;
    Ok(id)
}

// Older installs could use a folder name different from the manifest ID.
fn destination_for(plugins: &Path, id: &str) -> Result<PathBuf> {
    let default = plugins.join(id);
    let mut claim = None;
    match fs::read_dir(plugins) {
        Ok(entries) => {
            for entry in entries {
                let path = entry?.path();
                if path.is_dir()
                    && catalog::declared_id(&path.join("plugin.toml")).as_deref() == Some(id)
                {
                    ensure!(
                        claim.is_none(),
                        "Multiple installed directories claim plugin ID '{id}'"
                    );
                    claim = Some(path);
                }
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => (),
        Err(error) => return Err(error.into()),
    }
    let destination = claim.unwrap_or(default);
    if let Some(metadata) = metadata_if_present(&destination)? {
        ensure!(
            metadata.is_dir()
                && catalog::declared_id(&destination.join("plugin.toml")).as_deref() == Some(id),
            "Cannot replace {}: it is not an installed directory for '{id}'",
            destination.display()
        );
    }
    ensure!(
        destination.to_str().is_some(),
        "Plugin install path must be UTF-8"
    );
    Ok(destination)
}

fn metadata_if_present(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match path.symlink_metadata() {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn exchange(from: &Path, to: &Path) -> io::Result<()> {
    renameat_with(CWD, from, CWD, to, RenameFlags::EXCHANGE).map_err(Into::into)
}

fn publish(
    plugins: &Path,
    destination: &Path,
    staged: &Path,
    lock: &crate::state::StateLock,
    next: &crate::State,
) -> Result<()> {
    fs::create_dir_all(plugins)?;
    // The nested package is on the target filesystem but invisible to discovery.
    let work = tempfile::tempdir_in(plugins)?;
    let candidate = work.path().join("package");
    fs::create_dir(&candidate)?;
    copy_directory(staged, &candidate)?;
    let updating = metadata_if_present(destination)?.is_some();
    let result = if updating {
        exchange(&candidate, destination)
    } else {
        fs::rename(&candidate, destination)
    };
    result.with_context(|| format!("publishing {}", destination.display()))?;
    let committed = match lock.replace(next) {
        Ok(committed) => committed,
        Err(error) => {
            let rollback = if updating {
                exchange(&candidate, destination)
            } else {
                fs::rename(destination, &candidate)
            };
            if let Err(rollback) = rollback {
                let retained = work.keep();
                return Err(error.context(format!(
                    "Could not roll back {}: {rollback}; retained {}",
                    destination.display(),
                    retained.display()
                )));
            }
            return Err(error);
        }
    };
    // State rename committed both changes; a durability warning cannot undo it.
    if let Err(error) = committed.sync() {
        eprintln!("tdnext: {error:#}");
    }
    Ok(())
}
