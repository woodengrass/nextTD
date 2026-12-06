#!/bin/bash
# Exercise the published installer against real desktop servers.
set -euo pipefail

assets="${1:?usage: bash tests/install-detached-sessions.sh ASSETS [OLD_DIST]}"
case "$(uname -s)" in
  Darwin) archive="$assets/tdnext-macos-arm64.tar.gz" ;;
  Linux) archive="$assets/tdnext-linux-x86_64.tar.gz" ;;
esac
work="$(mktemp -d /tmp/tdi.XXXXXX)"
work="$(cd "$work" && pwd -P)"
export HOME="$work/home" XDG_RUNTIME_DIR="$work/run" TMPDIR="$work" SHELL=/bin/sh
unset ZELLIJ ZELLIJ_SESSION_NAME ZELLIJ_SOCKET_DIR TDNEXT_STATE_DIR XDG_CONFIG_HOME XDG_DATA_HOME XDG_CACHE_HOME
socket_dir="$XDG_RUNTIME_DIR/tdnext/zellij"
tmux_socket="$work/tmux"
old_dist="${2:-$work/tdnext}"
dest="$work/install"
personal="$work/personal"

cleanup() {
  local result=$?
  if [[ -x "$old_dist/tdnext-core" ]]; then
    ZELLIJ_SOCKET_DIR="$socket_dir" "$old_dist/tdnext-core" kill-all-sessions --yes >/dev/null 2>&1 || true
    ZELLIJ_SOCKET_DIR="$personal" "$old_dist/tdnext-core" kill-all-sessions --yes >/dev/null 2>&1 || true
  fi
  tmux -S "$tmux_socket" kill-server 2>/dev/null || true
  rm -rf -- "$work"
  return "$result"
}
trap cleanup EXIT
mkdir -m 700 "$HOME" "$XDG_RUNTIME_DIR" "$personal"
if (($# == 1)); then tar -xzf "$archive" -C "$work"; fi

# Install the old binaries under a different release digest so this is an
# update, even when the fixture and candidate packages use the same binaries.
mkdir "$work/previous"
cp -R "$old_dist" "$work/previous/tdnext"
printf '\nInstaller update fixture\n' >>"$work/previous/tdnext/LICENSE.zellij-0.45.1"
tar -czf "$work/previous.tar.gz" -C "$work/previous" tdnext
(
  cd "$work"
  case "$(uname -s)" in
    Darwin) shasum -a 256 previous.tar.gz ;;
    Linux) sha256sum previous.tar.gz ;;
  esac
) >"$work/previous.tar.gz.sha256"
bash "$assets/install-verified-dist.sh" --archive "$work/previous.tar.gz" --dest "$dest" \
  --digest-file "$work/previous.tar.gz.sha256" >/dev/null
old="$(cd "$dest/current" && pwd -P)"

listing() {
  ZELLIJ_SOCKET_DIR="$1" "$old_dist/tdnext-core" list-sessions --short 2>/dev/null | sort
}

wait_for() {
  local tries
  for ((tries=0; tries<100; tries++)); do
    if "$@"; then return 0; fi
    sleep 0.1
  done
  echo "Timed out waiting for: $*" >&2
  return 1
}

start() {
  env -u TMUX tmux -f /dev/null -S "$tmux_socket" new-session -d -s "$1" -x 100 -y 32 "${@:2}"
}

desktop_ready() {
  tmux -S "$tmux_socket" capture-pane -t "$1" -p | grep 'Shell' >/dev/null
}

start detached "$old/tdnext-desktop" "$HOME"
wait_for desktop_ready detached
detached="$(listing "$socket_dir")"
test -n "$detached"
client_detached() {
  ! tmux -S "$tmux_socket" has-session -t "=$1" 2>/dev/null
}
tmux -S "$tmux_socket" send-keys -t detached C-o d
wait_for client_detached detached
test "$(listing "$socket_dir")" = "$detached"

start attached "$old/tdnext-desktop" "$HOME"
wait_for desktop_ready attached
before="$(listing "$socket_dir")"
attached="$(printf '%s\n' "$before" | grep -Fxv "$detached")"
test -n "$attached"

start watch_target "$old/tdnext-desktop" "$HOME"
wait_for desktop_ready watch_target
watched="$(listing "$socket_dir" | grep -Fxv -e "$detached" -e "$attached")"
start watcher env ZELLIJ_SOCKET_DIR="$socket_dir" "$old/tdnext-core" watch "$watched"
tmux -S "$tmux_socket" send-keys -t watch_target 'echo connected-watcher' Enter
watcher_ready() {
  tmux -S "$tmux_socket" capture-pane -t watcher -p | grep 'connected-watcher' >/dev/null
}
wait_for watcher_ready
tmux -S "$tmux_socket" send-keys -t watch_target C-o d
wait_for client_detached watch_target
wait_for watcher_ready

start standalone "$old_dist/tdnext-desktop" "$HOME"
wait_for desktop_ready standalone
standalone="$(listing "$socket_dir" | grep -Fxv -e "$detached" -e "$attached" -e "$watched")"
test -n "$standalone"
tmux -S "$tmux_socket" send-keys -t standalone C-o d
wait_for client_detached standalone

printf 'layout { pane; }\n' >"$HOME/personal.kdl"
start unrelated env ZELLIJ_SOCKET_DIR="$personal" \
  "$old/tdnext-core" --new-session-with-layout "$HOME/personal.kdl"
unrelated_ready() { test -n "$(listing "$personal")"; }
wait_for unrelated_ready
tmux -S "$tmux_socket" kill-session -t unrelated
unrelated="$(listing "$personal")"

echo "Before update: detached=$detached; attached=$attached; watched=$watched; standalone=$standalone; unrelated=$unrelated"
before="$(listing "$socket_dir")"
test "$before" = "$(printf '%s\n' "$detached" "$attached" "$watched" "$standalone" | sort)"
state="$HOME/.local/share/tdnext"
"$old/tdnext" enable files >/dev/null
cp "$state/plugins.json" "$work/plugins.json"
bash "$assets/install.sh" --base-url "file://$assets" --dest "$dest" \
  --bin-dir "$work/bin" | tee "$work/install.log"
test "$(readlink "$dest/current")" = "releases/$(cut -d ' ' -f 1 "$archive.sha256")"
test ! "$dest/current" -ef "$old"
cmp "$state/plugins.json" "$work/plugins.json"
after="$(listing "$socket_dir")"
echo "After update: desktop sessions=$(echo "$after" | paste -sd , -); unrelated=$(listing "$personal")"
test "$after" = "$before" ||
  { echo "Expected all legacy desktops to remain when safe cleanup is unavailable" >&2; exit 1; }
test "$(listing "$personal")" = "$unrelated"
desktop_ready attached
watcher_ready
grep -Fxq 'install-verified-dist: desktop session cleanup skipped; cleaned 0 detached tdnext desktop session(s).' "$work/install.log"
