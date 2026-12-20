//! The `list`, `add`, `enable`, `disable`, and `remove` subcommands.

use std::collections::BTreeSet;
use std::io::{self, Write as _};

use anyhow::{Context, Result};
use tdnext_manager::{Action, Manager};

/// `approve` answers the installer's consent prompt on the terminal.
pub fn confirm(text: &str) -> bool {
    let _ = writeln!(io::stderr(), "{text}. Proceed? [y/N] ");
    let _ = io::stderr().flush();
    let mut line = String::new();
    io::stdin().read_line(&mut line).is_ok()
        && matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

fn status_of(id: &str, installed: &BTreeSet<String>, enabled: &BTreeSet<String>) -> &'static str {
    if enabled.contains(id) {
        "enabled"
    } else if installed.contains(id) {
        "installed"
    } else {
        "available"
    }
}

/// One rendered `list` row; pure for testing.
#[must_use]
pub fn list_row(id: &str, status: &str, description: &str) -> String {
    format!("{id:12} {status:10} {description}")
}

pub fn list(manager: &Manager) -> Result<()> {
    let state = manager.state()?;
    let (_, missing) = tdnext_manager::graph::readiness(&manager.manifests, &state.enabled);
    let mut stdout = io::stdout().lock();
    for manifest in manager.manifests.values() {
        let status = status_of(&manifest.id, &state.installed, &state.enabled);
        let _ = writeln!(
            stdout,
            "{}",
            list_row(
                &manifest.id,
                status,
                &format!(
                    "{}{} [{}]",
                    manifest.description,
                    missing
                        .get(&manifest.id)
                        .map(|s| format!("; {s}"))
                        .unwrap_or_default(),
                    state
                        .sources
                        .get(&manifest.id)
                        .map(String::as_str)
                        .unwrap_or(if state.installed.contains(&manifest.id) {
                            "legacy package"
                        } else {
                            "release"
                        })
                )
            )
        );
    }
    for id in state
        .installed
        .difference(&manager.manifests.keys().cloned().collect())
    {
        let status = status_of(id, &state.installed, &state.enabled);
        let _ = writeln!(
            stdout,
            "{}",
            list_row(id, status, "Missing plugin manifest")
        );
    }
    for error in manager.errors.values() {
        if error.starts_with("Duplicate plugin id") {
            anyhow::bail!("{error}");
        }
        let _ = writeln!(io::stderr(), "Invalid plugin: {error}");
    }
    Ok(())
}

fn report(action: Action, id: &str, affected: &[String]) {
    match action {
        Action::Add => println!("Installed: {}", affected.join(", ")),
        Action::Enable => println!("Enabled: {}", affected.join(", ")),
        Action::Disable if affected.is_empty() => println!("Disabled: (already disabled)"),
        Action::Disable => println!("Disabled: {}", affected.join(", ")),
        Action::Remove if affected.is_empty() => {
            println!("Removed: {id}; Disabled: (already disabled)");
        }
        Action::Remove => println!("Removed: {id}; Disabled: {}", affected.join(", ")),
    }
}

/// Terminal lifecycle commands run unprotected, like the Python CLI: the
/// settings surface passes the session protection set instead.
pub fn apply_and_report(manager: Manager, action: Action, id: &str) -> Result<()> {
    let affected = manager
        .apply_previewed(action, id, &BTreeSet::new(), None, confirm)
        .with_context(|| format!("cannot apply {}", describe(action)))?;
    report(action, id, &affected);
    Ok(())
}

fn describe(action: Action) -> &'static str {
    match action {
        Action::Add => "add",
        Action::Enable => "enable",
        Action::Disable => "disable",
        Action::Remove => "remove",
    }
}

#[cfg(test)]
mod tests {
    use super::{list_row, report};

    #[test]
    fn rows_align_status_columns() {
        assert_eq!(
            list_row("files", "enabled", "Browse and manage local files"),
            "files        enabled    Browse and manage local files"
        );
        assert_eq!(
            list_row(
                "settings",
                "available",
                "Manage installed and enabled plugins"
            ),
            "settings     available  Manage installed and enabled plugins"
        );
    }

    #[test]
    fn reports_do_not_panic_on_empty_sets() {
        use tdnext_manager::Action;
        report(Action::Disable, "files", &[]);
        report(Action::Remove, "files", &[]);
        report(Action::Add, "files", &["files".to_string()]);
    }
}
