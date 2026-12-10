#!/bin/bash
# The core knows nothing about HTTP, Tauri or the UI (docs/rust-tauri-plan.md, "Core API and adapters"): none of these
# may be among the normal dependencies of brevduva-core and the crates it re-exports. Run from the repository.
set -euo pipefail
cargo=${CARGO:-cargo}
banned='^(axum|tauri|tauri-[a-z-]+|http|hyper|tower|tower-http|wry|tao|webkit2gtk|webview2-com) v'
bad=$("$cargo" tree -p brevduva-core -e normal --prefix none --no-dedupe | sort -u | grep -E "$banned" || true)
if [ -n "$bad" ]; then
  echo "brevduva-core must not depend on these (move the code into adapters/ or src-tauri/):"
  echo "$bad"
  exit 1
fi
echo "brevduva-core: no HTTP, Tauri or UI dependencies"
