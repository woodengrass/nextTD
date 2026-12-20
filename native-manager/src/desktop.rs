//! The `desktop [DIR]` subcommand: build a session config from enabled
//! state and launch the enabled host.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use tdnext_manager::{Manager, current_exe};

use crate::config::{build_config, provider_map, session_icons};
use crate::icons::read_appearance;
use crate::launch::{Launch, SERVICE_LOG_DIR_ENV, launch};
use crate::session::Session;

fn sibling(current_exe: &Path, name: &str) -> Result<PathBuf> {
    let dir = current_exe
        .parent()
        .with_context(|| format!("cannot locate {name} next to {}", current_exe.display()))?;
    Ok(dir.join(name))
}

pub fn desktop(
    manager: Manager,
    directory: &Path,
    debug: bool,
    release_tag: Option<&str>,
) -> Result<()> {
    let state = manager.state()?;
    let (ready, missing) = tdnext_manager::graph::readiness(&manager.manifests, &state.enabled);
    for (id, reason) in missing {
        if let Some(error) = manager.errors.get(&id) {
            anyhow::bail!("{error}");
        }
        eprintln!("Skipping {id}: {reason}");
    }
    let enabled = ready.into_iter().collect();
    let session = Session::collect(&manager.manifests, &manager.errors, &enabled)?;
    manager.validate_bindings(&enabled)?;
    let appearance = read_appearance(&manager.root)?;
    let provider = provider_map(&appearance, &enabled, &manager.manifests);
    let icons = session_icons(&session.views, &provider);
    let current_exe = current_exe().context("cannot locate the running tdnext binary")?;
    let host = &manager.manifests[&session.host_id];
    let host_args = host.args.clone();
    let desktop_bin = host
        .command
        .as_deref()
        .and_then(|cmd| manager.executable(cmd))
        .with_context(|| format!("Desktop host {} has no executable", host.id))?;
    let core_bin = sibling(&current_exe, "tdnext-core")?;
    if !core_bin.is_file() {
        anyhow::bail!(
            "tdnext-core is missing next to {}; build the patched core and ship it beside tdnext",
            current_exe.display()
        );
    }
    let resolved = std::fs::canonicalize(directory)
        .with_context(|| format!("opening directory {}", directory.display()))?;
    if !resolved.is_dir() {
        anyhow::bail!("{} is not a directory", directory.display());
    }
    let tdnext_exe = current_exe
        .to_str()
        .with_context(|| format!("launcher path {} is not UTF-8", current_exe.display()))?;
    let mut config = build_config(&session.views, &icons, tdnext_exe);
    config["bindings"] = serde_json::to_value(&host.bindings)?;
    let temp = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .context("creating the session config directory")?;
    let config_path = temp.path().join("desktop.json");
    std::fs::write(&config_path, serde_json::to_string_pretty(&config)?)
        .with_context(|| format!("writing {}", config_path.display()))?;
    let mut participants = Vec::new();
    for manifest in manager
        .manifests
        .values()
        .filter(|m| enabled.contains(&m.id))
    {
        let Some(ipc) = &manifest.ipc else { continue };
        let mut companion = ipc.companion.clone();
        if let Some(program) = companion.first_mut()
            && !program.contains('/')
            && let Some(path) = manager.executable(program)
        {
            *program = path.display().to_string();
        }
        participants.push(serde_json::json!({"id":manifest.id,"launcher":tdnext_exe,"companion":(!companion.is_empty()).then_some(companion),"permissions":ipc}));
    }
    let mut extra = vec![(
        "TDNEXT_CATALOG".into(),
        tdnext_manager::catalog::release_catalog()?.into_os_string(),
    )];
    let icon_path = temp.path().join("icons.json");
    std::fs::write(&icon_path, serde_json::to_vec(&provider)?)?;
    extra.push(("TDNEXT_ICON_MAP".into(), icon_path.into_os_string()));
    if !participants.is_empty() {
        let path = temp.path().join("services.json");
        std::fs::write(&path, serde_json::to_vec(&participants)?)?;
        extra.push(("TDNEXT_SERVICE_CONFIG".into(), path.into_os_string()));
    }
    let protected: Vec<String> = session.protected.into_iter().collect();
    let root = manager.root.clone();
    if debug {
        extra.push((
            SERVICE_LOG_DIR_ENV.into(),
            root.join("logs").into_os_string(),
        ));
    }
    drop(manager);
    launch(
        &Launch {
            host_args,
            desktop_bin,
            core_bin,
            config_path,
            directory: directory.to_owned(),
            host_id: session.host_id,
            protected,
            root,
            extra,
        },
        release_tag,
    )
}
