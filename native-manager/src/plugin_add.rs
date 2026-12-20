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
use crate::{Manager, Manifest, StateStore, catalog, is_executable_file, state_dir};

const RELEASE: &str = "release";

pub fn sync_release() -> Result<()> {
    sync(&state_dir::resolve_state_dir()?, true)
}

pub(crate) struct Source {
    expected: Option<String>,
    origin: String,
    path: Option<PathBuf>,
}
impl Source {
    fn release(id: &str, manifest: &Manifest) -> Result<Self> {
        Ok(Self {
            expected: Some(id.into()),
            origin: RELEASE.into(),
            path: Some(
                manifest
                    .directory
                    .clone()
                    .context("missing release package")?,
            ),
        })
    }
}

// Old snapshots contain only sets. A package already on disk belongs to the
// user, even if a release now offers the same ID.
pub(crate) fn sync(root: &Path, refresh: bool) -> Result<()> {
    let lock = lock_catalog(root)?;
    let state = StateStore::new(root.join("plugins.json")).read()?;
    if state.installed.is_empty()
        || (!refresh
            && state
                .installed
                .iter()
                .all(|id| state.sources.contains_key(id)))
    {
        return Ok(());
    }
    let (installed, invalid) = catalog::discover(&[&root.join("plugins")]);
    let (catalog, errors) = catalog::discover(&[&catalog::release_catalog()?]);
    let mut inputs = vec![];
    for id in &state.installed {
        let from_release = state.sources.get(id).is_some_and(|s| s == RELEASE);
        let migrate = !state.sources.contains_key(id)
            && !installed.contains_key(id)
            && !invalid.contains_key(id);
        if !(migrate || refresh && from_release) {
            continue;
        }
        if let Some(error) = errors.get(id) {
            bail!("{error}");
        }
        if let Some(m) = catalog.get(id) {
            inputs.push(Source::release(id, m)?);
        }
    }
    drop(lock);
    if !inputs.is_empty() {
        install(root, inputs, true, None, &mut |_| false)?;
    }
    Ok(())
}

pub(crate) fn resolve(manager: &Manager, args: &[&std::ffi::OsString]) -> Result<Vec<Source>> {
    let state = manager.state()?;
    let (catalog, errors) = catalog::discover(&[&catalog::release_catalog()?]);
    args.iter()
        .map(|arg| {
            let text = arg.to_str().context("Plugin source must be UTF-8")?;
            if let Some(error) = manager.errors.get(text).or_else(|| errors.get(text)) {
                bail!("{error}");
            }
            if let Some(m) = catalog.get(text)
                && (!state.installed.contains(text)
                    || state.sources.get(text).is_some_and(|s| s == RELEASE))
            {
                return Source::release(text, m);
            }
            let (expected, location) = if let Some(m) = manager.manifests.get(text) {
                let path = m.directory.as_ref().context("No plugin source")?;
                let origin = state
                    .sources
                    .get(text)
                    .cloned()
                    .unwrap_or_else(|| path.display().to_string());
                (Some(text.to_owned()), origin)
            } else {
                (None, text.to_owned())
            };
            if crate::source::has_scheme(&location) {
                return Ok(Source {
                    expected,
                    origin: location,
                    path: None,
                });
            }
            let path = Path::new(&location)
                .canonicalize()
                .with_context(|| format!("Plugin not found: {location}"))?;
            Ok(Source {
                expected,
                origin: path.display().to_string(),
                path: Some(path),
            })
        })
        .collect()
}

type Confirm<'a> = dyn FnMut(&str) -> Result<()> + 'a;

