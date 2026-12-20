# Terminal Desktop Next

[繁體中文](README.zh-TW.md)

Terminal Desktop Next (`tdnext`) is a plugin-based terminal desktop with a
bundled, patched Zellij 0.45.1 core. It supports Linux x86-64 and macOS on Apple
Silicon (arm64).

## Install and update

Run this in your terminal to install the latest release for your user account.
You don't need root access or Python.

```sh
curl -fsSLO https://github.com/woodengrass/nextTD/releases/latest/download/install.sh && bash install.sh
```

The installer puts the programs in `~/.local/opt/tdnext` and links `tdnext`
in `~/.local/bin`. Add `~/.local/bin` to your `PATH` if needed.

Use `tdnext version` to see your version. If you installed with the command
above, run `tdnext update` to install the latest release while keeping your
install paths and settings. Release builds check in the background when you
start the desktop, cache the result for 24 hours, and show a notice when you
return to the shell if the cached result indicates a newer release. Set
`TDNEXT_NO_UPDATE_CHECK=1` to turn off automatic checks and notices.

## Use the desktop

```sh
tdnext list
tdnext add desktop files settings
tdnext desktop
```

`add` installs or updates a plugin and enables it. Pass a release ID, local directory,
`.tar.gz` archive, or HTTPS URL. To stop a plugin without removing its files, use
`tdnext disable <id>`; restore it with `tdnext enable <id>`. `tdnext remove <id>`
deletes its installed files, including for release plugins. Settings offers the same
four actions. `tdnext update` refreshes added release packages without re-enabling them.

Add or enable required plugins and service providers explicitly. A view needs a
compatible enabled host. If a dependency is disabled or removed, `tdnext list` and
Settings show what is missing. The dependent stays enabled and starts again on the
next desktop launch after its requirements are restored.

`tdnext desktop` opens your enabled views in the current directory. To start
elsewhere, pass a directory (`tdnext desktop /path/to/directory`). Start it
outside any existing Zellij session.

- `Alt+1` through `Alt+9`: select a sidebar view. `F7`: toggle the sidebar.
- `Alt+o`: open Settings when enabled. Choose **Back** or press `Esc` to
  return. Restart the desktop after changing which plugins are enabled.
- In Files, use the arrow keys and `Enter` to navigate and `?` to see file
  operations. File deletion is permanent.
- `Ctrl+q`: close the desktop session.

Use an English input source for shortcuts. On macOS, set your terminal to send
Option as Alt: in Ghostty use `macos-option-as-alt = true`; in Terminal.app
enable **Use Option as Meta key** under **Profiles → Keyboard**; in iTerm2
set **Left Option key** to **Esc+** under **Profiles → Keys**.

The optional Monitor view needs `btop`. If you choose Codicons in Settings,
select a compatible Nerd Font in your terminal; text icons need no special font.

To use your own [OpenCode CLI](https://opencode.ai) from Files, put `opencode`
on your `PATH`, run `tdnext add opencode`, and restart the desktop. Press
`o` on a directory to start OpenCode there, or on a file to explain it or edit
it with a one-line instruction. Each action opens a new interactive pane.
`tdnext disable opencode` turns the integration off.

## Settings and uninstall

Settings are stored in `~/.local/share/tdnext` by default, or in
`$XDG_DATA_HOME/tdnext` if `XDG_DATA_HOME` is set to an absolute path. Set
`TDNEXT_STATE_DIR` to use a different directory.

To uninstall a default installation, remove `~/.local/bin/tdnext` and
`~/.local/opt/tdnext`. Your settings remain in the state directory.

For development and release verification, see [AGENTS.md](AGENTS.md).
To build a plugin, see the [plugin author guide (Traditional Chinese)](docs/plugin-guide.md).

## License

Terminal Desktop Next is licensed under the [MIT License](LICENSE). The bundled
core retains the [Zellij license](patches/LICENSE.zellij-0.45.1).
Microsoft Codicons are licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)
and used via the [Nerd Fonts mappings](https://github.com/ryanoasis/nerd-fonts/tree/v3.5.1).
