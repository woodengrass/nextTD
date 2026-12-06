# Terminal Desktop Next

Terminal Desktop Next is a native terminal desktop. The product is compiled
binaries: no Python is needed to stage or use it. The archive verifier
(`make verify-dist`) and development checks require Python.

A distribution directory holds the product siblings together: `tdnext` (tool
manager CLI), `tdnext-desktop` (launcher), `tdnext-core` (matching patched
core), `tdnext-settings`, and `tdnext-files`. The launcher
accepts a core that reports native chrome protocol v1 at startup. This is
a compatibility probe, not a build-identity check; stock Zellij is not used.

## Requirements

- Linux x86-64. The release
  executables are statically linked, so any distribution works regardless
  of its glibc or OpenSSL version.
- macOS on Apple Silicon (arm64). The release uses only macOS system libraries;
  Homebrew and Xcode are not needed to install or run it. Intel Macs are unsupported.
- A terminal; a Nerd Font only if you select Codicons (see Icons below)

The project does not require root access or modify existing user settings or
terminal sessions. External tools are installed separately; tool-managed
downloads require your confirmation before anything is installed.

## Installing

Install the latest release for the current user (no root, no Python):

```sh
curl -fsSLO https://github.com/woodengrass/nextTD/releases/latest/download/install.sh && bash install.sh
```

This puts the programs in `~/.local/opt/tdnext` and links `tdnext` into
`~/.local/bin`; running it again updates to the latest release and keeps the
active release and the one it replaced for rollback. Reinstalling the active
release keeps only that release. Pass options to `install.sh`, for example
`bash install.sh --version v0.1.0`; `--help` lists `--dest` and `--bin-dir`. The
installer uses standard GNU shell tools on Linux and the tools already
included in macOS, including its Bash 3.2.