pub(crate) fn install(
    root: &Path,
    inputs: Vec<Source>,
    sync: bool,
    mut confirm: Option<&mut Confirm<'_>>,
    approve: &mut impl FnMut(&str) -> bool,
) -> Result<Vec<String>> {
    let work = Workspace::create(root)?;
    let mut staged = std::collections::BTreeMap::new();
    for (index, input) in inputs.into_iter().enumerate() {
        let (source, checksum) = match input.path {
            Some(path) => (path, None),
            None => {
                let (path, checksum) = crate::source::fetch_archive(&input.origin, &work.path)?;
                (path, Some(checksum))
            }
        };
        let candidate = work.path.join(format!("candidate-{index}"));
        fs::create_dir(&candidate)?;
        let archive = stage_local(&source, &candidate)
            .with_context(|| format!("staging {}", source.display()))?;
        let path = candidate.join("plugin.toml");
        let mut manifest = catalog::read_manifest(&path)
            .with_context(|| format!("reading plugin.toml from {}", source.display()))?;
        let id = manifest.id.clone();
        ensure!(
            input.expected.is_none_or(|name| name == id),
            "Source no longer provides the requested plugin"
        );
        ensure!(
            !staged.contains_key(&id),
            "Duplicate plugin id {id} in add request"
        );
        validate_package(&manifest, &candidate, archive)?;
        if let Some(checksum) = checksum {
            let preview = crate::source::preview(&input.origin, &manifest, &checksum)?;
            if let Some(confirm) = &mut confirm {
                confirm(&preview)?;
            } else {
                ensure!(approve(&preview), "Installation declined");
            }
        }
        catalog::absolutize_commands(&path, &mut manifest);
        staged.insert(id, (manifest, candidate, input.origin));
    }
    let (_catalog, destinations, lock) = mutation(root, staged.keys().map(String::as_str))?;
    let mut next = lock.read_state()?;
    let mut manager = Manager::discover(root.to_owned(), None)?;
    let mut changes = vec![];
    let mut messages = vec![];
    let mut ids = vec![];
    for ((id, (manifest, candidate, origin)), destination) in staged.into_iter().zip(destinations) {
        if sync
            && (!next.installed.contains(&id)
                || match next.sources.get(&id) {
                    Some(s) => s != RELEASE,
                    None => destination.exists(),
                })
        {
            continue;
        }
        if !sync {
            if let Some(error) = manager.errors.get(&id) {
                bail!("{error}");
            }
            next.enabled.insert(id.clone());
            manager.manifests.insert(id.clone(), manifest);
        }
        let previous = next.sources.insert(id.clone(), origin.clone());
        if !next.installed.insert(id.clone()) && !sync && previous.as_deref() != Some(&origin) {
            messages.push(format!(
                "{id}: source changed from {} to {origin}",
                previous.as_deref().unwrap_or("legacy package")
            ));
        }
        changes.push(Change::new(destination, Some(candidate))?);
        ids.push(id);
    }
    let mut tools = vec![];
    if !sync {
        manager.validate_enabled(&ids, &next.enabled)?;
        tools = manager.check_dependencies(&ids, approve)?;
        for id in &ids {
            for program in programs(&manager.manifests[id]) {
                ensure!(
                    manager.executable(program).is_some(),
                    "Plugin '{id}' needs '{program}', which is missing or not executable"
                );
            }
        }
    }
    if sync {
        for id in &next.installed {
            if !next.sources.contains_key(id)
                && let Some(directory) = manager
                    .manifests
                    .get(id)
                    .and_then(|m| m.directory.as_ref())
                    .filter(|path| path.starts_with(root.join("plugins")))
            {
                next.sources
                    .insert(id.clone(), directory.display().to_string());
            }
        }
    }
    publish(&work, changes, &lock, &next)?;
    for tool in tools {
        tool.commit();
    }
    for message in messages {
        warn(message);
    }
    Ok(ids)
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

fn mutation<'a>(
    root: &Path,
    ids: impl Iterator<Item = &'a str>,
) -> Result<(File, Vec<PathBuf>, crate::state::StateLock)> {
    let plugins = root.join("plugins");
    let catalog_lock = File::open(root)?;
    lock_with_timeout("Plugin catalog", root, || catalog_lock.try_lock_exclusive())?;
    let destinations = ids
        .map(|id| {
            ensure!(catalog::is_id(id), "Invalid plugin ID: {id}");
            destination_for(&plugins, id)
        })
        .collect::<Result<Vec<_>>>()?;
    let store = StateStore::new(root.join("plugins.json"));
    let lock = store.lock_checked(|state| {
        for destination in &destinations {
            if destination.exists() {
                ensure!(
                    !state.starts_with(destination.canonicalize()?),
                    "Cannot replace {}: it contains plugin state {}",
                    destination.display(),
                    state.display()
                );
            }
        }
        Ok(())
    })?;
    Ok((catalog_lock, destinations, lock))
}

