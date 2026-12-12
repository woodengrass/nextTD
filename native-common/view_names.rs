use std::collections::HashSet;

use anyhow::{Result, bail};

pub fn tab_name(id: &str, name: &str, header: bool) -> String {
    if header {
        format!("tdnext-header:{id}")
    } else {
        name.to_owned()
    }
}

#[derive(Default)]
pub struct ViewNames<'a> {
    ids: HashSet<&'a str>,
    tabs: HashSet<String>,
}

impl<'a> ViewNames<'a> {
    pub fn check(&mut self, id: &'a str, name: &str, header: bool) -> Result<()> {
        if id.is_empty() || name.is_empty() {
            bail!("view id, name, and command must not be empty");
        }
        if !self.ids.insert(id) || !self.tabs.insert(tab_name(id, name, header)) {
            bail!("view ids and tab names must be unique");
        }
        if id.chars().chain(name.chars()).any(char::is_control) {
            bail!("view fields cannot contain control characters");
        }
        Ok(())
    }
}
