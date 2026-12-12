#!/usr/bin/env bash
# Prepare third_party/MoonTerminal: the pinned MoonTerminal tag with this repository's patches
# applied. rust/Cargo.toml builds moon-core from there. Safe to run again: it starts clean.
set -euo pipefail

TAG="v0.70.4"
# The commit the tag named when it was taken. A tag can be moved to other code upstream; the
# fetch then refuses it rather than build that code into a signed release.
COMMIT="6284541fb3e4342cbbc2bfbf09f4fd51e919b034"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DEST="$ROOT/third_party/MoonTerminal"

rm -rf "$DEST"
mkdir -p "$ROOT/third_party"
git clone --quiet --depth 1 --branch "$TAG" https://github.com/Moonbot-Tech/MoonTerminal.git "$DEST"
got=$(git -C "$DEST" rev-parse HEAD)
if [ "$got" != "$COMMIT" ]; then
  echo "MoonTerminal $TAG is commit $got now, not $COMMIT as pinned: refusing it." >&2
  exit 1
fi
for patch in "$ROOT"/patches/*.patch; do
  echo "applying $(basename "$patch")"
  git -C "$DEST" apply --whitespace=nowarn "$patch"
done

# MoonTerminal names MoonProto by its repository alone: the version it builds with is the one its
# own Cargo.lock records. rust/Cargo.lock must record the same, or moon-core does not compile.
# SYNC_LOCK=1 moves rust/Cargo.lock to it (the update workflow does); otherwise a mismatch stops here.
moonproto_rev() {
  awk '/^name = "moonproto"$/ { found = 1 } found && /^source = / { print; exit }' "$1" \
    | sed -E 's/.*#([0-9a-f]+)".*/\1/'
}
want=$(moonproto_rev "$DEST/Cargo.lock")
have=$(moonproto_rev "$ROOT/rust/Cargo.lock")
if [ -n "$want" ] && [ "$want" != "$have" ]; then
  if [ "${SYNC_LOCK:-}" = 1 ]; then
    (cd "$ROOT/rust" && cargo update -p moonproto --precise "$want")
    echo "rust/Cargo.lock: moonproto $have -> $want"
  else
    echo "rust/Cargo.lock pins moonproto $have, MoonTerminal $TAG builds with $want." >&2
    echo "Run: SYNC_LOCK=1 bash scripts/fetch-moon-core.sh" >&2
    exit 1
  fi
fi
echo "moon-core $TAG ready at $DEST (moonproto ${want:-?})"
