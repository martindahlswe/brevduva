#!/bin/bash
# The core knows nothing about serving HTTP, Tauri or the UI (docs/history/rust-tauri-plan.md, "Core API and adapters"): none of
# these may be among the normal dependencies of brevduva-core and the crates it re-exports. An HTTP client is allowed
# (reqwest, and the http, hyper and tower-http crates under it, client side: discovery, Nextcloud, CalDAV and CardDAV fetch things), as long as
# no request or response type shows in the core's API. Run from the repository.
set -euo pipefail
cargo=${CARGO:-cargo}
banned='^(axum|axum-core|tauri|tauri-[a-z-]+|wry|tao|webkit2gtk|webview2-com) v'
bad=$("$cargo" tree -p brevduva-core -e normal --prefix none --no-dedupe | sort -u | grep -E "$banned" || true)
if [ -n "$bad" ]; then
  echo "brevduva-core must not depend on these (move the code into adapters/ or src-tauri/):"
  echo "$bad"
  exit 1
fi
echo "brevduva-core: no HTTP server, Tauri or UI dependencies"
