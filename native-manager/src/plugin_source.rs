use anyhow::{Result, ensure};
use std::io::{self, Write as _};

pub fn add(sources: &[&std::ffi::OsString], yes: bool) -> Result<()> {
    let manager = tdnext_manager::Manager::load()?;
    let added = manager.add(
        sources,
        |preview| {
            let mut out = io::stdout().lock();
            write!(out, "{preview}")?;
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
        },
        crate::ops::confirm,
    )?;
    for id in added {
        report(&id);
    }
    Ok(())
}
fn report(id: &str) {
    if let Err(error) = writeln!(io::stdout().lock(), "Installed and enabled: {id}") {
        let _ = writeln!(
            io::stderr().lock(),
            "tdnext: Installed and enabled: {id} (could not write to stdout: {error})"
        );
    }
}
