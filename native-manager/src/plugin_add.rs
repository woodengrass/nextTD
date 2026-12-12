//! Stage and validate a package before publishing it and enabling its plugin.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{
    DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _,
};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use flate2::read::MultiGzDecoder;
use fs2::FileExt;
use rustix::fs::{CWD, RenameFlags, renameat_with};
use serde::{Deserialize, Serialize};

use crate::state::lock_with_timeout;
use crate::{Manager, Manifest, StateStore, catalog, is_executable_file, order_set, state_dir};

/// Stage a directory or `.tar.gz` release. Downloads can be placed in the
/// supplied workspace so an interrupted operation can be cleaned up together.
pub fn add_plugin(
    source: impl FnOnce(&Path) -> Result<PathBuf>,
    before_install: impl FnOnce(&Manifest, &[Manifest]) -> Result<()>,
) -> Result<String> {
    let root = state_dir::resolve_state_dir()?;
    let work = Workspace::create(&root)?;
    let source = source(&work.path)?;
    let staged = work.path.join("package");
    fs::create_dir(&staged)?;
    let archive =
        stage_local(&source, &staged).with_context(|| format!("staging {}", source.display()))?;
    let manifest = catalog::read_manifest(&staged.join("plugin.toml"))
        .with_context(|| format!("reading plugin.toml from {}", source.display()))?;
    ensure!(
        !catalog::builtin_manifests()?.contains_key(&manifest.id),
        "Plugin ID '{}' belongs to a bundled plugin",
        manifest.id
    );
    validate_package(&manifest, &staged, archive)?;
    let preview = {
        let mut manager = Manager::at(root.clone())?;
        let state = manager.state()?;
        let order = prepare_enable(&mut manager, &staged, &manifest, &state)?;
        added_dependencies(&manager, &order, &manifest.id, &state)
            .cloned()
            .collect::<Vec<_>>()
    };
    before_install(&manifest, &preview)?;
    install_staged(&root, &work, &staged, &manifest, &preview)?;
    Ok(manifest.id)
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
    for program in programs(manifest)
        .chain(manifest.requires_executables.iter().map(String::as_str))
        .filter(|program| program.contains('/'))
    {
        ensure!(
            is_relative(Path::new(program)),
            "Executable path '{program}' must stay inside the plugin directory"
        );
        ensure!(
            directory
                .join(program)
                .metadata()
                .is_ok_and(|metadata| { metadata.permissions().mode() & 0o100 != 0 })
                && is_executable_file(&directory.join(program)),
            "'{program}' is missing or not executable by the package owner"
        );
    }
    Ok(())
}

fn programs(manifest: &Manifest) -> impl Iterator<Item = &str> {
    manifest
        .command
        .iter()
        .chain(manifest.ipc.iter().filter_map(|ipc| ipc.companion.first()))
        .map(String::as_str)
}

fn prepare_enable(
    manager: &mut Manager,
    staged: &Path,
    manifest: &Manifest,
    state: &crate::State,
) -> Result<Vec<String>> {
    let mut candidate = manifest.clone();
    catalog::absolutize_commands(&staged.join("plugin.toml"), &mut candidate);
    manager.manifests.insert(manifest.id.clone(), candidate);
    manager.errors.remove(&manifest.id);
    manager.enable_order(&manifest.id, state)
}

fn added_dependencies<'a>(
    manager: &'a Manager,
    order: &'a [String],
    id: &'a str,
    state: &'a crate::State,
) -> impl Iterator<Item = &'a Manifest> {
    order
        .iter()
        .filter(move |name| name.as_str() != id && !state.enabled.contains(*name))
        .map(|name| &manager.manifests[name])
}

