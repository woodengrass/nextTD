use anyhow::{Context, Result};
use serde::Serialize;

use crate::config::{Config, Placement};
use crate::executable_path::current_exe;

#[derive(Serialize)]
struct Chrome<'a> {
    id: &'a str,
    name: &'a str,
    icon: &'a str,
    shortcuts: &'a str,
    header_label: String,
    placement: Placement,
    tab_name: String,
}

fn kdl_key(key: &str) -> String {
    key.replace('+', " ")
}

fn numbered_views(config: &Config) -> Option<(&str, usize)> {
    let (modifier, _) = config.bindings.views.as_deref()?.split_once('+')?;
    let count = config
        .views
        .iter()
        .take_while(|v| v.placement == Placement::Sidebar)
        .count();
    Some((modifier, count.min(9)))
}

pub fn chrome(config: &Config) -> Result<Vec<u8>> {
    let host = &config.bindings;
    let mut hints = String::from("Global:");
    let quit_hint = host
        .quit
        .as_ref()
        .map_or_else(String::new, |key| format!(" {key} quit"));
    hints.push_str(&quit_hint);
    if let Some(key) = &host.panes {
        hints.push_str(&format!(" {key} panes"));
    }
    for view in &config.views {
        if let Some(key) = &view.bindings.open {
            let target = if view.placement == Placement::Header {
                "header"
            } else {
                &view.name
            };
            hints.push_str(&format!(" {key} {target}"));
        }
    }
    match numbered_views(config) {
        None | Some((_, 0)) => (),
        Some((modifier, 1)) => hints.push_str(&format!(" {modifier}+1 view")),
        Some((modifier, count)) => hints.push_str(&format!(" {modifier}+1..{count} views")),
    }
    let entries: Vec<_> = config
        .views
        .iter()
        .map(|view| Chrome {
            id: &view.id,
            name: &view.name,
            icon: &view.icon,
            shortcuts: &view.shortcuts,
            header_label: match &view.bindings.open {
                Some(key) => format!(" {} [{key}] ", view.name),
                None => format!(" {} ", view.name),
            },
            placement: view.placement,
            tab_name: view.tab_name(),
        })
        .collect();
    Ok(serde_json::to_vec(&serde_json::json!({
        "items": entries,
        "global_hints": hints,
        "quit_hint": quit_hint,
        "switch_hint": host.views.as_ref().map_or_else(String::new, |key| format!(" {key} switch")),
        "collapse_hint": host.sidebar.as_ref().map_or_else(|| " Collapse".to_owned(), |key| format!(" {key}: Collapse")),
        "toggle_key": host.sidebar.as_deref().map(kdl_key),
    }))?)
}

fn quoted(value: &str) -> Result<String> {
    Ok(serde_json::to_string(value)?)
}

pub fn layout(config: &Config) -> Result<String> {
    let mut text = String::from("layout {\n");
    if config.views.is_empty() {
        let executable = current_exe()?;
        let path = executable.to_str().context("launcher path is not UTF-8")?;
        text.push_str(&format!(
            "tab name=\"Desktop\" focus=true {{\n pane focus=true borderless=true command={} {{\n  args \"--internal-empty-pane\"\n }}\n}}\n",
            quoted(path)?
        ));
    }
    for (index, view) in config.views.iter().enumerate() {
        let focus = if index == 0 { " focus=true" } else { "" };
        text.push_str(&format!(
            "tab name={}{focus} {{\n pane focus=true borderless=true command={} {{\n",
            quoted(&view.tab_name())?,
            quoted(&view.command)?
        ));
        if !view.args.is_empty() {
            text.push_str("  args");
            for arg in &view.args {
                text.push(' ');
                text.push_str(&quoted(arg)?);
            }
            text.push('\n');
        }
        text.push_str(" }\n}\n");
    }
    text.push_str("}\n");
    Ok(text)
}

pub fn settings(config: &Config) -> Result<String> {
    let mut text = String::from(include_str!("theme.kdl"));
    // Zellij applies unbind after bind within a block. Clear inherited
    // actions in a separate block before installing plugin registrations.
    text.push_str(
        r#"
keybinds {
 session {
  unbind "w" "c" "p" "a" "s" "l"
 }
 shared_except "locked" {
  unbind "Alt p" "Alt o" "Ctrl q" "Ctrl p"
 }
 shared_except "locked" {
  unbind "Alt Shift p"
"#,
    );
    if let Some(key) = &config.bindings.quit {
        text.push_str(&format!("  bind \"{}\" {{ Quit; }}\n", kdl_key(key)));
    }
    if let Some((modifier, count)) = numbered_views(config) {
        for index in 1..=count {
            text.push_str(&format!(
                "  bind \"{modifier} {index}\" {{ GoToTab {index}; }}\n"
            ));
        }
    }
    for (index, view) in config.views.iter().enumerate() {
        if let Some(key) = &view.bindings.open {
            let action = match view.placement {
                Placement::Header => format!("OpenTabWithReturn {}", quoted(&view.tab_name())?),
                Placement::Sidebar => format!("GoToTab {}", index + 1),
            };
            text.push_str(&format!("  bind \"{}\" {{ {action}; }}\n", kdl_key(key)));
        }
    }
    text.push_str(" }\n");
    if let Some(key) = &config.bindings.panes {
        let key = kdl_key(key);
        text.push_str(&format!(
            " shared_except \"locked\" \"pane\" {{\n  bind \"{key}\" {{ SwitchToMode \"Pane\"; }}\n }}\n pane {{\n  bind \"{key}\" {{ SwitchToMode \"Normal\"; }}\n }}\n"
        ));
    }
    text.push_str("}\n");
    Ok(text)
}
