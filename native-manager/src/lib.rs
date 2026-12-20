//! Native plugin lifecycle manager: discovery, graph, compatibility,
//! add/enable/disable/remove, preservation, and diagnostics.
//!
//! Settings and the CLI share this contract. The installer track owns
//! `installer.rs`; the manager only calls its three functions to describe,
//! install, and verify external executables after explicit approval.

#[path = "../../native-common/bindings.rs"]
pub mod bindings;
pub mod catalog;
#[path = "../../native-common/executable_path.rs"]
mod executable_path;
pub mod graph;
pub mod installer;
mod plugin_add;
pub mod source;
pub mod state;
mod state_dir;
#[path = "../../native-common/view_names.rs"]
mod view_names;

pub use catalog::Manifest;
pub use executable_path::current_exe;
pub use plugin_add::{recover_plugin_add, sync_release};
pub use state::State;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use state::StateStore;

/// Lifecycle transition applied transactionally; persisted state is untouched
/// when the transition fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Add,
    Enable,
    Disable,
    Remove,
}

/// A confirmation no longer describes the target under the mutation lock.
#[derive(Debug)]
pub struct ChangedPreview(pub BTreeSet<String>);
impl std::fmt::Display for ChangedPreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Affected plugins changed; confirm the new list")
    }
}
impl std::error::Error for ChangedPreview {}

/// Catalog, state, and local binaries rooted at one state directory.
#[derive(Debug)]
pub struct Manager {
    pub root: PathBuf,
    pub manifests: BTreeMap<String, Manifest>,
    pub errors: BTreeMap<String, String>,
    store: StateStore,
    bin: PathBuf,
    _catalog_lock: Option<std::fs::File>,
}

impl Manager {
    /// Load from the resolved state directory: `TDNEXT_STATE_DIR`, the
    /// checkout `state/` directory, or the XDG data location. Materialize
    /// legacy release packages before exposing them to callers.
    pub fn load() -> Result<Self> {
        let root = state_dir::resolve_state_dir()?;
        plugin_add::sync(&root, false)?;
        Self::at(root)
    }

    /// Load with an explicit state-directory root.
    pub fn at(root: PathBuf) -> Result<Self> {
        let root = if root.is_absolute() {
            root
        } else {
            std::env::current_dir()?.join(root)
        };
        let catalog_lock = plugin_add::lock_catalog(&root)?;
        Self::discover(root, catalog_lock)
    }

    fn discover(root: PathBuf, catalog_lock: Option<std::fs::File>) -> Result<Self> {
        let (mut manifests, mut errors) = catalog::discover(&[&root.join("plugins")]);
        let state = StateStore::new(root.join("plugins.json"));
        let snapshot = state.read()?;
        let (available, invalid) = catalog::discover(&[&catalog::release_catalog()?]);
        for (id, manifest) in available {
            if !errors.contains_key(&id) && !snapshot.sources.contains_key(&id) {
                manifests.entry(id).or_insert(manifest);
            }
        }
        for (id, error) in invalid {
            if !manifests.contains_key(&id) {
                errors.insert(id, error);
            }
        }
        Ok(Self {
            store: state,
            bin: root.join("bin"),
            root,
            manifests,
            errors,
            _catalog_lock: catalog_lock,
        })
    }

    /// Read the persisted installed/enabled snapshot.
    pub fn state(&self) -> Result<State> {
        self.store.read()
    }

    /// Resolve an executable by bare name: `state/bin` first, then the
    /// directory beside the running executable, then `PATH`. Absolute and
    /// relative paths containing a separator are checked directly.
    #[must_use]
    pub fn executable(&self, name: &str) -> Option<PathBuf> {
        if name.contains('/') {
            let path = PathBuf::from(name);
            return is_executable_file(&path).then_some(path);
        }
        if name.is_empty() {
            return None;
        }
        let local = self.bin.join(name);
        if is_executable_file(&local) {
            return Some(local);
        }
        if let Ok(current) = current_exe()
            && let Some(dir) = current.parent()
        {
            let sibling = dir.join(name);
            if is_executable_file(&sibling) {
                return Some(sibling);
            }
        }
        find_on_path(name)
    }

