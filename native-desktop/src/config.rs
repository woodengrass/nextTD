use std::{env, fs, path::Path};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

#[path = "../../native-common/bindings.rs"]
mod bindings;
use bindings::{Bindings, Registry};

#[path = "../../native-common/view_names.rs"]
mod view_names;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    bindings: Option<Bindings>,
    views: Vec<View>,
}

pub struct Config {
    pub bindings: Bindings,
    pub views: Vec<View>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    #[serde(default)]
    pub bindings: Bindings,
    pub id: String,
    pub name: String,
    #[serde(default = "default_icon")]
    pub icon: String,
    #[serde(default)]
    pub shortcuts: String,
    pub placement: Placement,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default = "enabled")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Placement {
    Sidebar,
    Header,
}

fn default_icon() -> String {
    "[]".into()
}

const fn enabled() -> bool {
    true
}

impl Config {
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let mut config = match path {
            Some(path) => serde_json::from_slice::<RawConfig>(
                &fs::read(path).with_context(|| format!("reading {}", path.display()))?,
            )
            .with_context(|| format!("parsing {}", path.display()))?,
            None => RawConfig {
                bindings: None,
                views: vec![View {
                    bindings: Bindings::default(),
                    id: "shell".into(),
                    name: "Shell".into(),
                    icon: ">_".into(),
                    shortcuts: String::new(),
                    placement: Placement::Sidebar,
                    command: env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into()),
                    args: vec![],
                    enabled: true,
                }],
            },
        };
        config.views.retain(|view| view.enabled);
        config.views.sort_by_key(|view| match view.placement {
            Placement::Sidebar => 0,
            Placement::Header => 1,
        });
        // Direct-config launches have no manager to supply the host manifest.
        let bindings = if let Some(bindings) = config.bindings {
            bindings
        } else {
            #[derive(Deserialize)]
            struct Host {
                bindings: Bindings,
            }
            let host: Host = toml::from_str(include_str!("../../plugins/desktop/plugin.toml"))?;
            host.bindings
        };
        let mut registry = Registry::default();
        registry.register("host", "desktop.host", &bindings)?;
        let mut names = view_names::ViewNames::default();
        for view in &config.views {
            registry.register(&view.id, "desktop.view", &view.bindings)?;
            if view.command.is_empty() {
                bail!("view id, name, and command must not be empty");
            }
            names.check(&view.id, &view.name, view.placement == Placement::Header)?;
            if [&view.icon, &view.shortcuts, &view.command]
                .into_iter()
                .chain(&view.args)
                .any(|value| value.chars().any(char::is_control))
            {
                bail!("view fields cannot contain control characters");
            }
        }
        Ok(Self {
            views: config.views,
            bindings,
        })
    }
}

impl View {
    pub fn tab_name(&self) -> String {
        view_names::tab_name(&self.id, &self.name, self.placement == Placement::Header)
    }
}

#[cfg(test)]
mod tests {
    use super::Config;
    use anyhow::Result;
    use std::fs;

    #[test]
    fn explicit_configuration_can_have_no_enabled_views() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config.json");
        for config in [
            r#"{"views":[]}"#,
            r#"{"views":[{"id":"x","name":"X","placement":"sidebar","command":"/bin/sh","enabled":false}]}"#,
        ] {
            fs::write(&path, config)?;
            assert!(Config::load(Some(&path))?.views.is_empty());
        }
        Ok(())
    }
}
