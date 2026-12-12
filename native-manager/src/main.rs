//! The `tdnext` management CLI: plugin add, list, install, enable, disable, uninstall,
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
mod opencode;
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
  plugin add [--yes] <path-or-https-url>
  list
  install <id>
  enable <id>
  disable <id>
  uninstall <id>
  desktop [--debug] [DIR]
  run <id>
  version
  update";

const ADD_HELP: &str = "usage: tdnext plugin add [--yes] <path-or-https-url>

Install and enable a plugin from a directory, .tar.gz archive, or HTTPS URL.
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
        ("plugin", [verb, flag]) if verb == "add" && flag == "--help" => {
            println!("{ADD_HELP}");
            return Ok(ExitCode::SUCCESS);
        }
        ("desktop", [flag]) if flag == "--help" => {
            println!("{DESKTOP_HELP}");
            return Ok(ExitCode::SUCCESS);
        }
        _ => (),
    }
    if matches!(
        command,
        "version" | "update" | "shell-provider" | "opencode-provider"
    ) {
        tdnext_manager::recover_plugin_add().context("recovering interrupted plugin add")?;
    }
    if rest.is_empty() && command == "shell-provider" {
        let executable = tdnext_manager::current_exe()?;
        tdnext_sdk::open_with::serve("Shell", |directory| {
            if !directory.is_dir() {
                return Err(std::io::Error::other("directory no longer exists"));
            }
            tdnext_sdk::open_with::new_pane(directory, &executable, &["shell-here"])
        })?;
        return Ok(ExitCode::SUCCESS);
    }
    if rest.is_empty() && command == "opencode-provider" {
        opencode::serve()?;
        return Ok(ExitCode::SUCCESS);
    }
    if rest.is_empty() && command == "shell-here" {
        run::run_view(&Manager::load()?, "shell", Some(std::env::current_dir()?))?;
        return Ok(ExitCode::SUCCESS);
    }
    if command.is_empty() {
        return Ok(usage_error("no command given"));
    }
    if !matches!(
        command,
        "list"
            | "plugin"
            | "install"
            | "enable"
            | "disable"
            | "uninstall"
            | "desktop"
            | "run"
            | "version"
            | "update"
    ) {
        return Ok(usage_error(&format!("unknown command '{command}'")));
    }
    fn plugin_id(id: &std::ffi::OsStr) -> Result<&str> {
        id.to_str().context("plugin ID must be UTF-8")
    }
    match (command, rest) {
        ("plugin", [verb]) if verb == "add" => {
            return Ok(usage_error("missing source for 'plugin add'"));
        }
        ("plugin", [verb, flag]) if verb == "add" && flag == "--yes" => {
            return Ok(usage_error("missing source for 'plugin add'"));
        }
        ("plugin", [verb, rest @ ..]) if verb == "add" => {
            let (source, yes) = match rest {
                [source] => (source, false),
                [flag, source] | [source, flag] if flag == "--yes" => (source, true),
                _ => return Ok(usage_error("unexpected arguments for 'plugin add'")),
            };
            if source.as_encoded_bytes().starts_with(b"-") {
                return Ok(usage_error(&format!(
                    "unknown flag '{}'",
                    source.to_string_lossy()
                )));
            }
            plugin_source::add(source, yes)?;
        }
        ("version", []) => println!(
            "{}",
            release_tag.unwrap_or("development build (not a release)")
        ),
        ("update", []) => release::update(release_tag)?,
        ("list", []) => {
            ops::list(&Manager::load().context("loading plugin state")?)?;
        }
        ("install", [id]) => {
            ops::apply_and_report(
                &Manager::load().context("loading plugin state")?,
                Action::Install,
                plugin_id(id)?,
            )?;
        }
        ("enable", [id]) => {
            ops::apply_and_report(
                &Manager::load().context("loading plugin state")?,
                Action::Enable,
                plugin_id(id)?,
            )?;
        }
        ("disable", [id]) => {
            ops::apply_and_report(
                &Manager::load().context("loading plugin state")?,
                Action::Disable,
                plugin_id(id)?,
            )?;
        }
        ("uninstall", [id]) => {
            ops::apply_and_report(
                &Manager::load().context("loading plugin state")?,
                Action::Uninstall,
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