    pub fn affected(&self, id: &str) -> Result<BTreeSet<String>> {
        let state = self.state()?;
        Ok(state
            .enabled
            .into_iter()
            .filter(|name| name == id)
            .collect())
    }

    pub fn apply_previewed(
        self,
        action: Action,
        id: &str,
        protected: &BTreeSet<String>,
        preview: Option<&BTreeSet<String>>,
        approve: impl FnMut(&str) -> bool,
    ) -> Result<Vec<String>> {
        if protected.contains(id) && matches!(action, Action::Add | Action::Remove) {
            bail!("Refusing to disturb protected plugins: {id}");
        }
        if matches!(action, Action::Enable | Action::Disable) {
            return self.toggle(action == Action::Enable, id, protected);
        }
        if action == Action::Remove {
            let root = self.root.clone();
            drop(self);
            return plugin_add::remove(&root, id, preview);
        }
        let mut approve = approve;
        let source = std::ffi::OsString::from(id);
        let root = self.root.clone();
        let inputs = plugin_add::resolve(&self, &[&source])?;
        drop(self);
        plugin_add::install(&root, inputs, false, None, &mut approve)
    }

    pub fn add(
        self,
        sources: &[&std::ffi::OsString],
        mut confirm: impl FnMut(&str) -> Result<()>,
        mut approve: impl FnMut(&str) -> bool,
    ) -> Result<Vec<String>> {
        let inputs = plugin_add::resolve(&self, sources)?;
        let root = self.root.clone();
        drop(self);
        plugin_add::install(&root, inputs, false, Some(&mut confirm), &mut approve)
    }

    fn toggle(&self, enable: bool, id: &str, protected: &BTreeSet<String>) -> Result<Vec<String>> {
        let guard = self.store.lock()?;
        let mut state = guard.read_state()?;
        if !state.installed.contains(id) {
            bail!("Plugin '{id}' has not been added. Run: tdnext add {id}");
        }
        if enable {
            state.enabled.insert(id.into());
            let order = [id.to_owned()];
            self.validate_enabled(&order, &state.enabled)?;
            if let Some((name, program)) = self.missing_dependencies(&order)?.first() {
                bail!(
                    "Plugin '{name}' needs '{program}', which is missing or not executable. Run: tdnext add {id}"
                );
            }
        } else {
            if protected.contains(id) {
                bail!("Refusing to disturb protected plugins: {id}");
            }
            if !state.enabled.remove(id) {
                return Ok(vec![]);
            }
        }
        guard.replace(&state)?.sync()?;
        Ok(vec![id.into()])
    }

    /// Install missing external executables (with approval) and verify every
    /// required executable resolves, rejecting a broken btop replacement.
    fn check_dependencies(
        &self,
        order: &[String],
        approve: &mut impl FnMut(&str) -> bool,
    ) -> Result<Vec<installer::PendingTool>> {
        let downloads = self
            .missing_dependencies(order)?
            .into_iter()
            .map(|(_, executable)| Ok((executable, installer::description(executable, &self.bin)?)))
            .collect::<Result<Vec<_>>>()?;
        for (_, prompt) in &downloads {
            if !approve(prompt) {
                bail!("Installation declined; plugin state was not changed");
            }
        }
        downloads
            .into_iter()
            .map(|(executable, _)| installer::install(executable, &self.bin))
            .collect()
    }

    /// Check required tools and report what is missing without installing anything.
    fn missing_dependencies(&self, order: &[String]) -> Result<Vec<(&str, &str)>> {
        let mut missing = Vec::new();
        let mut seen = BTreeSet::new();
        for name in order {
            let manifest = &self.manifests[name];
            for executable in &manifest.requires_executables {
                let relative = executable.contains('/') && Path::new(executable).is_relative();
                let directory = manifest.directory.as_deref().filter(|_| relative);
                if !seen.insert((directory, executable)) {
                    continue;
                }
                // Legacy manifests could reference tools relative to the caller's cwd.
                let binary = directory
                    .map(|dir| dir.join(executable))
                    .filter(|path| is_executable_file(path))
                    .or_else(|| self.executable(executable));
                match binary {
                    Some(path) if executable == "btop" => installer::check_btop(&path)?,
                    Some(_) => (),
                    None => missing.push((manifest.id.as_str(), executable.as_str())),
                }
            }
        }
        Ok(missing)
    }

