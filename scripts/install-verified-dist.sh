#!/usr/bin/env bash
# Activate exactly the distribution archive that passed verification.
#
# Operator-local use only (local machine or VM staging target). This script
# unpacks ONE verified tarball under DEST/releases/ and flips the
# DEST/current symlink to it with a same-filesystem atomic rename. After the
# switch it keeps the active release and the previous one for rollback,
# pruning older releases. It ends detached tdnext desktop sessions after
# activation. It never touches user settings (TDNEXT_STATE_DIR and friends)
# and performs no network or publish writes.
#
# Trust boundary (exactly ONE trust option is enforced):
#   For untrusted archives use --digest-file only. --verify executes the
#   archive programs locally as the operator and requires a trusted source.
#   TRUSTED, option --verify: the shared gate `make verify-dist
#     ARCHIVE=<private immutable copy>` (scripts/verify-dist.py: frozen lock,
#     exact tar layout, probes, functional smoke, archive golden scenes) runs
#     on the exact copied bytes. Exit 0 is required, AND the sha256 digest
#     the verifier prints must equal the digest of the copied bytes; only
#     that verified copy is unpacked.
#   TRUSTED, option --digest-file PATH: a digest produced by a passed
#     verification run (e.g. the CI digest written after the passed run) and
#     carried by the operator over a separate channel. It is never auto-read
#     from the package directory or the archive itself.
#   Without a passing verification or a matching trusted digest, this script
#   exits nonzero and leaves `current` untouched (fail closed).
#
# The freshly extracted private tree is authoritative: the expected layout
# (single top-level tdnext/ with the manager, core, plugin packages and
# the license, all regular files) is checked on the extracted candidate, and
# an existing release directory is reused only after every file's contents
# and modes byte-match the candidate. A tampered release is refused, never
# activated.
#
# Runtime: digest mode uses GNU tools on Linux and stock tools on macOS
# (no Python). --verify additionally needs the verification
# workstation: this repo checkout with its Python/venv toolchain, because it
# runs the real verifier.
set -euo pipefail

PROG="install-verified-dist"
EXPECTED_TOP="tdnext"
BINARIES="tdnext tdnext-core plugins/desktop/tdnext-desktop plugins/files/tdnext-files plugins/settings/tdnext-settings plugins/shell/shell-provider plugins/opencode/opencode-provider"
DIRECTORIES="plugins plugins/desktop plugins/files plugins/settings plugins/shell plugins/icons plugins/monitor plugins/opencode"
EXPECTED_MEMBERS="$BINARIES LICENSE.zellij-0.45.1 plugins/desktop/plugin.toml plugins/files/plugin.toml plugins/settings/plugin.toml plugins/shell/plugin.toml plugins/icons/plugin.toml plugins/monitor/plugin.toml plugins/opencode/plugin.toml"
MEMBER_COUNT=$(wc -w <<<"$EXPECTED_MEMBERS $DIRECTORIES")
OS="$(uname -s)"

fail() {
  echo "$PROG: error: $1" >&2
  exit 1
}

usage() {
  cat <<'EOF'
usage: bash scripts/install-verified-dist.sh --archive <tar.gz> --dest <dir>
       (--digest-file <archive.sha256> | --verify) [--dry-run]

  --archive PATH       candidate distribution tarball
  --dest DIR           activation root; created when absent. Holds
                       releases/<full-sha256>/ trees and the `current` symlink.
                       Keeps the active and immediately previous releases.
  --digest-file PATH   trusted digest in `sha256sum` output format, obtained
                       over a separate operator-side channel (never from the
                       package dir). Exactly one of --digest-file/--verify.
  --verify             trusted sources only: run archive programs as this
                       operator via the real verifier (`make verify-dist
                       ARCHIVE=<private immutable copy>`) on the exact bytes
                       being installed first; exit 0 plus a matching printed
                       digest is required. Needs the verification workstation
                       (repo checkout + Python/venv toolchain).
  --dry-run            validate everything and print the deterministic plan
                       without creating or pruning releases or switching `current`.
  -h, --help           print this help and exit.

After activation, detached tdnext desktops are ended and counted. If pruning
or session cleanup fails, the new release stays active.
EOF
}

ARCHIVE=""
DEST=""
DIGEST_FILE=""
VERIFY=0
DRY_RUN=0