fn install_staged(
    root: &Path,
    work: &Workspace,
    staged: &Path,
    manifest: &Manifest,
    preview: &[Manifest],
) -> Result<()> {
    let plugins = root.join("plugins");
    let catalog_lock = File::open(root)?;
    lock_with_timeout("Plugin catalog", root, || catalog_lock.try_lock_exclusive())?;
    let destination = destination_for(&plugins, &manifest.id)?;
    let store = StateStore::new(root.join("plugins.json"));
    let lock = store.lock_checked(|state| {
        if destination.exists() {
            ensure!(
                !state.starts_with(destination.canonicalize()?),
                "Cannot replace {}: it contains plugin state {}",
                destination.display(),
                state.display()
            );
        }
        Ok(())
    })?;
    let mut next = lock.read_state()?;
    let mut manager = Manager::discover(root.to_owned(), None)?;
    let order = prepare_enable(&mut manager, staged, manifest, &next)?;
    ensure!(
        added_dependencies(&manager, &order, &manifest.id, &next).eq(preview),
        "Plugins to enable changed; retry plugin add"
    );
    if let Some((name, program)) = manager.missing_dependencies(&order)?.first() {
        bail!("Plugin '{name}' needs '{program}', which is missing or not executable");
    }
    for name in &order {
        for program in programs(&manager.manifests[name]) {
            ensure!(
                manager.executable(program).is_some(),
                "Plugin '{name}' needs '{program}', which is missing or not executable"
            );
        }
    }
    let additions = order_set(&order);
    next.installed.extend(additions.iter().cloned());
    next.enabled.extend(additions);
    publish(work, &destination, staged, &lock, &next)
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

const WORKSPACE: &str = ".tdnext-plugin-add";
const JOURNAL: &str = "publish.json";
const MARKER: &str = "tdnext-workspace-v1";

/// Recover an interrupted add even when the CLI command doesn't load a catalog.
pub fn recover_plugin_add() -> Result<()> {
    let root = state_dir::resolve_state_dir()?;
    if root.join("plugins").join(WORKSPACE).exists() {
        lock_catalog(&root)?;
    }
    Ok(())
}

struct Workspace {
    path: PathBuf,
    _lock: File,
    created_plugins: bool,
    created_root: bool,
}

impl Workspace {
    fn create(root: &Path) -> Result<Self> {
        let created_root = !root.exists();
        let plugins = root.join("plugins");
        let created_plugins = !plugins.exists();
        fs::create_dir_all(root)?;
        // Recover before starting another add. Take the exclusive catalog lock
        // during setup so readers cannot reap a stage before it gets its lock.
        let catalog_lock = File::open(root)?;
        lock_with_timeout("Plugin catalog", root, || catalog_lock.try_lock_exclusive())?;
        recover_workspace(&plugins.join(WORKSPACE))?;
        fs::create_dir_all(&plugins)?;
        let path = plugins.join(WORKSPACE);
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .with_context(|| {
                format!(
                    "Cannot stage a plugin in {}; another add may be in progress",
                    path.display()
                )
            })?;
        let lock = open_workspace(&path)?;
        lock.lock_exclusive()?;
        let work = Self {
            path,
            _lock: lock,
            created_plugins,
            created_root,
        };
        File::create_new(work.path.join(MARKER))?;
        Ok(work)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        // A journal that could not be resolved is needed on the next load.
        if !self.path.join(JOURNAL).exists() {
            clean_workspace_best_effort(&self.path);
        }
        if self.created_plugins
            && let Some(plugins) = self.path.parent()
        {
            let _ = fs::remove_dir(plugins);
            if self.created_root
                && let Some(root) = plugins.parent()
            {
                let _ = fs::remove_dir(root);
            }
        }
    }
}

fn open_workspace(path: &Path) -> io::Result<File> {
    File::options()
        .read(true)
        .custom_flags((rustix::fs::OFlags::DIRECTORY | rustix::fs::OFlags::NOFOLLOW).bits() as i32)
        .open(path)
}

/// Hold a stable package catalog while the manager uses its manifests and state.
pub(crate) fn lock_catalog(root: &Path) -> Result<Option<File>> {
    let lock = match File::open(root) {
        Ok(lock) => lock,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    lock_with_timeout("Plugin catalog", root, || FileExt::try_lock_shared(&lock))?;
    let work = root.join("plugins").join(WORKSPACE);
    if work.join(MARKER).is_file() && work.join(JOURNAL).is_file() {
        // Publication is the only phase that writes the journal, under the
        // exclusive catalog lock. Seeing it here means the writer stopped.
        FileExt::unlock(&lock)?;
        lock_with_timeout("Plugin catalog", root, || lock.try_lock_exclusive())?;
        recover_workspace(&work)?;
        lock_with_timeout("Plugin catalog", root, || FileExt::try_lock_shared(&lock))?;
    } else {
        reap_workspace(&work);
    }
    Ok(Some(lock))
}

fn recover_workspace(work: &Path) -> Result<()> {
    if work.join(MARKER).is_file() && work.join(JOURNAL).is_file() {
        recover(work)?;
    } else {
        reap_workspace(work);
    }
    Ok(())
}

fn reap_workspace(work: &Path) {
    // Do not wait for an add that is copying, downloading or prompting.
    match open_workspace(work) {
        Ok(stage) => match stage.try_lock_exclusive() {
            Ok(()) => clean_workspace_best_effort(work),
            Err(error) if error.kind() == ErrorKind::WouldBlock => (),
            Err(error) => warn(error),
        },
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => (),
        Err(error) => warn(error),
    }
}

fn clean_workspace_best_effort(work: &Path) {
    if let Err(error) = clean_workspace(work) {
        warn(format!(
            "Cannot clean plugin staging {}: {error}",
            work.display()
        ));
    }
}

fn clean_workspace(work: &Path) -> io::Result<()> {
    let marker = work.join(MARKER);
    if marker.is_file() {
        // Keep the marker until the rest is gone, so an interrupted cleanup
        // can itself be retried.
        for entry in fs::read_dir(work)? {
            let entry = entry?;
            if entry.path() == marker {
                continue;
            }
            remove_entry(&entry)?;
        }
        fs::remove_file(marker)?;
    }
    match fs::remove_dir(work) {
        Ok(()) => Ok(()),
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::DirectoryNotEmpty
            ) =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

fn remove_entry(entry: &fs::DirEntry) -> io::Result<()> {
    let path = entry.path();
    if !entry.file_type()?.is_dir() {
        return fs::remove_file(path);
    }
    let metadata = path.symlink_metadata()?;
    let permissions = metadata.permissions();
    if metadata.uid() == rustix::process::geteuid().as_raw() && permissions.mode() & 0o700 != 0o700
    {
        fs::set_permissions(
            &path,
            fs::Permissions::from_mode(permissions.mode() | 0o700),
        )?;
    }
    for child in fs::read_dir(&path)? {
        remove_entry(&child?)?;
    }
    fs::remove_dir(path)
}

#[derive(Deserialize, Serialize)]
struct Publication {
    destination: PathBuf,
    pending_state: PathBuf,
    candidate_inode: u64,
    updating: bool,
}

fn recover(work: &Path) -> Result<()> {
    let journal = work.join(JOURNAL);
    let publication: Publication = serde_json::from_reader(File::open(&journal)?)?;
    publication.finish(&work.join("package"))?;
    match fs::remove_file(journal) {
        Ok(()) => reap_workspace(work),
        Err(error) => warn(error),
    }
    Ok(())
}

impl Publication {
    fn finish(&self, candidate: &Path) -> Result<()> {
        if metadata_if_present(&self.pending_state)?.is_some() {
            // A pending snapshot means the state rename hasn't committed.
            // Inode identity distinguishes a published candidate from the old
            // directory, even for an update with identical state or version.
            if metadata_if_present(&self.destination)?
                .is_some_and(|metadata| metadata.ino() == self.candidate_inode)
            {
                if self.updating {
                    exchange(candidate, &self.destination)?;
                } else {
                    fs::rename(&self.destination, candidate)?;
                }
            }
            fs::remove_file(&self.pending_state)?;
        }
        Ok(())
    }
}

fn publish(
    work: &Workspace,
    destination: &Path,
    candidate: &Path,
    lock: &crate::state::StateLock,
    next: &crate::State,
) -> Result<()> {
    // Prepare the state on its own filesystem, including when plugins.json is a
    // symlink. Record its temporary name before any interruption can leak it.
    let name = tempfile::Builder::new()
        .prefix(".tdnext-plugin-add-")
        .tempfile_in(&work.path)?;
    let journal = work.path.join(JOURNAL);
    let publication = Publication {
        destination: destination.to_owned(),
        pending_state: lock
            .path()
            .with_file_name(name.path().file_name().context("state staging name")?),
        candidate_inode: candidate.metadata()?.ino(),
        updating: metadata_if_present(destination)?.is_some(),
    };
    let record = tempfile::NamedTempFile::new_in(&work.path)?;
    serde_json::to_writer(record.as_file(), &publication)?;
    record.as_file().sync_all()?;
    record.persist(&journal)?;
    let result = (|| {
        lock.stage_at(&publication.pending_state, next)?;
        if publication.updating {
            exchange(candidate, destination)?;
        } else {
            fs::rename(candidate, destination)?;
        }
        lock.commit_staged(&publication.pending_state)
    })();
    match result {
        Ok(committed) => {
            // The snapshot rename committed the package and enabled state.
            if let Err(error) = committed.sync() {
                warn(error);
            }
            if let Err(error) = fs::remove_file(journal) {
                warn(error);
            }
            Ok(())
        }
        Err(error) => {
            publication
                .finish(candidate)
                .context("recovering plugin publication")?;
            fs::remove_file(journal)?;
            Err(error)
        }
    }
}

fn warn(error: impl std::fmt::Display) {
    use std::io::Write as _;
    let _ = writeln!(io::stderr().lock(), "tdnext: {error:#}");
}