    fn validate_enabled(&self, ids: &[String], enabled: &BTreeSet<String>) -> Result<()> {
        for id in ids {
            if let Some(error) = self.errors.get(id) {
                bail!("{error}");
            }
        }
        let mut names = view_names::ViewNames::default();
        let mut hosts = 0;
        for m in self.manifests.values().filter(|m| enabled.contains(&m.id)) {
            match m.role() {
                catalog::ROLE_HOST => hosts += 1,
                catalog::ROLE_VIEW => names.check(&m.id, &m.name, m.placement == "header")?,
                _ => (),
            }
        }
        if hosts > 1 {
            bail!("Exactly one desktop host may be enabled; disable the current host first");
        }
        self.validate_bindings(enabled)?;
        let (_, missing) = graph::readiness(&self.manifests, enabled);
        let blocked = ids
            .iter()
            .filter_map(|id| missing.get(id).map(|why| format!("{id}: {why}")))
            .collect::<Vec<_>>();
        if !blocked.is_empty() {
            bail!("{}", blocked.join("; "));
        }
        Ok(())
    }

    pub fn validate_bindings(&self, enabled: &BTreeSet<String>) -> Result<()> {
        let mut registry = bindings::Registry::default();
        for m in self.manifests.values().filter(|m| enabled.contains(&m.id)) {
            registry.register(&m.id, m.role(), &m.bindings)?;
        }
        Ok(())
    }
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use rustix::fs::{Access, AtFlags, CWD, accessat};
    path.is_file() && accessat(CWD, path, Access::EXEC_OK, AtFlags::EACCESS).is_ok()
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

pub fn find_on_path(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join(name))
            .find(|candidate| is_executable_file(candidate))
    })
}