Each release is built and attested by this repository's release workflow.
When the [GitHub CLI](https://cli.github.com/) is logged in, the installer
checks that attestation and refuses a release without one; otherwise it
only checks the published checksum, which detects a corrupted download but
not a tampered release. To check a downloaded archive yourself:

```sh
gh attestation verify tdnext-linux-x86_64.tar.gz --repo woodengrass/nextTD
# On an Apple Silicon Mac:
gh attestation verify tdnext-macos-arm64.tar.gz --repo woodengrass/nextTD
```

To uninstall, remove `~/.local/bin/tdnext` and `~/.local/opt/tdnext`. Your
settings stay in the state directory (`~/.local/share/tdnext` by default).

## Staging a distribution

```sh
make dist DIST=/path/to/dist ZELLIJ_SRC=/path/to/pinned-zellij
```

`DIST` must be a new directory. Building requires Rust (1.95 is pinned in
`rust-toolchain.toml`), a C compiler, Perl, make, pkg-config and a local
`ZELLIJ_SRC` checkout at the pinned commit.

- Linux: install `musl-gcc` (Ubuntu/Debian: `musl-tools`). With rustup,
  staging adds the `x86_64-unknown-linux-musl` target when missing.
- macOS: use native arm64 Rust and the Xcode Command Line Tools (`xcode-select
  --install`); the native Rust target is already available.

Move the resulting directory as a unit; it needs neither the source tree nor
the build tools to run.

## Installing a verified distribution (operator-local)

`scripts/install-verified-dist.sh` activates exactly the tarball that passed
verification, for a local or VM operator target. It is not live deployment:
it keeps the active release and the release it replaced under the given
destination. After activation it ends detached tdnext desktops and reports
the count. It leaves user settings alone and performs no network or publish
writes.

Choose exactly one trust option:

- **Trusted sources only:** `--verify` runs the archive's programs on this
  machine as the operator. It runs `make verify-dist` on a private copy
  and checks the verifier's digest before activating those same bytes.
- **For untrusted archives, the only supported mode is `--digest-file`.**
  Obtain the producer's digest from a passed verification over a separate,
  trusted channel. A checksum supplied inside the archive is not evidence
  of verification. A digest mismatch leaves `current` untouched.

Digest mode uses standard Linux or macOS shell tools and needs no Python. `--verify`
needs the verification workstation with this checkout's Python environment:

```sh
bash scripts/install-verified-dist.sh --archive /path/to/tdnext-linux-x86_64.tar.gz \
  --dest /opt/tdnext --digest-file /path/to/tdnext-linux-x86_64.tar.gz.sha256
# or verify the same bytes first, then activate them:
bash scripts/install-verified-dist.sh --archive ... --dest ... --verify
# preview without switching:
bash scripts/install-verified-dist.sh --archive ... --dest ... --digest-file ... --dry-run
```

Layout unpacks to `<dest>/releases/<full-sha256>/` (exactly `tdnext/` with
the five executables plus the license, regular files only) and flips the
`<dest>/current` symlink with a same-filesystem atomic rename. Obsolete
releases are pruned only after the switch succeeds. If pruning fails, the
installer prints a warning and exits with status 0, with the new release
still active. An existing release is reused only when every file's contents
and modes byte-match the freshly extracted candidate; a tampered release is
refused.
Record-only: each release keeps its `digest.sha256` activation record.
Publish (release assets) and live deployment stay outside this script.

## Managing tools with `tdnext`

From a staged distribution (or place its directory on `PATH`):

```sh
./tdnext list
./tdnext enable files
./tdnext enable settings
./tdnext desktop .
```

`tdnext version` prints the release tag or identifies a development build.
For installs made with the official installer, `tdnext update` runs that same
installer against the latest release, keeping your install paths and settings.
Release builds check for updates in the background at most once a day and show
a cached update notice when you return to the shell after a desktop launch.
Set `TDNEXT_NO_UPDATE_CHECK=1` to disable these checks and notices.

Enabling a tool also enables its dependencies. Disabling or uninstalling a
dependency disables its enabled dependants. Use `tdnext install ID` to install
without enabling; `tdnext uninstall ID` removes its installed state.

Tools resolve state through the existing `TDNEXT_STATE_DIR` directory: set it
to reuse your current state, or leave it unset for the default location.
The manager reads the existing `plugins.json`, `appearance.json` and
`editor.json` formats. User-local views in `plugins/<name>/plugin.toml` now
declare a `command`, optional `args`, and `view_interfaces =
["tdnext.terminal-view.v1"]`. Old Python `entrypoint` and `dependency_hook`
fields are reported as unsupported; the manager does not rewrite them.

## Running the desktop

Start the desktop from the distribution:

```sh
tdnext desktop [DIRECTORY]
```

`tdnext desktop` builds its view list from enabled plugins. The desktop
can also start directly from its own config, independent of `tdnext`:

```sh
tdnext-desktop --config /path/to/desktop.json [DIRECTORY]
```

Without `--config`, the launcher reads `desktop.json` beside its executable.
If that file is absent, it opens `$SHELL`, or `/bin/sh` if unset. An explicit
config containing `{"views":[]}`, or only disabled views, opens an empty
desktop instead. Press `Ctrl+q` to exit. The desktop cannot be started inside
an existing Zellij session.

The launcher keeps session sockets in `$ZELLIJ_SOCKET_DIR` when set, otherwise in
`$XDG_RUNTIME_DIR/tdnext/zellij` (or `/tmp/tdnext-<uid>/zellij` without a runtime directory).
List those sessions with `ZELLIJ_SOCKET_DIR=<dir> tdnext-core list-sessions`.

Views are configured as independent programs, not shell strings; see
`native-desktop/README.md` for the `desktop.json` format. Programs inherit
the working directory and their arguments exactly; no shell interprets
configured commands. `TDNEXT_ZELLIJ` points at the running core and
`TDNEXT_DIRECTORY` carries the initial directory. When migrating a
hand-written view, replace the old Python `-m tdnext.pane view ...`
entrypoint with the sibling executable path (for example `tdnext-files`)
plus its executable arguments.

## Views

- Files (`tdnext-files`): browse and operate on files. Deletion is permanent:
  there is no trash or undo.
- Monitor: runs `btop`. Its full-screen keys apply after it takes over.
- Shell: runs your `$SHELL`, or `/bin/sh` when unset.
- Settings (`tdnext-settings`): manage tools, choose a file editor, and
  configure icons. Tool changes require a desktop restart.
- Icons: Codicons require a compatible Nerd Font installed and selected in
  your terminal; text icons work without one.

Keys:

- Open Settings with `Alt+o`; use Back or `Esc` to return.
- Use `Alt+1` through `Alt+9` to select sidebar views, `F7` to toggle the
  sidebar, and `Ctrl+q` to close the desktop session.
- In Files, use the arrow keys and Enter to navigate; press `?` for file
  operations.
- macOS: terminals send Option+key as a typed character by default, so the
  `Alt` shortcuts above do nothing until Option is set to act as Alt. In
  Ghostty, add `macos-option-as-alt = true` to its config; in Terminal.app,
  enable Settings → Profiles → Keyboard → "Use Option as Meta key"; in iTerm2,
  set Settings → Profiles → Keys → Left Option key to "Esc+".
- Use an English (Latin) input source for desktop shortcuts. With an input
  source such as Zhuyin, single-key shortcuts after a prefix (for example `n`
  after `Ctrl+p`) are not recognized.

## Development (Python, dev only)

`make verify-dist` requires Python and the project's locked test dependencies
(`uv sync --locked`). Neither `make dist` nor the shipped executables need
Python. To run the full development gate:

```sh
make check ZELLIJ_SRC=/path/to/pinned-zellij
```

`make check` requires the pinned Rust 1.95 toolchain with rustfmt and clippy,
uv with Python 3.12, tmux, btop, Neovim, vi and OpenSSL development headers
for the core's host tests. On macOS, install the developer dependencies
with `brew install btop neovim openssl@3 pkg-config tmux` and set
`OPENSSL_DIR="$(brew --prefix openssl@3)"` for `make check`.

The bundled icon provider uses Microsoft Codicons, licensed under
[CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), via the
[Nerd Fonts mappings](https://github.com/ryanoasis/nerd-fonts/tree/v3.5.1).
