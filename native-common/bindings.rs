use std::collections::BTreeMap;

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Bindings {
    pub open: Option<String>,
    pub quit: Option<String>,
    pub panes: Option<String>,
    pub sidebar: Option<String>,
    pub views: Option<String>,
}

#[derive(Default)]
pub struct Registry<'a>(BTreeMap<String, &'a str>);

impl<'a> Registry<'a> {
    pub fn register(&mut self, id: &'a str, role: &str, bindings: &Bindings) -> Result<()> {
        if let Some(key) = &bindings.open {
            ensure!(role == "desktop.view", "{id}: only views can register open");
            self.claim(id, key)?;
        }
        for key in [&bindings.quit, &bindings.panes, &bindings.sidebar]
            .into_iter()
            .flatten()
        {
            ensure!(role == "desktop.host", "{id}: expected a host binding");
            self.claim(id, key)?;
        }
        if let Some(range) = &bindings.views {
            ensure!(
                role == "desktop.host",
                "{id}: only hosts can register views"
            );
            let Some(modifier @ ("Alt" | "Ctrl")) = range.strip_suffix("+1..9") else {
                bail!("{id}: invalid views shortcut {range:?}");
            };
            for index in 1..=9 {
                self.claim(id, &format!("{modifier}+{index}"))?;
            }
        }
        Ok(())
    }

    fn claim(&mut self, id: &'a str, key: &str) -> Result<()> {
        let valid = match key.split_once('+') {
            Some(("Alt" | "Ctrl", single)) => {
                single.len() == 1
                    && single
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            }
            None => matches!(
                key.as_bytes(),
                [b'F', b'1'..=b'9'] | [b'F', b'1', b'0'..=b'2']
            ),
            _ => false,
        };
        ensure!(valid, "{id}: invalid shortcut {key:?}");
        if let Some(other) = self.0.insert(key.into(), id) {
            bail!("Shortcut {key} registered by both {other} and {id}");
        }
        Ok(())
    }
}
