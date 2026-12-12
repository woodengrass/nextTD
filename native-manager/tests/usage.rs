#[test]
fn usage_lists_supported_commands_and_rejects_stock_zellij() -> std::io::Result<()> {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_tdnext"))
        .arg("install-zellij")
        .output()?;
    assert_eq!(output.status.code(), Some(2));
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(
        text.starts_with("tdnext: unknown command 'install-zellij'"),
        "{text}"
    );
    let usage = text.split_once("commands:").unwrap_or_default().1;
    for command in [
        "list",
        "install",
        "enable",
        "disable",
        "uninstall",
        "desktop",
        "run",
    ] {
        assert!(
            usage
                .lines()
                .any(|line| line.split_whitespace().next() == Some(command)),
            "usage must document {command}"
        );
    }
    assert!(!usage.contains("install-zellij"));
    Ok(())
}

#[test]
fn subcommands_show_help_and_reject_unknown_flags() -> std::io::Result<()> {
    let state = tempfile::tempdir()?;
    for (command, usage) in [
        (&["plugin", "add"][..], "usage: tdnext plugin add"),
        (&["desktop"][..], "usage: tdnext desktop"),
    ] {
        let run = |flag| {
            std::process::Command::new(env!("CARGO_BIN_EXE_tdnext"))
                .args(command)
                .arg(flag)
                .env("TDNEXT_STATE_DIR", state.path())
                .output()
        };
        let help = run("--help")?;
        assert!(help.status.success(), "{help:?}");
        assert!(
            String::from_utf8_lossy(&help.stdout).starts_with(usage),
            "{help:?}"
        );
        assert!(help.stderr.is_empty(), "{help:?}");
        let unknown = run("--unknown")?;
        assert_eq!(unknown.status.code(), Some(2), "{unknown:?}");
        assert!(
            String::from_utf8_lossy(&unknown.stderr).contains("--unknown"),
            "{unknown:?}"
        );
    }
    Ok(())
}
