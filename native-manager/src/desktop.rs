//! The `desktop [DIR]` subcommand: build a session config from enabled
//! state and launch the sibling desktop.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use tdnext_manager::{Manager, current_exe};

use crate::config::{build_config, session_icons};
use crate::icons::read_appearance;
use crate::launch::{Launch, SERVICE_LOG_DIR_ENV, launch};
use crate::run::SESSION_SHELL_ENABLED_ENV;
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
    let appearance = read_appearance(&manager.root)?;
    let session = Session::collect(
        &manager.manifests,
        &manager.errors,
        &state.enabled,
        appearance.provider_id.as_deref(),
    )?;
    let icons = session_icons(&session.views, &appearance, &state.enabled);
    let current_exe = current_exe().context("cannot locate the running tdnext binary")?;
    let desktop_bin = sibling(&current_exe, "tdnext-desktop")?;
    if !desktop_bin.is_file() {
        anyhow::bail!(
            "tdnext-desktop is missing next to {}; build the launcher and ship it beside tdnext",
            current_exe.display()
        );
    }
    let core_bin = sibling(&desktop_bin, "tdnext-core")?;
    if !core_bin.is_file() {
        anyhow::bail!(
            "tdnext-core is missing next to {}; build the patched core and ship it beside tdnext-desktop",
            desktop_bin.display()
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
    let config = build_config(&session.views, &icons, tdnext_exe);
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
        .filter(|m| state.enabled.contains(&m.id))
    {
        let Some(ipc) = &manifest.ipc else { continue };
        let mut companion = ipc.companion.clone();
        if let Some(program) = companion.first_mut() {
            if program == "tdnext" {
                *program = tdnext_exe.to_owned();
            } else if !program.contains('/')
                && let Some(path) = manager.executable(program)
            {
                *program = path.display().to_string();
            }
        }
        participants.push(serde_json::json!({"id":manifest.id,"launcher":tdnext_exe,"companion":(!companion.is_empty()).then_some(companion),"permissions":ipc}));
    }
    let shell_enabled = session.views.iter().any(|view| view.id == "shell");
    let mut extra = vec![(
        SESSION_SHELL_ENABLED_ENV.into(),
        if shell_enabled { "1" } else { "0" }.into(),
    )];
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
