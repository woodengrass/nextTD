//! The `tdnext` management CLI: add, list, enable, disable, remove,
//! desktop, run, version, and update.
//!
//! Settings and the CLI share the `tdnext_manager` library; content programs
//! run as independent processes. Lifecycle commands resolve the shared
//! absolute state root through the manager and fail with a useful message
//! for a missing target or host.

mod config;
mod desktop;
mod icons;
mod launch;
mod local_env;

mod ops;
mod plugin_source;
mod release;
mod run;
mod session;

use std::process::ExitCode;

use anyhow::{Context, Result};
use tdnext_manager::{Action, Manager};

const USAGE: &str = "usage: tdnext <command> [arguments]

commands:
  add [--yes] <id-or-path-or-https-url>...
  list
  enable <id>
  disable <id>
  remove <id>
  desktop [--debug] [DIR]
  run <id>
  version
  update";

const ADD_HELP: &str = "usage: tdnext add [--yes] <id-or-path-or-https-url>...

Install or update and enable plugins by ID, directory, .tar.gz archive, or HTTPS URL.
  --yes   Skip the HTTPS installation confirmation.";
const DESKTOP_HELP: &str = "usage: tdnext desktop [--debug] [DIR]

Launch the desktop in DIR (default: the current directory).
  --debug   Write plugin debug logs.";

fn usage_error(message: &str) -> ExitCode {
    eprintln!("tdnext: {message}\n{USAGE}");
    ExitCode::from(2)
}

fn dispatch(args: &[std::ffi::OsString], release_tag: Option<&str>) -> Result<ExitCode> {
    let (command, rest) = args
        .split_first()
        .map(|(first, rest)| (first.to_str().unwrap_or("<non-UTF-8>"), rest))
        .unwrap_or(("", &[]));
    match (command, rest) {
        ("add", [flag]) if flag == "--help" => {
            println!("{ADD_HELP}");
            return Ok(ExitCode::SUCCESS);
        }
        ("desktop", [flag]) if flag == "--help" => {
            println!("{DESKTOP_HELP}");
            return Ok(ExitCode::SUCCESS);
        }
        _ => (),
    }
    if matches!(command, "version" | "update") {
        tdnext_manager::recover_plugin_add().context("recovering interrupted add")?;
    }
    if command.is_empty() {
        return Ok(usage_error("no command given"));
    }
    if !matches!(
        command,
        "list" | "add" | "enable" | "disable" | "remove" | "desktop" | "run" | "version" | "update"
    ) {
        return Ok(usage_error(&format!("unknown command '{command}'")));
    }
    fn plugin_id(id: &std::ffi::OsStr) -> Result<&str> {
        id.to_str().context("plugin ID must be UTF-8")
    }
    match (command, rest) {
        ("add", args) => {
            let mut sources = Vec::new();
            let mut yes = false;
            for arg in args {
                if arg == "--yes" && !yes {
                    yes = true;
                } else if arg.as_encoded_bytes().starts_with(b"-") {
                    return Ok(usage_error(&format!(
                        "unknown flag '{}'",
                        arg.to_string_lossy()
                    )));
                } else {
                    sources.push(arg);
                }
            }
            if sources.is_empty() {
                return Ok(usage_error("missing source for 'add'"));
            }
            plugin_source::add(&sources, yes)?;
        }
        ("version", []) => println!(
            "{}",
            release_tag.unwrap_or("development build (not a release)")
        ),
        ("update", []) => release::update(release_tag)?,
        ("list", []) => {
            if std::env::var_os("TDNEXT_SYNC_RELEASE").is_some() {
                tdnext_manager::sync_release()?;
            }
            ops::list(&Manager::load().context("loading plugin state")?)?;
        }
        ("enable", [id]) => {
            ops::apply_and_report(
                Manager::load().context("loading plugin state")?,
                Action::Enable,
                plugin_id(id)?,
            )?;
        }
        ("disable", [id]) => {
            ops::apply_and_report(
                Manager::load().context("loading plugin state")?,
                Action::Disable,
                plugin_id(id)?,
            )?;
        }
        ("remove", [id]) => {
            ops::apply_and_report(
                Manager::load().context("loading plugin state")?,
                Action::Remove,
                plugin_id(id)?,
            )?;
        }
        ("desktop", args) => {
            let (debug, directory) = match args {
                [] => (false, None),
                [flag] if flag == "--debug" => (true, None),
                [directory] => (false, Some(directory)),
                [flag, directory] | [directory, flag]
                    if flag == "--debug" && directory != "--debug" =>
                {
                    (true, Some(directory))
                }
                _ => return Ok(usage_error("unexpected arguments for 'desktop'")),
            };
            if let Some(flag) = directory.filter(|arg| arg.as_encoded_bytes().starts_with(b"-")) {
                return Ok(usage_error(&format!(
                    "unknown flag '{}'",
                    flag.to_string_lossy()
                )));
            }
            desktop::desktop(
                Manager::load().context("loading plugin state")?,
                directory.map_or(std::path::Path::new("."), std::path::Path::new),
                debug,
                release_tag,
            )?;
        }
        ("run", [id]) => {
            run::run_view(
                &Manager::load().context("loading plugin state")?,
                plugin_id(id)?,
                None,
            )?;
        }
        _ => {
            return Ok(usage_error(&format!(
                "unexpected arguments for '{command}'"
            )));
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match dispatch(&args, release::tag()) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("tdnext: {error:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod release_tests;
