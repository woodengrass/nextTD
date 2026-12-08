//! The `tdnext` management CLI: list, install, enable, disable, uninstall,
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
mod release;
mod run;
mod session;

use std::process::ExitCode;

use anyhow::{Context, Result};
use tdnext_manager::{Action, Manager};

const USAGE: &str = "usage: tdnext <command> [arguments]

commands:
  list
  install <id>
  enable <id>
  disable <id>
  uninstall <id>
  desktop [DIR]
  run <id>
  version
  update";

fn usage_error(message: &str) -> ExitCode {
    eprintln!("tdnext: {message}\n{USAGE}");
    ExitCode::from(2)
}

fn dispatch(args: &[std::ffi::OsString], release_tag: Option<&str>) -> Result<ExitCode> {
    let (command, rest) = args
        .split_first()
        .map(|(first, rest)| (first.to_str().unwrap_or("<non-UTF-8>"), rest))
        .unwrap_or(("", &[]));
    if rest.is_empty() && command == "shell-provider" {
        let executable = tdnext_manager::current_exe()?;
        tdnext_sdk::open_with::serve("Shell", |directory| {
            if !directory.is_dir() {
                return Err(std::io::Error::other("directory no longer exists"));
            }
            let core = std::env::var_os("TDNEXT_ZELLIJ")
                .ok_or_else(|| std::io::Error::other("no desktop core"))?;
            let output = std::process::Command::new(core)
                .args([
                    "action",
                    "new-pane",
                    "--floating",
                    "--close-on-exit",
                    "--cwd",
                ])
                .arg(directory)
                .arg("--")
                .arg(&executable)
                .arg("shell-here")
                .output()?;
            if !output.status.success() {
                return Err(std::io::Error::other(
                    String::from_utf8_lossy(&output.stderr).into_owned(),
                ));
            }
            Ok(())
        })?;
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
        ("desktop", []) => {
            desktop::desktop(
                &Manager::load().context("loading plugin state")?,
                std::path::Path::new("."),
                release_tag,
            )?;
        }
        ("desktop", [directory]) => {
            desktop::desktop(
                &Manager::load().context("loading plugin state")?,
                std::path::Path::new(directory),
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
