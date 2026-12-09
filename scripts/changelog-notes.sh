#!/usr/bin/env bash
# The newest version's lines of the app's changelog, without the version line, each line's mark
# (+ new, ~ changed, ! fixed, # security) turned into the coloured circle the app reads as well:
# the release notes on GitHub and the update prompt's text.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
awk 'NR == 1 { next } /^$/ { exit } { print }' "$ROOT/android/app/src/androidMain/assets/changelog.txt" \
  | sed -E 's/^\+ /🟢 /; s/^~ /🔵 /; s/^! /🟠 /; s/^# /🟣 /'
