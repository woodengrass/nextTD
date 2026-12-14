//! CLI source selection and consent for HTTPS plugin archives.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest as _, Sha256};
use tdnext_manager::{Manifest, add_plugin};

pub fn add(source: &OsStr, yes: bool) -> Result<()> {
    let id = if let Some(url) = source.to_str().filter(|value| has_scheme(value)) {
        add_from_url(url, yes)?
    } else {
        add_plugin(|_| Ok(PathBuf::from(source)), |_, _| Ok(()))?
    };
    if let Err(error) = writeln!(io::stdout().lock(), "Installed and enabled: {id}") {
        let _ = writeln!(
            io::stderr().lock(),
            "tdnext: Installed and enabled: {id} (could not write to stdout: {error})"
        );
    }
    Ok(())
}

fn has_scheme(value: &str) -> bool {
    value.split_once(':').is_some_and(|(scheme, _)| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    })
}

fn add_from_url(url: &str, yes: bool) -> Result<String> {
    ensure!(
        url.starts_with("https://"),
        "Only https:// URLs are supported for plugin downloads"
    );
    add_plugin(
        |work| fetch_archive(url, work),
        |manifest, dependencies| confirm(url, manifest, dependencies, yes),
    )
}

fn fetch_archive(url: &str, work: &Path) -> Result<PathBuf> {
    // An orphaned curl must not be able to open a later add's download path.
    let work = tempfile::tempdir_in(work)?.keep();
    let archive = work.join("plugin.tar.gz");
    let status = download(url, &archive)?;
    ensure!(status == 200, "Cannot download {url}: HTTP {status}");

    let checksum = work.join("plugin.tar.gz.sha256");
    let (path, query) = url.split_at(url.find(['?', '#']).unwrap_or(url.len()));
    let mut out = io::stdout().lock();
    match download(&format!("{path}.sha256{query}"), &checksum)? {
        200 => {
            verify_checksum(&archive, &fs::read_to_string(checksum)?)?;
            writeln!(out, "Verified SHA-256 for {url}")?;
        }
        404 | 410 => writeln!(
            out,
            "No .sha256 published for {url}; proceeding without a checksum"
        )?,
        status => bail!("Cannot download the .sha256 for {url}: HTTP {status}"),
    }
    Ok(archive)
}

fn download(url: &str, output: &Path) -> Result<u16> {
    // Keep redirects HTTPS-only as well (url-install-https-checksum-and-confirm.adr.md).
    let output = crate::release::curl()
        .args([
            "--location",
            "--globoff",
            "--silent",
            "--show-error",
            "--connect-timeout",
            "10",
            "--max-time",
            "120",
            "--write-out",
            "%{http_code}",
            "--output",
        ])
        .arg(output)
        .args(["--url", url])
        .output()
        .context("Cannot start curl for the plugin download")?;
    ensure!(
        output.status.success(),
        "Cannot download {url}: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(std::str::from_utf8(&output.stdout)?.parse()?)
}

fn verify_checksum(archive: &Path, checksum: &str) -> Result<()> {
    let line = checksum.trim_end_matches(['\r', '\n']);
    let (expected, filename) = line
        .split_at_checked(64)
        .context("Invalid .sha256: expected sha256sum format")?;
    ensure!(
        expected.bytes().all(|byte| byte.is_ascii_hexdigit())
            && (filename.starts_with("  ") || filename.starts_with(" *"))
            && filename.len() > 2
            && !filename.contains(['\r', '\n']),
        "Invalid .sha256: expected sha256sum format"
    );
    let mut digest = Sha256::new();
    io::copy(&mut File::open(archive)?, &mut digest)?;
    let actual = format!("{:x}", digest.finalize());
    ensure!(
        actual.eq_ignore_ascii_case(expected),
        "SHA-256 mismatch: expected {expected}, got {actual}"
    );
    Ok(())
}

fn confirm(url: &str, manifest: &Manifest, dependencies: &[Manifest], yes: bool) -> Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "Source: {url}")?;
    write_plugin(&mut out, "Plugin", manifest)?;
    for dependency in dependencies {
        write_plugin(&mut out, "Also enabling", dependency)?;
    }
    if !yes {
        write!(out, "Install and enable this plugin? [y/N] ")?;
        out.flush()?;
        let mut answer = String::new();
        io::stdin().read_line(&mut answer)?;
        writeln!(out)?;
        ensure!(
            answer.trim_end_matches(['\r', '\n']) == "y",
            "Installation declined"
        );
    }
    Ok(())
}

fn write_plugin(out: &mut impl io::Write, label: &str, manifest: &Manifest) -> Result<()> {
    writeln!(out, "{label}: {} ({:?})", manifest.id, manifest.name)?;
    if manifest.id == "shell" {
        let shell_env = std::env::var_os("SHELL");
        let mut shell = crate::run::shell_invocation(
            manifest.command.as_deref(),
            manifest.args.clone(),
            shell_env.as_deref(),
        );
        if let Some(name) = shell.program.to_str().filter(|name| !name.contains('/'))
            && let Some(path) = tdnext_manager::Manager::load()?.executable(name)
        {
            shell.program = path;
        }
        write_program(out, "View", shell.program.as_os_str(), &shell.args)?;
    } else if let Some(program) = &manifest.command {
        write_program(out, "View", OsStr::new(program), &manifest.args)?;
    }
    let companion = manifest
        .ipc
        .as_ref()
        .and_then(|ipc| ipc.companion.split_first());
    if let Some((program, args)) = companion {
        write_program(out, "Companion", OsStr::new(program), args)?;
    }
    if manifest.id != "shell" && manifest.command.is_none() && companion.is_none() {
        writeln!(out, "Programs: none declared")?;
    }
    Ok(())
}

fn write_program(
    out: &mut impl io::Write,
    role: &str,
    program: &OsStr,
    args: &[String],
) -> io::Result<()> {
    write!(out, "{role}: {program:?}")?;
    for arg in args {
        write!(out, " {arg:?}")?;
    }
    writeln!(out)
}
