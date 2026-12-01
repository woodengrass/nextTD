#!/usr/bin/env bash
# Produce the self-contained installer scripts published as separate release assets.
set -euo pipefail

dest="${1:?usage: bash scripts/prepare-installers.sh OUTPUT_DIR}"
scripts="$(cd "$(dirname "$0")" && pwd)"

for name in install.sh install-verified-dist.sh; do
  awk '
    FNR == NR { helper = helper $0 ORS; next }
    $0 == "    source \"$(dirname \"$0\")/install-linux-destination.sh\"" {
      printf "%s", helper
      inlined++
      next
    }
    { print }
    END { if (inlined != 1) exit 1 }
  ' "$scripts/install-linux-destination.sh" "$scripts/$name" >"$dest/$name" \
    || { echo "prepare-installers: expected one shared destination guard in $name" >&2; exit 1; }
  chmod 0755 "$dest/$name"
done
