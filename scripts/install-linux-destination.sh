# Shared by the downloader and activator; inlined into the release assets.

# Match native-manager/src/state_dir.rs for the executable being installed.
linux_state_dir() {
  local dest="$1" dir checkout marker home="${HOME-/root}"
  if [[ "${TDNEXT_STATE_DIR+x}" ]]; then
    dir="${TDNEXT_STATE_DIR:-.}"
    case "$dir" in
      "~") dir="$home" ;;
      "~/"*)
        dir="${dir:2}"
        while [[ "$dir" = /* ]]; do dir="${dir:1}"; done
        dir="${home:+$home/}$dir"
        ;;
    esac
    realpath -m -- "${dir:-.}"
    return
  fi
  checkout="$(realpath -m -- "$dest/releases")"
  while :; do
    marker="${checkout%/}/pyproject.toml"
    if [[ -f "$marker" && -d "${checkout%/}/src/tdnext" ]]; then
      if grep -Fq 'terminal-desktop-next' "$marker"; then
        realpath -m -- "${checkout%/}/state"
        return
      elif (($? != 1)); then
        fail "cannot read $marker"
      fi
    fi
    [[ "$checkout" = / ]] && break
    checkout="${checkout%/*}"
    checkout="${checkout:-/}"
  done
  if [[ "${XDG_DATA_HOME:-}" = /* ]]; then
    dir="$XDG_DATA_HOME/tdnext"
  else
    dir="${home:+$home/}.local/share/tdnext"
  fi
  realpath -m -- "$dir"
}

check_linux_destination() {
  local state dest bin releases
  command -v realpath >/dev/null 2>&1 || fail "required tool 'realpath' not found on PATH"
  state="$(linux_state_dir "$1")"
  dest="$(realpath -m -- "$1")"
  if [[ "${dest%/}/" = "${state%/}/"* || "${state%/}/" = "${dest%/}/"* ]]; then
    fail "--dest $dest overlaps the settings directory $state; choose another --dest"
  fi
  if (($# == 2)); then
    bin="$(realpath -m -- "$2")"
    releases="$(realpath -m -- "$1/releases")"
    if [[ "${bin%/}/" = "${releases%/}/"* ]]; then
      fail "--bin-dir $2 is inside $1/releases; choose another --bin-dir"
    fi
  fi
}