while (($# > 0)); do
  case "$1" in
    --archive) ARCHIVE="${2:-}"; shift 2 ;;
    --dest) DEST="${2:-}"; shift 2 ;;
    --digest-file) DIGEST_FILE="${2:-}"; shift 2 ;;
    --verify) VERIFY=1; shift ;;
    --dry-run) DRY_RUN=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) fail "unknown argument: $1 (see --help)" ;;
  esac
done

test -n "$ARCHIVE" || fail "missing --archive (see --help)"
test -n "$DEST" || fail "missing --dest (see --help)"
test -f "$ARCHIVE" || fail "archive not found: $ARCHIVE"
if ((VERIFY == 1)) && [[ -n "$DIGEST_FILE" ]]; then
  fail "single trust option: pass exactly one of --verify or --digest-file"
fi
if ((VERIFY == 0)) && [[ -z "$DIGEST_FILE" ]]; then
  fail "fail closed: no trusted digest; pass exactly one of --verify or --digest-file"
fi
if [[ -n "$DIGEST_FILE" ]]; then
  test -f "$DIGEST_FILE" || fail "digest file not found: $DIGEST_FILE"
fi

check_darwin_destination() {
  /usr/bin/perl -MCwd=getcwd -MErrno=ENOENT,ENOTDIR -MFile::Basename=dirname -e '
    sub resolve {
        my ($path) = @_;
        if ($path !~ m{^/}) {
            my $cwd = getcwd() // die "cannot resolve the working directory: $!\n";
            $path = "$cwd/$path";
        }
        my @remaining = split m{/+}, $path;
        my @resolved;
        my $links = 0;
        while (@remaining) {
            my $part = shift @remaining;
            next if $part eq "" || $part eq ".";
            if ($part eq "..") {
                pop @resolved;
                next;
            }
            my $candidate = "/" . join("/", @resolved, $part);
            my @entry = lstat $candidate;
            die "lstat $candidate: $!\n" if !@entry && $! != ENOENT && $! != ENOTDIR;
            if (@entry && -l _) {
                die "too many symlinks resolving $path\n" if ++$links > 40;
                my $target = readlink $candidate // die "readlink $candidate: $!\n";
                @resolved = () if $target =~ m{^/};
                unshift @remaining, split m{/+}, $target;
            } else {
                push @resolved, $part;
            }
        }

        my @suffix;
        my $ancestor = "/" . join("/", @resolved);
        until (-d $ancestor) {
            unshift @suffix, pop @resolved;
            $ancestor = "/" . join("/", @resolved);
        }
        return [$ancestor, \@suffix];
    }

    # Match native-manager/src/state_dir.rs for the executable being installed.
    sub state_dir {
        my ($dest) = @_;
        my $home = $ENV{HOME} // "/root";
        my $home_prefix = length($home) ? "$home/" : "";
        if (exists $ENV{TDNEXT_STATE_DIR}) {
            my $state = $ENV{TDNEXT_STATE_DIR};
            return $home if $state eq "~";
            $state =~ s{^~/+}{$home_prefix};
            return $state;  # An empty or relative path resolves from cwd.
        }
        my $dir = resolve("$dest/releases")->[0];
        while (1) {
            my $marker = "$dir/pyproject.toml";
            if (-f $marker && -d "$dir/src/tdnext") {
                open my $file, "<", $marker or die "open $marker: $!\n";
                local $/;
                my $contents = <$file>;
                return "$dir/state" if defined($contents) && index($contents, "terminal-desktop-next") >= 0;
            }
            last if $dir eq "/";
            $dir = dirname($dir);
        }
        my $xdg = $ENV{XDG_DATA_HOME} // "";
        return "$xdg/tdnext" if $xdg =~ m{^/};
        return "${home_prefix}.local/share/tdnext";
    }

    sub identity {
        my ($path) = @_;
        my @entry = stat $path or die "stat $path: $!\n";
        return "$entry[0]:$entry[1]";
    }

    sub may_contain {
        my ($base, $path) = @_;
        my $base_id = identity($base->[0]);
        my $ancestor = $path->[0];
        my ($prefix, $suffix) = ($base->[1], $path->[1]);
        if (identity($ancestor) eq $base_id) {
            return 0 if @$prefix > @$suffix;
            # For missing entries only a distinct portable ASCII component
            # proves disjointness. APFS Unicode lookup can differ from Perl
            # case folding or normalization, even on case-sensitive volumes.
            for my $i (0 .. $#$prefix) {
                my ($left, $right) = ($prefix->[$i], $suffix->[$i]);
                next unless $left =~ /\A[A-Za-z0-9._-]*[A-Za-z0-9_-]\z/
                         && $right =~ /\A[A-Za-z0-9._-]*[A-Za-z0-9_-]\z/;
                $left =~ tr/A-Z/a-z/;
                $right =~ tr/A-Z/a-z/;
                return 0 if $left ne $right;
            }
            return 1;
        }
        return 0 if @$prefix;
        while ($ancestor ne "/") {
            $ancestor = dirname($ancestor);
            return 1 if identity($ancestor) eq $base_id;
        }
        return 0;
    }

    my ($dest, $bin) = @ARGV;
    my $state = state_dir($dest);
    my ($dest_path, $state_path) = map { resolve($_) } ($dest, $state);
    $state = getcwd() unless length($state);
    die "--dest $dest potentially overlaps the settings directory $state; choose another --dest\n"
        if may_contain($dest_path, $state_path) || may_contain($state_path, $dest_path);
    die "--bin-dir $bin is potentially inside $dest/releases; choose another --bin-dir\n"
        if may_contain(resolve("$dest/releases"), resolve($bin));
  ' -- "$DEST" "$BIN_DIR"
}

