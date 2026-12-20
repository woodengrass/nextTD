//! Dependency ordering and reverse-dependency closure over the catalog.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, bail};

use crate::catalog::{Manifest, ROLE_HOST, ROLE_VIEW};

/// Dependencies before dependants; rejects missing nodes and cycles.
pub fn dependency_order(
    manifests: &BTreeMap<String, Manifest>,
    plugin_id: &str,
    errors: &BTreeMap<String, String>,
) -> Result<Vec<String>> {
    let mut completed: BTreeSet<String> = BTreeSet::new();
    let mut visiting: Vec<String> = Vec::new();
    let mut result: Vec<String> = Vec::new();

    fn visit(
        manifests: &BTreeMap<String, Manifest>,
        errors: &BTreeMap<String, String>,
        completed: &mut BTreeSet<String>,
        visiting: &mut Vec<String>,
        result: &mut Vec<String>,
        current: &str,
    ) -> Result<()> {
        if completed.contains(current) {
            return Ok(());
        }
        if visiting.iter().any(|visiting| visiting == current) {
            visiting.push(current.to_string());
            bail!("Plugin dependency cycle: {}", visiting.join(" -> "));
        }
        let Some(manifest) = manifests.get(current) else {
            if let Some(diagnostic) = errors.get(current) {
                bail!("{diagnostic}");
            }
            bail!("Required plugin not found: {current}");
        };
        visiting.push(current.to_string());
        for dependency in &manifest.requires_plugins {
            visit(manifests, errors, completed, visiting, result, dependency)?;
        }
        visiting.pop();
        completed.insert(current.to_string());
        result.push(current.to_string());
        Ok(())
    }

    visit(
        manifests,
        errors,
        &mut completed,
        &mut visiting,
        &mut result,
        plugin_id,
    )?;
    Ok(result)
}

/// Grow from runnable leaves: blocked providers and dependency cycles never
/// satisfy consumers, while any other runnable provider can satisfy a key.
pub fn readiness(
    manifests: &BTreeMap<String, Manifest>,
    enabled: &BTreeSet<String>,
) -> (Vec<String>, BTreeMap<String, String>) {
    let mut ready = Vec::<String>::new();
    let mut pending = enabled.clone();
    loop {
        let mut missing = BTreeMap::new();
        let before = ready.len();
        pending.retain(|id| {
            let Some(m) = manifests.get(id) else {
                missing.insert(id.clone(), "missing plugin manifest".into());
                return true;
            };
            let mut needs = m
                .requires_plugins
                .iter()
                .filter(|dep| !ready.contains(dep))
                .cloned()
                .collect::<Vec<_>>();
            if m.role() == ROLE_VIEW
                && !ready.iter().any(|key| {
                    let host = &manifests[key];
                    host.role() == ROLE_HOST
                        && m.view_interfaces
                            .iter()
                            .all(|i| host.host_interfaces.contains(i))
                })
            {
                needs.push(format!(
                    "compatible desktop host ({})",
                    m.view_interfaces.join(", ")
                ));
            }
            if let Some(ipc) = &m.ipc {
                for key in &ipc.requires {
                    if !ready.iter().any(|id| {
                        manifests[id]
                            .ipc
                            .as_ref()
                            .is_some_and(|provider| provider.provides.contains(key))
                    }) {
                        needs.push(format!("service {key}"));
                    }
                }
            }
            if needs.is_empty() {
                ready.push(id.clone());
                false
            } else {
                missing.insert(
                    id.clone(),
                    format!("missing dependency: {}", needs.join(", ")),
                );
                true
            }
        });
        if before == ready.len() {
            return (ready, missing);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{dependency_order, readiness};
    use crate::catalog::{Manifest, Role};
    use anyhow::Result;
    use std::collections::{BTreeMap, BTreeSet};

    fn catalog(entries: &[(&str, Role, &[&str])]) -> BTreeMap<String, Manifest> {
        entries
            .iter()
            .map(|(id, role, dependencies)| {
                (
                    (*id).to_string(),
                    Manifest::test_manifest(id, *role, dependencies, &[]),
                )
            })
            .collect()
    }

    fn enabled(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(ToString::to_string).collect()
    }

    fn ordered(manifests: &BTreeMap<String, Manifest>, id: &str) -> Result<Vec<String>> {
        dependency_order(manifests, id, &BTreeMap::new())
    }

    #[test]
    fn shared_dependency_comes_first_without_duplicates() -> Result<()> {
        let manifests = catalog(&[
            ("base", Role::View, &[]),
            ("left", Role::View, &["base"]),
            ("right", Role::View, &["base"]),
            ("app", Role::View, &["left", "right"]),
        ]);
        assert_eq!(
            ordered(&manifests, "app")?,
            vec!["base", "left", "right", "app"]
        );
        Ok(())
    }

    #[test]
    fn dependency_cycle_is_rejected() -> Result<()> {
        let manifests = catalog(&[("a", Role::View, &["b"]), ("b", Role::View, &["a"])]);
        match ordered(&manifests, "a") {
            Err(error) => assert!(error.to_string().contains("cycle"), "{error:?}"),
            Ok(order) => panic!("cycle accepted: {order:?}"),
        }
        Ok(())
    }

    #[test]
    fn missing_transitive_dependency_is_reported() -> Result<()> {
        let manifests = catalog(&[("app", Role::View, &["missing"])]);
        match ordered(&manifests, "app") {
            Err(error) => assert!(error.to_string().contains("missing"), "{error:?}"),
            Ok(order) => panic!("missing dependency accepted: {order:?}"),
        }
        Ok(())
    }

    #[test]
    fn invalid_manifest_diagnostic_is_surfaced() -> Result<()> {
        let manifests = catalog(&[("app", Role::View, &["broken"])]);
        let errors =
            BTreeMap::from([("broken".to_string(), "Invalid plugin manifest".to_string())]);
        match dependency_order(&manifests, "app", &errors) {
            Err(error) => assert!(
                error.to_string().contains("Invalid plugin manifest"),
                "{error:?}"
            ),
            Ok(order) => panic!("broken dependency accepted: {order:?}"),
        }
        Ok(())
    }

    #[test]
    fn missing_dependency_propagates_through_enabled_dependants() {
        let manifests = catalog(&[
            ("base", Role::Service, &[]),
            ("mid", Role::Service, &["base"]),
            ("app", Role::Service, &["mid"]),
            ("other", Role::Service, &[]),
        ]);
        let (ready, missing) = readiness(&manifests, &enabled(&["mid", "app", "other"]));
        assert_eq!(ready, ["other"]);
        assert_eq!(missing["mid"], "missing dependency: base");
        assert_eq!(missing["app"], "missing dependency: mid");
    }

    #[test]
    fn uninstall_shared_dependency_keeps_sibling_branch() {
        let manifests = catalog(&[
            ("base", Role::Service, &[]),
            ("left", Role::Service, &["base"]),
            ("right", Role::Service, &["base"]),
            ("app", Role::Service, &["left", "right"]),
        ]);
        let (ready, missing) = readiness(&manifests, &enabled(&["base", "right", "app"]));
        assert_eq!(ready, ["base", "right"]);
        assert_eq!(missing["app"], "missing dependency: left");
    }
}
