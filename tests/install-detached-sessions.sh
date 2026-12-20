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
export HOME="$work/home" XDG_RUNTIME_DIR="$work/run" TMPDIR="$work" SHELL=/bin/sh LC_ALL=C
unset ZELLIJ ZELLIJ_SESSION_NAME ZELLIJ_SOCKET_DIR TDNEXT_STATE_DIR TDNEXT_CHROME_FILE XDG_CONFIG_HOME XDG_DATA_HOME XDG_CACHE_HOME
socket_dir="$XDG_RUNTIME_DIR/tdnext/zellij"
tmux_socket="$work/tmux"
old_dist="${2:-$work/tdnext}"
dest="$work/install"
other_dest="$work/other"
contract="$socket_dir/contract_version_1"
server_pids=()
activator_pid=""

cleanup() {
  local result=$? pid
  if [[ -n "$activator_pid" ]]; then
    touch "$work/resume"
    kill -TERM "$activator_pid" 2>/dev/null || true
    wait "$activator_pid" || true
  fi
  if [[ -x "$old_dist/tdnext-core" ]]; then
    ZELLIJ_SOCKET_DIR="$socket_dir" "$old_dist/tdnext-core" kill-all-sessions --yes >/dev/null 2>&1 || true
  fi
  tmux -S "$tmux_socket" kill-server 2>/dev/null || true
  for pid in ${server_pids[@]+"${server_pids[@]}"}; do
    if server_running "$pid"; then kill -KILL "$pid" 2>/dev/null || true; fi
  done
  rm -rf -- "$work"
  return "$result"
}
trap cleanup EXIT
mkdir -m 700 "$HOME" "$XDG_RUNTIME_DIR"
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
for installation in "$dest" "$other_dest"; do
  bash "$assets/install-verified-dist.sh" --archive "$work/previous.tar.gz" --dest "$installation" \
    --digest-file "$work/previous.tar.gz.sha256" >/dev/null
done
old="$(cd "$dest/current" && pwd -P)"

listing() {
  { ZELLIJ_SOCKET_DIR="$socket_dir" "$old_dist/tdnext-core" list-sessions --short 2>/dev/null ||
    [[ $? = 1 ]]; } | sort
}

server_pid() {
  local socket="$contract/$1" entry
  if [[ "$(uname -s)" = Darwin ]]; then
    /bin/ps -axww -o pid=,args= |
      awk -v socket="$socket" '$2 ~ /\/tdnext-core$/ && $3 == "--server" && $4 == socket && NF == 4 {print $1}'
  else
    for entry in /proc/[0-9]*/cmdline; do
      if grep -zFxq -- "$socket" "$entry" 2>/dev/null && grep -zFxq -- --server "$entry" 2>/dev/null; then
        entry="${entry%/cmdline}"
        printf '%s\n' "${entry##*/}"
      fi
    done
  fi
}