check_destination() {
  if [[ "$OS" = Darwin ]]; then
    check_darwin_destination || fail "installation destination rejected"
  else
    source "$(dirname "$0")/install-linux-destination.sh"
    check_linux_destination "$DEST" "$BIN_DIR"
  fi
}

BIN_DIR="${TDNEXT_INSTALL_BIN_DIR:-${HOME:-/root}/.local/bin}"
check_destination

ROOT="$(cd "$(dirname "$0")/.." && pwd)"

WORK=""
LINK_TMP=""
PARKED_DIR=""
SESSION_SOCKET=""
cleanup() {
  if [[ -n "$PARKED_DIR" ]]; then restore_session_socket || warn_session_cleanup; fi
  if [[ -n "$LINK_TMP" && -L "$LINK_TMP" ]]; then rm -f -- "$LINK_TMP"; fi
  if [[ -n "$WORK" && -d "$WORK" ]]; then rm -rf -- "$WORK"; fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

[[ ! -L "$DEST/releases" ]] || fail "releases must be a real directory"
if ((DRY_RUN)); then
  WORK="$(mktemp -d "${TMPDIR:-/tmp}/tdnext-install.XXXXXX")"
else
  mkdir -p -- "$DEST/releases"
  WORK="$(mktemp -d -- "$DEST/releases/.stage.XXXXXX")"
  WORK="$(cd -- "$WORK" && pwd -P)"
fi

# Always install from a private immutable copy, so the hashed bytes and the
# unpacked bytes are provably the same even if the source path changes.
COPY="$WORK/archive.tar.gz"
cp -- "$ARCHIVE" "$COPY"
chmod 444 "$COPY"

if [[ "$OS" = Darwin ]]; then
  ACTUAL="$(shasum -a 256 < "$COPY")"
else
  ACTUAL="$(sha256sum < "$COPY")"
fi
ACTUAL="${ACTUAL%% *}"

read_digest() {
  local file="$1" record hex basename
  if IFS= read -r -d '' record < "$file"; then fail "NUL in digest file"; fi
  record="${record%$'\n'}"
  [[ "$record" != *$'\n'* ]] || fail "expected one digest record"
  hex="${record:0:64}"
  [[ "$hex" =~ ^[0-9a-fA-F]{64}$ ]] || fail "expected a sha256 hex digest"
  if [[ "$record" != "$hex" ]]; then
    basename="${record#"$hex  "}"
    [[ "$basename" != "$record" && -n "$basename" && "$basename" != */* ]] \
      || fail "expected <digest> or <digest>  <basename>"
    if (($# == 2)) && [[ "$basename" != "$2" ]]; then
      fail "digest record basename '$basename' does not match archive basename '$2'"
    fi
  fi
  printf '%s\n' "$hex" | tr 'A-F' 'a-f'
}

if ((VERIFY == 1)); then
  VERIFY_LOG="$WORK/verify.log"
  if ! TDNEXT_VERIFIED_DIGEST_OUT="$WORK/verified.sha256" make -C "$ROOT" verify-dist "ARCHIVE=$COPY" >"$VERIFY_LOG" 2>&1; then
    echo "$PROG: verification failed; leaving current untouched." >&2
    tail -n 20 -- "$VERIFY_LOG" >&2 || true
    exit 1
  fi
  # Bind the verifier's success to these exact bytes: its recorded digest must
  # equal the digest of the copy it ran on.
  read -r REPORTED < "$WORK/verified.sha256"
  test -n "$REPORTED" || fail "verifier printed no sha256 digest; no activation"
  test "$REPORTED" = "$ACTUAL" \
    || fail "verifier digest $REPORTED != copied bytes $ACTUAL; no activation"
  EXPECTED="$ACTUAL"
  echo "$PROG: verifier passed on the exact bytes being installed (sha256 $ACTUAL)."
else
  EXPECTED="$(read_digest "$DIGEST_FILE" "${ARCHIVE##*/}")"
  test "$ACTUAL" = "$EXPECTED" \
    || fail "digest mismatch: archive sha256 $ACTUAL != trusted $EXPECTED; no activation"
fi

# Keep absolute names intact and escape embedded newlines. Compare
# the complete sorted listing (including types and duplicates) before extract.
export LC_ALL=C
if [[ "$OS" = Darwin ]]; then
  /usr/bin/tar -P --numeric-owner -tvzf "$COPY" |
    awk '{type=substr($0,1,1); if (!sub(/^[^ ]+ +[0-9]+ +[0-9]+ +[0-9]+ +[0-9]+ +[^ ]+ +[0-9]+ +[^ ]+ /,"")) exit 1;
          print type, $0}' | sort >"$WORK/members.txt"
else
  tar --absolute-names --numeric-owner --quoting-style=escape -tvzf "$COPY" |
    awk '{type=substr($0,1,1); if (!sub(/^[^ ]+ +[0-9]+\/[0-9]+ +[0-9]+ [^ ]+ [^ ]+ /,"")) exit 1;
          print type, $0}' | sort >"$WORK/members.txt"
fi
{
  echo "d $EXPECTED_TOP/"
  for name in $DIRECTORIES; do echo "d $EXPECTED_TOP/$name/"; done
  for name in $EXPECTED_MEMBERS; do echo "- $EXPECTED_TOP/$name"; done
} | sort | cmp -s - "$WORK/members.txt" || fail "unexpected archive layout"
mkdir "$WORK/stage"
(umask 022; COPYFILE_DISABLE=1 tar --no-same-owner --no-same-permissions -xzf "$COPY" -C "$WORK/stage")

if [[ "$(find "$WORK/stage" -mindepth 1 -maxdepth 1)" != "$WORK/stage/$EXPECTED_TOP" ]]; then
  fail "archive must contain exactly one top-level $EXPECTED_TOP/ directory; no activation"
fi
CANDIDATE="$WORK/stage/$EXPECTED_TOP"
test -d "$CANDIDATE" && ! test -L "$CANDIDATE" \
  || fail "top-level $EXPECTED_TOP/ is not a real directory; no activation"

check_exact_layout() {
  local root="$1" name count
  count="$(find "$root" -mindepth 1 -exec printf . \; | wc -c)"
  test "$count" -eq "$MEMBER_COUNT" || { echo "expected exactly $MEMBER_COUNT members, found $count"; return 1; }
  for name in $EXPECTED_MEMBERS; do
    test -f "$root/$name" && ! test -L "$root/$name" \
      || { echo "member $name is missing or not a regular file"; return 1; }
  done
  for name in $BINARIES; do
    test -x "$root/$name" || { echo "member $name is not executable"; return 1; }
  done
  test -s "$root/LICENSE.zellij-0.45.1" || { echo "license is empty"; return 1; }
  return 0
}

# An existing release is reused only when every file byte-matches the freshly
# validated candidate (contents and modes); anything else is refused.
compare_release() {
  local old="$1" new="$2" name om nm
  [[ -d "$old" && ! -L "$old" ]] || { echo "not a real release directory"; return 1; }
  [[ "$(find "$old" -mindepth 1 -exec printf . \; | wc -c)" -eq $((MEMBER_COUNT + 1)) ]] \
    || { echo "existing release has wrong number of members"; return 1; }
  [[ -f "$old/digest.sha256" && ! -L "$old/digest.sha256" ]] \
    || { echo "existing digest.sha256 is not a regular file"; return 1; }
  [[ "$(read_digest "$old/digest.sha256")" = "$ACTUAL" ]] \
    || { echo "existing release digest mismatch"; return 1; }
  for name in $EXPECTED_MEMBERS; do
    test -f "$old/$name" && ! test -L "$old/$name" \
      || { echo "existing member $name is missing or not a regular file"; return 1; }
    if [[ "$OS" = Darwin ]]; then
      om="$(stat -f %Lp "$old/$name")"; nm="$(stat -f %Lp "$new/$name")"
    else
      om="$(stat -c %a -- "$old/$name")"; nm="$(stat -c %a -- "$new/$name")"
    fi
    test "$om" = "$nm" || { echo "mode mismatch on $name ($om != $nm)"; return 1; }
    cmp -s -- "$old/$name" "$new/$name" \
      || { echo "content mismatch on $name"; return 1; }
  done
  return 0
}

LAYOUT_ERR=""
LAYOUT_ERR="$(check_exact_layout "$CANDIDATE" 2>&1)" \
  || fail "package layout rejected ($LAYOUT_ERR); no activation"
for name in $BINARIES; do chmod 0755 "$CANDIDATE/$name"; done
chmod 0644 "$CANDIDATE/LICENSE.zellij-0.45.1"

RELEASE="$DEST/releases/$ACTUAL"
printf '%s  %s\n' "$ACTUAL" "${ARCHIVE##*/}" >"$CANDIDATE/digest.sha256"

if ((!DRY_RUN)); then
  # Stage independently, then serialize the entire commit/switch/prune sequence.
  # Lock the directory itself so there is no stale lock file to clean up.
  exec 9<"$DEST/releases" || fail "cannot open $DEST/releases for locking"
  if [[ "$OS" = Darwin ]]; then
    /usr/bin/perl -MFcntl=LOCK_EX -e 'open my $dir, "<&=9" or die "open lock: $!\n"; flock($dir, LOCK_EX) or die "flock: $!\n"'
  else
    flock -x 9
  fi || fail "cannot lock $DEST/releases"
fi

OLD="absent"
if [[ -L "$DEST/current" ]]; then
  OLD="$(readlink -- "$DEST/current")"
elif [[ -e "$DEST/current" ]]; then
  fail "DEST/current exists and is not a symlink; refusing to clobber: $DEST/current"
fi

if ((!DRY_RUN)) && [[ ! -e "$RELEASE" && ! -L "$RELEASE" ]]; then
  # Commit without clobbering or nesting if the target already exists.
  if [[ "$OS" = Darwin ]]; then
    # rename cannot replace a nonempty release directory.
    /usr/bin/perl -e 'exit !rename($ARGV[0], $ARGV[1])' -- "$CANDIDATE" "$RELEASE"
  else
    mv -nT -- "$CANDIDATE" "$RELEASE"
  fi || [[ -e "$RELEASE" || -L "$RELEASE" ]] \
    || fail "cannot commit release $RELEASE"
fi
if [[ -d "$CANDIDATE" && ( -e "$RELEASE" || -L "$RELEASE" ) ]]; then
  REUSE_ERR=""
  REUSE_ERR="$(compare_release "$RELEASE" "$CANDIDATE" 2>&1)" \
    || fail "existing release $RELEASE differs from the verified bytes ($REUSE_ERR); refusing to activate"
  REUSE="reused byte-identical release"
else
  REUSE="new release"
fi

if ((DRY_RUN == 1)); then
  cat <<EOF
$PROG: dry-run plan (no changes made)
archive_sha256=$ACTUAL
expected_sha256=$EXPECTED
layout=ok (tdnext/ with manager, core, plugin packages and license)
release=$RELEASE ($REUSE)
current: $OLD -> releases/$ACTUAL
dry-run: no switch or pruning performed
EOF
  exit 0
fi

OBSOLETE=()
for entry in "$DEST/releases/"*; do
  digest="${entry##*/}"
  # Only real digest-named directories are releases; .stage.* may be in use.
  [[ "$digest" =~ ^[0-9a-f]{64}$ && "$digest" != "$ACTUAL" && ! -L "$entry" && -d "$entry" ]] || continue
  [[ "$entry" -ef "$DEST/current" ]] || OBSOLETE+=("$digest")
done

LINK_TMP="$DEST/.current.new.$$"
ln -s "releases/$ACTUAL" "$LINK_TMP"
# Same directory, so rename(2) is atomic: readers see the old or the new
# release, never a half switch.
if [[ "$OS" = Darwin ]]; then
  /usr/bin/perl -e 'rename($ARGV[0], $ARGV[1]) or die "rename: $!\n"' -- "$LINK_TMP" "$DEST/current"
else
  mv -T -- "$LINK_TMP" "$DEST/current"
fi
LINK_TMP=""
echo "$PROG: activated: current -> releases/$ACTUAL (sha256 $ACTUAL)."

prune_obsolete() (
  local digest failed=0
  [[ ! -L "$DEST/releases" && -r "$DEST/releases" && "$DEST/releases" -ef "$WORK/.." ]] \
    && cd -- "$WORK/.." || return 1
  for digest in ${OBSOLETE[@]+"${OBSOLETE[@]}"}; do
    [[ ! -L "$digest" && -d "$digest" ]] || continue
    rm -rf -- "$digest" || failed=1
  done
  return "$failed"
)

if prune_obsolete; then
  echo "$PROG: kept the active release and its immediately previous release, if different."
else
  echo "$PROG: warning: the new release is active, but some obsolete releases could not be pruned (exit status 0)." >&2
fi

release_executable() {
  local relative="${1#"$RELEASES/"}"
  [[ "$relative" != "$1" && "$relative" =~ ^[0-9a-f]{64}/tdnext-core$ ]]
}

linux_server_socket() {
  local executable option socket
  IFS= read -r -d '' executable && IFS= read -r -d '' option &&
    IFS= read -r -d '' socket && [[ "$option" = --server && "${executable##*/}" = tdnext-core ]] &&
    ! IFS= read -r -d '' || return 1
  printf '%s\n' "$socket"
}

desktop_identity() {
  local pid="$1" socket="$2" executable start records line device inode owner
  if [[ "$OS" = Darwin ]]; then
    records="$(/bin/ps -ww -p "$pid" -o uid=,lstart=,args=)" || return 1
    read -r owner _ <<<"$records"
    [[ "$owner" = "$UID" && "$records" = *"/tdnext-core --server $socket" ]] || return 1
    start="$records"
    /bin/ps eww -p "$pid" -o args= | grep -E ' TDNEXT_CHROME_FILE=.+/chrome\.json( |$)' >/dev/null || return 1
    records="$(/usr/sbin/lsof -nP -a -p "$pid" -d txt -FDin)" || return 1
    while IFS= read -r line; do
      case "$line" in
        f*) device=""; inode="" ;;
        D*) device="${line#D}" ;;
        i*) inode="${line#i}" ;;
        n*)
          if [[ -n "${device:-}" && -n "${inode:-}" ]] && release_executable "${line#n}"; then
            printf '%s:%s:%s\n' "$start" "$device" "$inode"
            return 0
          fi ;;
      esac
    done <<<"$records"
    return 1
  fi

  local proc="/proc/$pid" stat_line fields
  [[ -O "$proc" && "$(linux_server_socket <"$proc/cmdline")" = "$socket" ]] || return 1
  executable="$(readlink -- "$proc/exe")" || return 1
  release_executable "${executable% (deleted)}" || return 1
  grep -zEq '^TDNEXT_CHROME_FILE=.+/chrome\.json$' "$proc/environ" || return 1
  IFS= read -r stat_line <"$proc/stat" || return 1
  read -r -a fields <<<"${stat_line##*) }"
  start="${fields[19]}"  # /proc/pid/stat field 22, after pid and comm.
  inode="$(stat -Lc '%d:%i' -- "$proc/exe")" || return 1
  printf '%s:%s\n' "$start" "$inode"
}

