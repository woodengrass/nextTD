#!/bin/bash
# Exercise the published activator without needing three actual release assets.
set -euo pipefail

activator="${1:?usage: bash tests/install-release-retention.sh ACTIVATOR}"
work="$(mktemp -d "${TMPDIR:-/tmp}/tdnext-retention.XXXXXX")"
work="$(cd "$work" && pwd -P)"
trap 'rm -rf -- "$work"' EXIT
export HOME="$work/home"
unset XDG_DATA_HOME TDNEXT_STATE_DIR
settings="$HOME/.local/share/tdnext"
dest="$work/dist"
releases="$dest/releases"
mkdir -p "$settings" "$work/tdnext"
printf 'keep my settings\n' >"$work/settings.expected"
cp "$work/settings.expected" "$settings/plugins.json"

make_release() {
  local version="$1" archive="$work/$1.tar.gz" name digest
  for name in desktop files settings shell icons monitor opencode; do
    mkdir -p "$work/tdnext/plugins/$name"
    echo "$name" > "$work/tdnext/plugins/$name/plugin.toml"
  done
  for name in tdnext tdnext-core plugins/desktop/tdnext-desktop plugins/files/tdnext-files plugins/settings/tdnext-settings plugins/shell/shell-provider plugins/opencode/opencode-provider; do
    printf '#!/bin/sh\necho %s\n' "$version" >"$work/tdnext/$name"
    chmod 755 "$work/tdnext/$name"
  done
  printf 'fixture license\n' >"$work/tdnext/LICENSE.zellij-0.45.1"
  COPYFILE_DISABLE=1 tar -czf "$archive" -C "$work" tdnext
  if [[ "$(uname -s)" = Darwin ]]; then
    digest="$(shasum -a 256 <"$archive")"
  else
    digest="$(sha256sum <"$archive")"
  fi
  printf '%s\n' "${digest%% *}" >"$archive.sha256"
  cat "$archive.sha256"
}

install_release() {
  local version="$1"
  shift
  /bin/bash "$activator" --archive "$work/$version.tar.gz" \
    --digest-file "$work/$version.tar.gz.sha256" --dest "$dest" "$@"
}

first="$(make_release first)"
second="$(make_release second)"
third="$(make_release third)"
install_release first
install_release second

# Refuse a switch after committing a valid candidate: reserve the temporary
# link name as a directory in the same process that execs the installer.
if /bin/bash -c '
  mkdir "$1/.current.new.$$" || exit
  exec /bin/bash "$2" --dest "$1" --archive "$3" --digest-file "$3.sha256"
' bash "$dest" "$activator" "$work/third.tar.gz" >"$work/failed.log" 2>&1; then
  echo "install-retention: expected the current switch to fail" >&2
  exit 1
fi
grep -Eq 'rename:|\.current\.new\.' "$work/failed.log" || { cat "$work/failed.log" >&2; exit 1; }
test "$(readlink "$dest/current")" = "releases/$second"
test -d "$releases/$first" && test -d "$releases/$second" && test -d "$releases/$third" || {
  echo "install-retention: failed install removed a release or failed before committing the candidate" >&2
  exit 1
}
echo "install-retention: failed switch left all releases in place"

mkdir "$releases/.stage.other" "$releases/unrelated"
printf 'keep\n' >"$releases/.stage.other/in-progress"
alias_name="$(printf '%064d' 0)"
ln -s "$settings" "$releases/$alias_name"
install_release third --dry-run
test "$(readlink "$dest/current")" = "releases/$second"
test -d "$releases/$first"
install_release third
test "$(readlink "$dest/current")" = "releases/$third"
test "$("$dest/current/tdnext")" = third
diff -u <(printf '%s\n' "$second" "$third" unrelated | LC_ALL=C sort) \
  <(cd "$releases" && find . -mindepth 1 -maxdepth 1 -type d ! -name '.stage.*' |
    sed 's|^\./||' | LC_ALL=C sort) || {
  echo "install-retention: expected only the active and previous release directories" >&2
  exit 1
}
test -L "$releases/$alias_name"
test "$(cat "$releases/.stage.other/in-progress")" = keep
cmp "$work/settings.expected" "$settings/plugins.json"

install_release third
test "$(readlink "$dest/current")" = "releases/$third"
test ! -e "$releases/$second"
echo "install-retention: current, previous, dry-run, reinstall and settings checks passed"
