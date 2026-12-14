#!/usr/bin/env bash
# The newest version's lines of the app's changelog, without the version line, each line's mark
# (+ new, ~ changed, ! fixed, # security) turned into the coloured circle the app reads as well:
# the release notes on GitHub and the update prompt's text.
#
# With a language code (en, es, uk) the lines come from that language's changelog, if it has one.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
FILE="$ROOT/android/app/src/androidMain/assets/changelog.txt"
if [ -n "${1:-}" ] && [ -f "$ROOT/android/app/src/androidMain/assets/changelog_$1.txt" ]; then
  FILE="$ROOT/android/app/src/androidMain/assets/changelog_$1.txt"
fi
awk 'NR == 1 { next } /^$/ { exit } { print }' "$FILE" \
  | sed -E 's/^\+ /🟢 /; s/^~ /🔵 /; s/^! /🟠 /; s/^# /🟣 /'