only_listener() {
  local pid="$1" socket="$2" records fd target flags type state inode path
  local descriptors="" listener=0
  if [[ "$OS" = Darwin ]]; then
    # Darwin reports the same bound address for the listener and each
    # accepted descriptor, including a read-only watcher.
    records="$(/usr/sbin/lsof -nP -a -p "$pid" -U -Fn)" || return 1
    [[ "$(grep -Fxc -- "n$socket" <<<"$records")" = 1 ]]
    return
  fi

  # Match descriptors owned by this process to the kernel's bound addresses.
  # Other IPC (e.g. unnamed socketpairs) does not count as a client.
  for fd in /proc/"$pid"/fd/*; do
    target="$(readlink -- "$fd")" || return 1
    if [[ "$target" = socket:\[*\] ]]; then descriptors+="$target"$'\n'; fi
  done
  while read -r _ _ _ flags type state inode path; do
    [[ "$path" = "$socket" && "$type" = 0001 && "$descriptors" = *"socket:[$inode]"$'\n'* ]] || continue
    [[ "$flags:$state" = 00010000:01 ]] || return 1
    listener=$((listener + 1))
  done <"/proc/$pid/net/unix" || return 1
  [[ "$listener" = 1 ]]
}

restore_session_socket() {
  if [[ -S "$PARKED_DIR/socket" ]]; then
    # Restore without overwriting a socket that has since rebound the name.
    if [[ ! "$PARKED_DIR/socket" -ef "$SESSION_SOCKET" ]]; then
      if [[ "$OS" = Darwin ]]; then
        /usr/bin/perl -e 'exit !link($ARGV[0], $ARGV[1])' -- "$PARKED_DIR/socket" "$SESSION_SOCKET" || return 1
      else
        ln -T -- "$PARKED_DIR/socket" "$SESSION_SOCKET" || return 1
      fi
    fi
    rm -- "$PARKED_DIR/socket" || return 1
  fi
  rmdir -- "$PARKED_DIR" || return 1
  PARKED_DIR=""
}

clean_desktop() {
  local pid="$1" bound="$2" identity dir mode cwd
  [[ "$bound" = */contract_version_1/* ]] || return 0
  identity="$(desktop_identity "$pid" "$bound")" || return 0
  SESSION_SOCKET="$bound"
  if [[ "$bound" != /* ]]; then
    if [[ "$OS" = Darwin ]]; then
      cwd="$(/usr/sbin/lsof -nP -a -p "$pid" -d cwd -Fn | sed -n 's/^n//p')" || return 0
    else
      cwd="$(readlink -- "/proc/$pid/cwd")" || return 0
    fi
    [[ "$cwd" = /* ]] || return 0
    SESSION_SOCKET="$cwd/$bound"
  fi
  dir="${SESSION_SOCKET%/*}"
  [[ -d "$dir" && ! -L "$dir" && -O "$dir" && -S "$SESSION_SOCKET" && ! -L "$SESSION_SOCKET" && -O "$SESSION_SOCKET" ]] || return 0
  if [[ "$OS" = Darwin ]]; then mode="$(stat -f %Lp -- "$dir")"; else mode="$(stat -c %a -- "$dir")"; fi
  [[ "$mode" =~ ^[0-7]{3,4}$ ]] && (((8#$mode & 077) == 0)) || return 0
  PARKED_DIR="$(mktemp -d "$dir/.cleanup.XXXXXX")" || return 1

  # Stop new path lookups before inspecting accepted connections. An in-flight
  # connect can still race with this check. See scripts/legacy-desktop-attachment-check.adr.md.
  if ! mv -- "$SESSION_SOCKET" "$PARKED_DIR/socket"; then
    restore_session_socket
    return 1
  fi
  if [[ "$(desktop_identity "$pid" "$bound")" = "$identity" ]] &&
     only_listener "$pid" "$bound" && kill -KILL "$pid" 2>/dev/null; then
    CLEANED=$((CLEANED + 1))
    rm -- "$PARKED_DIR/socket" || return 1
  fi
  restore_session_socket
}

clean_detached_desktops() {
  local pid args proc socket processes
  if [[ "$OS" = Darwin ]]; then
    processes="$(/bin/ps -xww -U "$UID" -o pid=,args=)" || return 1
    while read -r pid args; do
      [[ "$args" =~ ^.*/tdnext-core\ --server\ (.+)$ ]] || continue
      clean_desktop "$pid" "${BASH_REMATCH[1]}" || return 1
    done <<<"$processes"
  else
    for proc in /proc/[0-9]*; do
      [[ -O "$proc" ]] || continue
      socket="$(linux_server_socket 2>/dev/null <"$proc/cmdline")" || continue
      clean_desktop "${proc##*/}" "$socket" || return 1
    done
  fi
}

warn_session_cleanup() {
  echo "$PROG: warning: desktop session cleanup could not finish; the release is active." >&2
}

RELEASES="${WORK%/*}"
CLEANED=0
clean_detached_desktops 2>/dev/null || warn_session_cleanup
echo "$PROG: cleaned $CLEANED detached tdnext desktop session(s)."