server_running() {
  if [[ "$(uname -s)" = Darwin ]]; then
    local args
    args="$(/bin/ps -ww -p "$1" -o args=)" && [[ "$args" = */tdnext-core" --server $contract/"* ]]
  else
    grep -zFxq -- --server "/proc/$1/cmdline" 2>/dev/null
  fi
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

start_desktop() {
  local name="$1" release="$2" before
  before="$(listing)"
  start "$name" "$release/plugins/desktop/tdnext-desktop" --core "$release/tdnext-core" "$HOME"
  wait_for desktop_ready "$name"
  session="$(comm -13 <(printf '%s\n' "$before") <(listing))"
  record_server
}

record_server() {
  pid="$(server_pid "$session")"
  if [[ -z "$pid" || "$pid" = *[!0-9]* ]]; then
    echo "Expected exactly one server process for session $session, found: $pid" >&2
    return 1
  fi
  server_pids+=("$pid")
}

client_detached() {
  ! tmux -S "$tmux_socket" has-session -t "=$1" 2>/dev/null
}
detach() {
  tmux -S "$tmux_socket" send-keys -t "$1" C-o d
  wait_for client_detached "$1"
}

# A previous install may have pruned the executable while the desktop was open.
deleted="$dest/releases/$(printf '%064d' 0)"
cp -R "$old_dist" "$deleted"
start_desktop deleted "$deleted"
pruned="$session" pruned_pid="$pid"
detach deleted
rm -rf -- "$deleted"

start_desktop detached "$old"
detached="$session" detached_pid="$pid"
detach detached

start_desktop attached "$old"
attached="$session"

start_desktop watch_target "$old"
watched="$session"
start watcher env ZELLIJ_SOCKET_DIR="$socket_dir" "$old/tdnext-core" watch "$watched"
tmux -S "$tmux_socket" send-keys -t watch_target 'echo connected-watcher' Enter
watcher_ready() {
  tmux -S "$tmux_socket" capture-pane -t watcher -p | grep 'connected-watcher' >/dev/null
}
wait_for watcher_ready
detach watch_target
wait_for watcher_ready

start_desktop other_install "$other_dest/current"
other="$session"
detach other_install
start_desktop standalone "$old_dist"
standalone="$session"
detach standalone

# Same installed core and socket directory, but started as ordinary Zellij.
printf 'layout { pane; }\n' >"$HOME/personal.kdl"
before="$(listing)"
start unrelated env ZELLIJ_SOCKET_DIR="$socket_dir" \
  "$old/tdnext-core" --new-session-with-layout "$HOME/personal.kdl"
unrelated_ready() { [[ "$(listing)" != "$before" ]]; }
wait_for unrelated_ready
session="$(comm -13 <(printf '%s\n' "$before") <(listing))"
record_server
unrelated="$session"
detach unrelated

echo "Before update: detached=$detached; pruned=$pruned; attached=$attached; watcher-only=$watched; other install=$other; dev=$standalone; unrelated=$unrelated"
remaining="$(printf '%s\n' "$attached" "$watched" "$other" "$standalone" "$unrelated" | sort)"
test "$(listing)" = "$(printf '%s\n' "$remaining" "$detached" "$pruned" | sort)"
state="$HOME/.local/share/tdnext"
"$old/tdnext" add desktop files >/dev/null
cp "$state/plugins.json" "$work/plugins.json"
env PATH=/usr/bin:/bin:/usr/sbin:/sbin bash "$assets/install.sh" --base-url "file://$assets" --dest "$dest" \
  --bin-dir "$work/bin" | tee "$work/install.log"
test "$(readlink "$dest/current")" = "releases/$(cut -d ' ' -f 1 "$archive.sha256")"
test ! "$dest/current" -ef "$old"
cmp "$state/plugins.json" "$work/plugins.json"
after="$(listing)"
echo "After update: surviving sessions=$(echo "$after" | paste -sd , -)"
lost=0
for role in attached watched other standalone unrelated; do
  if ! grep -Fxq "${!role}" <<<"$after"; then
    echo "Expected $role session ${!role} to survive cleanup" >&2
    lost=1
  fi
done
test "$lost" = 0
test "$after" = "$remaining" ||
  { echo "Expected both detached desktops from this install to be cleaned" >&2; exit 1; }
server_ended() { ! server_running "$1"; }
wait_for server_ended "$detached_pid"
wait_for server_ended "$pruned_pid"
test ! -e "$contract/$detached"
test ! -e "$contract/$pruned"
desktop_ready attached
watcher_ready
grep -Fxq 'install-verified-dist: cleaned 2 detached tdnext desktop session(s).' "$work/install.log" ||
  { echo "Expected the installer to report two cleanups" >&2; exit 1; }
grep -Fxq '  tdnext add desktop files settings' "$work/install.log" ||
  { echo "Expected the installer to explain how to enable Settings" >&2; exit 1; }

# Interrupt the activator while the socket is actually off its public path.
start_desktop interrupted "$old"
interrupted="$session" interrupted_pid="$pid"
detach interrupted
mkdir "$work/tools"
cat >"$work/tools/mv" <<'EOF'
#!/bin/bash
if [[ "$2" = "$TEST_SOCKET" && "${TEST_MOVE_FAILURE:-}" = 1 ]]; then exit 1; fi
/bin/mv "$@" || exit
if [[ "$2" = "$TEST_SOCKET" ]]; then
  touch "$TMPDIR/parked"
  while [[ ! -e "$TMPDIR/resume" ]]; do sleep 0.05; done
fi
EOF
chmod +x "$work/tools/mv"

park_during_activation() {
  rm -f "$work/parked" "$work/resume"
  PATH="$work/tools:/usr/bin:/bin:/usr/sbin:/sbin" TEST_SOCKET="$contract/$1" \
    bash "$assets/install-verified-dist.sh" --archive "$archive" --dest "$dest" \
      --digest-file "$archive.sha256" >"$work/interrupted.log" 2>&1 &
  activator_pid=$!
  wait_for test -e "$work/parked"
  test ! -e "$contract/$1"
}

for signal in INT TERM; do
  # Job control prevents an asynchronous bash from inheriting SIGINT ignored.
  set -m
  park_during_activation "$interrupted"
  kill -s "$signal" "$activator_pid"
  touch "$work/resume"
  status=0
  wait "$activator_pid" || status=$?
  activator_pid=""
  set +m
  if [[ "$signal" = INT ]]; then test "$status" = 130; else test "$status" = 143; fi
  test -S "$contract/$interrupted" && server_running "$interrupted_pid" ||
    { echo "Expected $signal to restore the parked socket and preserve its server" >&2; exit 1; }
  echo "After $signal: socket restored and detached server still running"
done

PATH="$work/tools:/usr/bin:/bin:/usr/sbin:/sbin" TEST_SOCKET="$contract/$interrupted" TEST_MOVE_FAILURE=1 \
  bash "$assets/install.sh" --base-url "file://$assets" --dest "$dest" \
    --bin-dir "$work/bin" >"$work/move-failure.log" 2>&1 ||
  { cat "$work/move-failure.log" >&2; echo "A failed socket move must not fail the install" >&2; exit 1; }
test -S "$contract/$interrupted" && server_running "$interrupted_pid"
echo "After a failed socket move: install succeeded and detached server still running"

# Move the executable out of this install after discovery to exercise the
# identity check before signaling, without guessing when a PID will be reused.
active="$(cd "$dest/current" && pwd -P)"
start_desktop changed "$active"
changed="$session" changed_pid="$pid"
detach changed
park_during_activation "$changed"
mv -- "$active/tdnext-core" "$work/tdnext-core"
touch "$work/resume"
wait "$activator_pid"
activator_pid=""
mv -- "$work/tdnext-core" "$active/tdnext-core"
test -S "$contract/$changed" && server_running "$changed_pid" ||
  { echo "Expected the server whose executable moved to survive cleanup" >&2; exit 1; }
echo "After a change of executable path: socket restored and server still running"
cmp "$state/plugins.json" "$work/plugins.json"
