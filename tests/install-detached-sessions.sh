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
old="${2:-$work/tdnext}"
personal="$work/personal"

cleanup() {
  local result=$?
  if [[ -x "$old/tdnext-core" ]]; then
    ZELLIJ_SOCKET_DIR="$socket_dir" "$old/tdnext-core" kill-all-sessions --yes >/dev/null 2>&1 || true
    ZELLIJ_SOCKET_DIR="$personal" "$old/tdnext-core" kill-all-sessions --yes >/dev/null 2>&1 || true
  fi
  tmux -S "$tmux_socket" kill-server 2>/dev/null || true
  rm -rf -- "$work"
  return "$result"
}
trap cleanup EXIT
mkdir -m 700 "$HOME" "$XDG_RUNTIME_DIR" "$personal"
if (($# == 1)); then tar -xzf "$archive" -C "$work"; fi

listing() {
  ZELLIJ_SOCKET_DIR="$1" "$old/tdnext-core" list-sessions --short 2>/dev/null | sort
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

core() {
  ZELLIJ_SOCKET_DIR="$socket_dir" "$old/tdnext-core" "$@"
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
tmux -S "$tmux_socket" send-keys -t detached Enter
core --session "$detached" action detach
client_detached() {
  ! tmux -S "$tmux_socket" has-session -t "=$1" 2>/dev/null
}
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
core --session "$watched" action detach
wait_for client_detached watch_target
wait_for watcher_ready

printf 'layout { pane; }\n' >"$HOME/personal.kdl"
start unrelated env ZELLIJ_SOCKET_DIR="$personal" \
  "$old/tdnext-core" --new-session-with-layout "$HOME/personal.kdl"
unrelated_ready() { test -n "$(listing "$personal")"; }
wait_for unrelated_ready
tmux -S "$tmux_socket" kill-session -t unrelated
unrelated="$(listing "$personal")"

echo "Before install: detached=$detached; attached=$attached; watched=$watched; unrelated=$unrelated"
for name in "$detached" "$attached" "$watched"; do
  echo "Server $name list-clients:"
  core --session "$name" action list-clients
done
bash "$assets/install-verified-dist.sh" --archive "$archive" --dest "$work/install" \
  --digest-file "$archive.sha256" | tee "$work/install.log"
after="$(listing "$socket_dir")"
echo "After install: desktop sessions=$(echo "$after" | paste -sd , -); unrelated=$(listing "$personal")"
test "$after" = "$(printf '%s\n' "$attached" "$watched" | sort)" ||
  { echo "Expected only desktop $attached and watched desktop $watched to remain" >&2; exit 1; }
test "$(listing "$personal")" = "$unrelated"
desktop_ready attached
watcher_ready
grep -Fxq 'install-verified-dist: cleaned 1 detached tdnext desktop session(s).' "$work/install.log"
