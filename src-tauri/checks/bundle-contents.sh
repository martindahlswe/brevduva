#!/bin/bash
# CI: the packages node src-tauri/stage.mjs --bundle built (target/release/bundle, or the folder of the profile
# BREVDUVA_PROFILE names: target/ci/bundle in CI) carry no PostgreSQL and no Node.
# From 1.3 the app needs neither: the core runs inside it on SQLite, and a 0.x data folder is moved by 1.2.x. Lists each
# package's files (macOS: the .app; Linux: the .deb and, with rpm, the .rpm; Windows: the NSIS installer,
# with 7-Zip) and fails on a PostgreSQL program or library, or a Node binary.
#   bash src-tauri/checks/bundle-contents.sh [bundle folder]
set -euo pipefail
# the profile's folder as Cargo names it (checks/build-dir.mjs): dev and test build into debug, bench into release
profile=${BREVDUVA_PROFILE:-release}
case "$profile" in dev|test) profile=debug ;; bench) profile=release ;; esac
bundle=${1:-${CARGO_TARGET_DIR:-target}/$profile/bundle}
# a path part that is PostgreSQL's (its folder, programs or client library) or Node's binary
bad='(^|[/\\])(postgres(ql)?|pg_ctl|initdb|libpq[^/\\]*|node|node\.exe)([/\\]|$)'
found=0 checked=0
look() { # <package> < its file list
  local list hits
  list=$(cat)
  test -n "$list" || { echo "::error::$1: no files listed"; exit 1; }
  checked=$((checked + 1))
  if hits=$(grep -iE "$bad" <<<"$list"); then
    echo "::error::$1 carries PostgreSQL or Node:"; head -20 <<<"$hits"; found=1
  else
    echo "$1: $(wc -l <<<"$list" | tr -d ' ') files, no PostgreSQL, no Node"
  fi
}
# a system's missing package types are skipped; each list comes in by <(...), so look runs in this shell (macOS has bash
# 3.2, without lastpipe) and its counts stay
shopt -s nullglob
for app in "$bundle"/macos/*.app; do look "$app" < <(cd "$app" && find .); done
# the data archive's own names (Tauri's .deb has usr/..., not ./usr/...), not dpkg-deb -c's ls-style columns
for deb in "$bundle"/deb/*.deb; do look "$deb" < <(dpkg-deb --fsys-tarfile "$deb" | tar -tf -); done
for rpm in "$bundle"/rpm/*.rpm; do look "$rpm" < <(rpm -qlp "$rpm" 2>/dev/null); done
for exe in "$bundle"/nsis/*.exe; do look "$exe" < <(7z l -slt "$exe" | sed -n 's/^Path = //p'); done
test $checked -gt 0 || { echo "::error::no packages in $bundle"; exit 1; }
exit $found