#[cfg(test)]
#[allow(clippy::too_many_lines)]
mod tests {
    use super::Manager;
    use crate::catalog::{Manifest, Role};
    use anyhow::{Context, Result};
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::{Path, PathBuf};

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(ToString::to_string).collect()
    }

    fn programmatic(
        entries: &[(&str, Role, &[&str], &[&str])],
    ) -> Result<(tempfile::TempDir, Manager)> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().to_path_buf();
        let mut manifests = BTreeMap::new();
        for (id, role, dependencies, executables) in entries {
            manifests.insert(
                (*id).to_string(),
                Manifest::test_manifest(id, *role, dependencies, executables),
            );
        }
        Ok((
            dir,
            Manager {
                root: root.clone(),
                manifests,
                errors: BTreeMap::new(),
                store: crate::state::StateStore::new(root.join("plugins.json")),
                bin: root.join("bin"),
                _catalog_lock: None,
            },
        ))
    }

    fn write_state(manager: &Manager, installed: &[&str], enabled: &[&str]) -> Result<()> {
        manager
            .store
            .write(&crate::state::State::new(set(installed), set(enabled))?)?;
        Ok(())
    }

    #[test]
    fn release_manifests_use_native_interfaces() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let manager = Manager::at(dir.path().to_path_buf())?;
        assert!(manager.errors.is_empty(), "{:?}", manager.errors);
        for id in ["desktop", "files", "shell", "settings", "monitor", "icons"] {
            assert!(
                manager.manifests.contains_key(id),
                "missing release package {id}"
            );
        }
        assert_eq!(manager.manifests["desktop"].role(), "desktop.host");
        assert!(manager.manifests["desktop"].command.is_some());
        for id in ["files", "shell", "settings", "monitor"] {
            let manifest = &manager.manifests[id];
            assert_eq!(manifest.role(), "desktop.view");
            assert!(
                manifest
                    .view_interfaces
                    .contains(&"tdnext.terminal-view.v1".to_string()),
                "{id} must use the native terminal interface"
            );
            assert!(manifest.command.is_some(), "{id} must declare a command");
        }
        assert_eq!(manager.manifests["icons"].role(), "icons.provider");
        assert_eq!(manager.manifests["settings"].placement, "header");
        assert!(
            manager.manifests["monitor"]
                .requires_executables
                .contains(&"btop".to_string())
        );
        Ok(())
    }

    #[test]
    fn enabling_reports_all_missing_requirements() -> Result<()> {
        let (_dir, mut manager) = programmatic(&[("app", Role::Service, &["base", "other"], &[])])?;
        manager.manifests.get_mut("app").context("app")?.ipc = Some(crate::catalog::Ipc {
            requires: vec!["test.key".into()],
            ..Default::default()
        });
        write_state(&manager, &["app"], &[])?;
        let err = manager
            .toggle(true, "app", &set(&[]))
            .err()
            .context("unexpectedly enabled app")?;
        assert!(err.to_string().contains("base, other, service test.key"));
        assert!(manager.state()?.enabled.is_empty());
        Ok(())
    }

    #[test]
    fn enable_requires_an_added_plugin() -> Result<()> {
        let (_dir, manager) = programmatic(&[("app", Role::Service, &[], &[])])?;
        let err = manager
            .toggle(true, "app", &set(&[]))
            .err()
            .context("unexpectedly installed app")?;
        assert!(err.to_string().contains("tdnext add app"));
        assert!(!manager.store.path.exists());
        Ok(())
    }

    #[test]
    fn enable_does_not_select_a_host_implicitly() -> Result<()> {
        let (_dir, manager) = programmatic(&[
            ("desktop", Role::Host, &[], &[]),
            ("app", Role::View, &[], &[]),
        ])?;
        write_state(&manager, &["desktop", "app"], &[])?;
        let err = manager
            .toggle(true, "app", &set(&[]))
            .err()
            .context("unexpectedly enabled host")?;
        assert!(err.to_string().contains("compatible desktop host"));
        assert!(manager.state()?.enabled.is_empty());
        Ok(())
    }

    #[test]
    fn enable_rejects_a_second_host_without_state_change() -> Result<()> {
        let (_dir, manager) = programmatic(&[
            ("desktop", Role::Host, &[], &[]),
            ("other", Role::Host, &[], &[]),
        ])?;
        write_state(&manager, &["desktop", "other", "strict"], &[])?;
        manager.toggle(true, "desktop", &set(&[]))?;
        let before = std::fs::read(manager.store.path.clone())?;
        match manager.toggle(true, "other", &set(&[])) {
            Err(error) => assert!(
                error.to_string().contains("Exactly one desktop host"),
                "{error:?}"
            ),
            Ok(order) => panic!("second host accepted: {order:?}"),
        }
        assert_eq!(std::fs::read(manager.store.path.clone())?, before);
        Ok(())
    }

    #[test]
    fn enable_rejects_views_the_host_cannot_serve() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let plugins = dir.path().join("plugins").join("strict");
        std::fs::create_dir_all(&plugins)?;
        std::fs::write(
            plugins.join("plugin.toml"),
            r#"
id = "strict"
manifest_version = 1
api_version = 1
name = "Strict"
version = "0.1.0"
description = "Needs another host"
capabilities = ["desktop.view"]
view_interfaces = ["other.host.view.v1"]
command = "tdnext-strict"
"#,
        )?;
        let manager = Manager::at(dir.path().to_path_buf())?;
        write_state(&manager, &["desktop", "other", "strict"], &[])?;
        manager.toggle(true, "desktop", &set(&[]))?;
        match manager.toggle(true, "strict", &set(&[])) {
            Err(error) => assert!(
                error.to_string().contains("compatible desktop host"),
                "{error:?}"
            ),
            Ok(order) => panic!("incompatible view accepted: {order:?}"),
        }
        Ok(())
    }

    #[test]
    fn disable_preserves_enabled_dependants() -> Result<()> {
        let (_dir, manager) = programmatic(&[
            ("base", Role::View, &[], &[]),
            ("mid", Role::View, &["base"], &[]),
            ("app", Role::View, &["mid"], &[]),
            ("other", Role::View, &[], &[]),
        ])?;
        write_state(
            &manager,
            &["base", "mid", "app", "other"],
            &["base", "mid", "app", "other"],
        )?;
        let affected = manager.toggle(false, "base", &set(&[]))?;
        assert_eq!(affected, vec!["base".to_string()]);
        assert_eq!(manager.state()?.enabled, set(&["app", "mid", "other"]));
        Ok(())
    }

    #[test]
    fn remove_preserves_dependants_and_their_enabled_state() -> Result<()> {
        let (_dir, manager) = programmatic(&[
            ("desktop", Role::Host, &[], &[]),
            ("app", Role::View, &["desktop"], &[]),
        ])?;
        write_state(&manager, &["desktop", "app"], &["desktop", "app"])?;
        let affected = crate::plugin_add::remove(&manager.root, "desktop", None)?;
        assert_eq!(affected, ["desktop"]);
        let state = manager.state()?;
        assert_eq!(state.installed, set(&["app"]));
        assert_eq!(state.enabled, set(&["app"]));
        assert!(
            crate::graph::readiness(&manager.manifests, &state.enabled)
                .1
                .contains_key("app")
        );
        Ok(())
    }

    #[test]
    fn remove_unknown_plugin_leaves_state_untouched() -> Result<()> {
        let (_dir, manager) = programmatic(&[("base", Role::View, &[], &[])])?;
        write_state(&manager, &["base"], &["base"])?;
        let before = std::fs::read(manager.store.path.clone())?;
        match crate::plugin_add::remove(&manager.root, "missing", None) {
            Err(error) => assert!(error.to_string().contains("Plugin not found"), "{error:?}"),
            Ok(order) => panic!("unknown uninstall accepted: {order:?}"),
        }
        assert_eq!(std::fs::read(manager.store.path.clone())?, before);
        Ok(())
    }

    #[test]
    fn missing_executable_without_installer_fails_closed() -> Result<()> {
        let (_dir, manager) = programmatic(&[
            ("desktop", Role::Host, &[], &[]),
            ("app", Role::View, &[], &["tdnext-test-missing-executable"]),
        ])?;
        let mut approved = false;
        let result = manager.check_dependencies(&["app".into()], &mut |_: &str| {
            approved = true;
            true
        });
        match result {
            Err(error) => assert!(
                error.to_string().contains("No local installer"),
                "{error:?}"
            ),
            Ok(order) => panic!("missing executable accepted: {order:?}"),
        }
        assert!(!approved, "no consent prompt for an uninstallable binary");
        assert_eq!(manager.state()?, crate::state::State::default());
        Ok(())
    }

    #[test]
    fn missing_btop_leaves_state_unchanged() -> Result<()> {
        let empty = tempfile::tempdir()?;
        with_path(empty.path(), "tests::missing_btop_leaves_state_unchanged")?;
        if !is_child() {
            return Ok(());
        }
        let (_dir, manager) = programmatic(&[
            ("desktop", Role::Host, &[], &[]),
            ("monitor", Role::View, &[], &["btop"]),
        ])?;
        assert!(
            manager.executable("btop").is_none(),
            "PATH isolation leaked a btop"
        );
        let mut prompted = Vec::new();
        let result = manager.check_dependencies(&["monitor".into()], &mut |prompt: &str| {
            prompted.push(prompt.to_string());
            false
        });
        let error = match result {
            Err(error) => error.to_string(),
            Ok(order) => panic!("missing btop accepted: {order:?}"),
        };
        if cfg!(target_os = "macos") {
            assert!(error.contains("brew install btop"), "{error}");
            assert!(
                prompted.is_empty(),
                "manual install needs no consent prompt"
            );
        } else {
            assert!(error.contains("declined"), "{error}");
            assert_eq!(prompted.len(), 1);
            assert!(prompted[0].contains("btop 1.4.8"), "{}", prompted[0]);
        }
        assert_eq!(manager.state()?, crate::state::State::default());
        Ok(())
    }

    #[test]
    fn declining_second_tool_leaves_first_and_state_untouched() -> Result<()> {
        let empty = tempfile::tempdir()?;
        with_path(
            empty.path(),
            "tests::declining_second_tool_leaves_first_and_state_untouched",
        )?;
        if !is_child() {
            return Ok(());
        }
        let (_dir, manager) =
            programmatic(&[("app", Role::View, &[], &["test-tool", "test-tool-2"])])?;
        write_state(&manager, &[], &[])?;
        let before = std::fs::read(&manager.store.path)?;
        let result = manager.check_dependencies(&["app".into()], &mut |prompt| {
            !prompt.contains("test-tool-2")
        });
        assert!(
            matches!(result, Err(ref e) if e.to_string().contains("declined")),
            "{result:?}"
        );
        assert!(!manager.bin.join("test-tool").exists());
        assert_eq!(std::fs::read(&manager.store.path)?, before);
        Ok(())
    }

    #[test]
    fn unwritable_state_directory_prevents_download() -> Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let empty = tempfile::tempdir()?;
        with_path(
            empty.path(),
            "tests::unwritable_state_directory_prevents_download",
        )?;
        if !is_child() {
            return Ok(());
        }
        let (root, manager) = programmatic(&[("app", Role::View, &[], &["btop"])])?;
        std::fs::create_dir(&manager.bin)?;
        let dir = root.path().join("settings");
        std::fs::create_dir(&dir)?;
        let target = dir.join("saved.json");
        std::fs::write(&target, b"{}")?;
        symlink(&target, &manager.store.path)?;
        // A previously created lock remains writable in a now read-only directory.
        drop(manager.store.lock()?);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555))?;
        let result = manager
            .store
            .lock()
            .and_then(|_guard| manager.check_dependencies(&["app".into()], &mut |_| true));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        assert!(
            matches!(result, Err(ref e) if format!("{e:#}").contains("Permission denied")),
            "{result:?}"
        );
        assert!(!manager.bin.join("btop").exists());
        assert_eq!(std::fs::read(target)?, b"{}");
        Ok(())
    }

    #[test]
    fn wrong_btop_binary_is_rejected_without_state_change() -> Result<()> {
        let (_dir, manager) = programmatic(&[
            ("desktop", Role::Host, &[], &[]),
            ("monitor", Role::View, &[], &["btop"]),
        ])?;
        std::fs::create_dir_all(&manager.bin)?;
        let impostor = manager.bin.join("btop");
        std::fs::write(&impostor, "#!/bin/sh\nprintf 'htop 1.0\\n'\n")?;
        set_executable(&impostor)?;
        warm_exec(&impostor)?;
        match manager.check_dependencies(&["monitor".into()], &mut |_| false) {
            Err(error) => assert!(
                error.to_string().contains("not a working btop"),
                "{error:?}"
            ),
            Ok(order) => panic!("impostor btop accepted: {order:?}"),
        }
        assert_eq!(manager.state()?, crate::state::State::default());
        Ok(())
    }

    #[test]
    fn affected_previews_disable_without_mutating() -> Result<()> {
        let (_dir, manager) = programmatic(&[
            ("base", Role::View, &[], &[]),
            ("app", Role::View, &["base"], &[]),
        ])?;
        write_state(&manager, &["base", "app"], &["base", "app"])?;
        let preview = manager.affected("base")?;
        assert_eq!(preview, set(&["base"]));
        assert_eq!(manager.state()?.enabled, set(&["base", "app"]));
        Ok(())
    }

    #[test]
    fn protected_plugins_block_disable() -> Result<()> {
        let (_dir, manager) = programmatic(&[
            ("desktop", Role::Host, &[], &[]),
            ("app", Role::View, &["desktop"], &[]),
        ])?;
        write_state(&manager, &["desktop", "app"], &["desktop", "app"])?;
        let before = std::fs::read(manager.store.path.clone())?;
        match manager.toggle(false, "desktop", &set(&["desktop"])) {
            Err(error) => assert!(error.to_string().contains("protected"), "{error:?}"),
            Ok(order) => panic!("protected disable accepted: {order:?}"),
        }
        assert_eq!(std::fs::read(manager.store.path.clone())?, before);
        Ok(())
    }

    #[test]
    fn executable_prefers_state_bin_over_path() -> Result<()> {
        let shadowed = tempfile::tempdir()?;
        std::fs::write(shadowed.path().join("tdnext-probe"), "#!/bin/sh\nexit 0\n")?;
        set_executable(&shadowed.path().join("tdnext-probe"))?;
        with_path(
            shadowed.path(),
            "tests::executable_prefers_state_bin_over_path",
        )?;
        if !is_child() {
            return Ok(());
        }
        let (_dir, manager) = programmatic(&[])?;
        std::fs::create_dir_all(&manager.bin)?;
        std::fs::write(manager.bin.join("tdnext-probe"), "#!/bin/sh\nexit 0\n")?;
        set_executable(&manager.bin.join("tdnext-probe"))?;
        let found = manager
            .executable("tdnext-probe")
            .with_context(|| "probe must resolve")?;
        assert_eq!(found, manager.bin.join("tdnext-probe"));
        assert!(
            manager
                .executable("tdnext-test-missing-executable")
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn corrupt_state_is_surfaced_not_reset() -> Result<()> {
        let (_dir, manager) = programmatic(&[("base", Role::View, &[], &[])])?;
        std::fs::write(manager.store.path.clone(), "{not json")?;
        match manager.state() {
            Err(error) => assert!(
                error.to_string().contains("Cannot read plugin state"),
                "{error:?}"
            ),
            Ok(state) => panic!("corrupt state silently reset: {state:?}"),
        }
        Ok(())
    }

    #[test]
    fn duplicate_installed_packages_have_no_winner() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let plugins = dir.path().join("plugins").join("desktop");
        std::fs::create_dir_all(&plugins)?;
        std::fs::write(
            plugins.join("plugin.toml"),
            r#"
id = "desktop"
manifest_version = 1
api_version = 1
name = "Shadow"
version = "0.1.0"
description = "Tries to replace the host"
capabilities = ["desktop.host"]
host_interfaces = ["other.host.v1"]
command = "host"
"#,
        )?;
        let other = dir.path().join("plugins/other");
        std::fs::create_dir(&other)?;
        std::fs::copy(plugins.join("plugin.toml"), other.join("plugin.toml"))?;
        let manager = Manager::at(dir.path().to_path_buf())?;
        assert!(manager.errors["desktop"].contains("Duplicate"));
        assert!(!manager.manifests.contains_key("desktop"));
        Ok(())
    }

    #[test]
    fn load_ignores_a_checkout_in_the_working_directory() -> Result<()> {
        const NAME: &str = "tests::load_ignores_a_checkout_in_the_working_directory";
        let fake = tempfile::tempdir()?;
        std::fs::write(
            fake.path().join("pyproject.toml"),
            "[project]\nname = \"terminal-desktop-next\"\n",
        )?;
        std::fs::create_dir_all(fake.path().join("src").join("tdnext"))?;
        spawn_self(NAME, |command| {
            command
                .current_dir(fake.path())
                .env_remove("TDNEXT_STATE_DIR");
        })?;
        if !is_child() {
            return Ok(());
        }
        let manager = Manager::load()?;
        assert_ne!(
            manager.root,
            fake.path().join("state"),
            "state followed the working directory"
        );
        Ok(())
    }

    #[test]
    fn concurrent_mutation_fails_fast_with_busy_error() -> Result<()> {
        let (_dir, manager) = programmatic(&[
            ("desktop", Role::Host, &[], &[]),
            ("app", Role::View, &["desktop"], &[]),
        ])?;
        let _guard = manager.store.lock()?;
        match manager.toggle(true, "app", &set(&[])) {
            Err(error) => assert!(
                error.to_string().contains("locked by another operation"),
                "{error:?}"
            ),
            Ok(order) => panic!("concurrent mutation accepted: {order:?}"),
        }
        assert!(manager.state()?.enabled.is_empty());
        drop(_guard);
        write_state(&manager, &["desktop", "app"], &["desktop"])?;
        manager.toggle(true, "app", &set(&[]))?;
        assert_eq!(manager.state()?.enabled, set(&["desktop", "app"]));
        Ok(())
    }

    #[test]
    fn relative_command_resolves_against_manifest_directory() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let plugin = dir.path().join("plugins").join("local");
        std::fs::create_dir_all(plugin.join("bin"))?;
        std::fs::write(
            plugin.join("plugin.toml"),
            r#"
id = "local"
manifest_version = 1
api_version = 1
name = "Local"
version = "0.1.0"
description = "Local tool"
capabilities = ["desktop.view"]
view_interfaces = ["tdnext.terminal-view.v1"]
command = "bin/tool"
"#,
        )?;
        let tool = plugin.join("bin").join("tool");
        std::fs::write(&tool, "#!/bin/sh\nexit 0\n")?;
        set_executable(&tool)?;
        let manager = Manager::at(dir.path().to_path_buf())?;
        assert!(manager.errors.is_empty(), "{:?}", manager.errors);
        let command = manager.manifests["local"]
            .command
            .clone()
            .with_context(|| "command must survive discovery")?;
        assert_eq!(PathBuf::from(&command), tool);
        assert_eq!(manager.executable(&command), Some(tool));
        Ok(())
    }

    #[test]
    fn listing_never_writes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let plugin = dir.path().join("plugins").join("local");
        std::fs::create_dir_all(&plugin)?;
        std::fs::write(
            plugin.join("plugin.toml"),
            r#"
id = "local"
manifest_version = 1
api_version = 1
name = "Local"
version = "0.1.0"
description = "Local tool"
capabilities = ["desktop.view"]
view_interfaces = ["tdnext.terminal-view.v1"]
command = "tdnext-local"
"#,
        )?;
        let manager = Manager::at(dir.path().to_path_buf())?;
        let _guard = manager.store.lock()?;
        manager.store.write(&crate::state::State::new(
            set(&["desktop", "local"]),
            set(&["desktop"]),
        )?)?;
        drop(_guard);
        write_state(&manager, &["desktop", "app"], &["desktop"])?;
        let before = snapshot_tree(dir.path())?;
        let manager = Manager::at(dir.path().to_path_buf())?;
        let _ = manager.state()?;
        let _ = manager.affected("local")?;
        assert_eq!(snapshot_tree(dir.path())?, before);
        Ok(())
    }

    fn snapshot_tree(root: &Path) -> Result<Vec<(PathBuf, Vec<u8>)>> {
        let mut entries = Vec::new();
        let mut dirs = vec![root.to_path_buf()];
        while let Some(dir) = dirs.pop() {
            let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)?
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<std::io::Result<_>>()?;
            paths.sort();
            for path in paths {
                if path.is_dir() {
                    dirs.push(path);
                } else {
                    entries.push((path.clone(), std::fs::read(&path)?));
                }
            }
        }
        Ok(entries)
    }

    /// Run `test_name` in a child copy of this test binary. Process
    /// environments cannot be mutated soundly from a threaded test runner
    /// (`std::env::set_var` is `unsafe`, and this crate forbids `unsafe`),
    /// so environment control happens across a process boundary instead.
    /// `configure` adjusts the child's environment and working directory.
    fn spawn_self(
        test_name: &str,
        configure: impl FnOnce(&mut std::process::Command),
    ) -> Result<()> {
        if std::env::var_os("TDNEXT_MANAGER_TEST_CHILD").is_some() {
            return Ok(());
        }
        let executable = crate::current_exe()?;
        let mut command = std::process::Command::new(executable);
        command
            .args(["--exact", test_name, "--nocapture"])
            .env("TDNEXT_MANAGER_TEST_CHILD", "1");
        configure(&mut command);
        let status = command.status()?;
        assert!(status.success(), "child test {test_name} failed");
        Ok(())
    }

    fn with_path(path: &Path, test_name: &str) -> Result<()> {
        spawn_self(test_name, |command| {
            command.env("PATH", path);
        })
    }

    fn is_child() -> bool {
        std::env::var_os("TDNEXT_MANAGER_TEST_CHILD").is_some()
    }

    #[cfg(unix)]
    fn set_executable(path: &PathBuf) -> Result<()> {
        use std::os::unix::fs::PermissionsExt as _;
        let mut permissions = std::fs::metadata(path)?.permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(path, permissions)?;
        Ok(())
    }

    /// Run `program` once, absorbing a transient busy-file hold from the
    /// environment's file handling. Only setup is retried; the asserted
    /// behavior below stays a single deterministic check.
    fn warm_exec(program: &Path) -> Result<()> {
        for _ in 0..1000 {
            match std::process::Command::new(program)
                .arg("--version")
                .output()
            {
                Err(error) if error.raw_os_error() == Some(26) => {
                    std::thread::yield_now();
                }
                _ => return Ok(()),
            }
        }
        anyhow::bail!("test setup could not execute {}", program.display())
    }

    #[cfg(not(unix))]
    fn set_executable(_: &PathBuf) -> Result<()> {
        Ok(())
    }
}