pub(crate) fn remove(
    root: &Path,
    id: &str,
    preview: Option<&std::collections::BTreeSet<String>>,
) -> Result<Vec<String>> {
    let work = Workspace::create(root)?;
    let (_catalog, mut destinations, lock) = mutation(root, std::iter::once(id))?;
    let destination = destinations.pop().context("missing removal destination")?;
    let mut next = lock.read_state()?;
    ensure!(next.installed.remove(id), "Plugin not found: {id}");
    next.sources.remove(id);
    let affected = if next.enabled.remove(id) {
        vec![id.to_owned()]
    } else {
        vec![]
    };
    let current = affected.iter().cloned().collect();
    if preview.is_some_and(|p| p != &current) {
        return Err(crate::ChangedPreview(current).into());
    }
    if destination.exists() {
        publish(&work, vec![Change::new(destination, None)?], &lock, &next)?;
    } else {
        lock.replace(&next)?.sync()?;
    }
    Ok(affected)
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
struct Change {
    destination: PathBuf,
    candidate_inode: u64,
    updating: bool,
    #[serde(default)]
    candidate: Option<PathBuf>,
    #[serde(default)]
    removing: bool,
}
impl Change {
    fn new(destination: PathBuf, candidate: Option<PathBuf>) -> Result<Self> {
        let updating = metadata_if_present(&destination)?.is_some();
        let candidate_inode = match &candidate {
            Some(path) => path.metadata()?.ino(),
            None => 0,
        };
        Ok(Self {
            destination,
            updating,
            candidate_inode,
            removing: candidate.is_none(),
            candidate,
        })
    }
    fn apply(&self, work: &Path) -> io::Result<()> {
        let candidate = self
            .candidate
            .clone()
            .unwrap_or_else(|| work.join("package"));
        if self.removing {
            fs::rename(&self.destination, candidate)
        } else if self.updating {
            exchange(&candidate, &self.destination)
        } else {
            fs::rename(candidate, &self.destination)
        }
    }
    fn rollback(&self, work: &Path) -> Result<()> {
        let candidate = self
            .candidate
            .clone()
            .unwrap_or_else(|| work.join("package"));
        if self.removing {
            if candidate.exists() {
                fs::rename(candidate, &self.destination)?;
            }
        } else if metadata_if_present(&self.destination)?
            .is_some_and(|m| m.ino() == self.candidate_inode)
        {
            if self.updating {
                exchange(&candidate, &self.destination)?;
            } else {
                fs::rename(&self.destination, candidate)?;
            }
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
struct Publication {
    pending_state: PathBuf,
    changes: Vec<Change>,
}

fn recover(work: &Path) -> Result<()> {
    let journal = work.join(JOURNAL);
    // Previous releases journaled one package beside pending_state.
    let value: serde_json::Value = serde_json::from_reader(File::open(&journal)?)?;
    let publication: Publication = if value.get("changes").is_some() {
        serde_json::from_value(value)?
    } else {
        Publication {
            pending_state: serde_json::from_value(value["pending_state"].clone())?,
            changes: vec![serde_json::from_value(value)?],
        }
    };
    publication.finish(work)?;
    match fs::remove_file(journal) {
        Ok(()) => reap_workspace(work),
        Err(error) => warn(error),
    }
    Ok(())
}
impl Publication {
    fn finish(&self, work: &Path) -> Result<()> {
        if metadata_if_present(&self.pending_state)?.is_some() {
            for change in self.changes.iter().rev() {
                change.rollback(work)?;
            }
            fs::remove_file(&self.pending_state)?;
        }
        Ok(())
    }
}
fn publish(
    work: &Workspace,
    changes: Vec<Change>,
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
        changes,
        pending_state: lock
            .path()
            .with_file_name(name.path().file_name().context("state staging name")?),
    };
    let record = tempfile::NamedTempFile::new_in(&work.path)?;
    serde_json::to_writer(record.as_file(), &publication)?;
    record.as_file().sync_all()?;
    record.persist(&journal)?;
    let result = (|| {
        lock.stage_at(&publication.pending_state, next)?;
        for change in &publication.changes {
            change.apply(&work.path)?;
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
                .finish(&work.path)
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
