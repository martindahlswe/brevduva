#!/bin/bash
# The corpus data folders update to this Brevduva and keep all their data (rust-tauri-plan.md, release A's exit
# criteria). For each folder given (a data folder, as docs/test-data-folders.md makes them), on a copy of it:
# counts every table's rows, starts this build twice (the second start removes Electron's leftovers), counts again, and
# says what was lost (more rows is fine: the accounts sync while it runs, if their servers can be reached). macOS or Linux, a bench build (cargo build --release --features bench -p brevduva):
#   src-tauri/checks/corpus-update.sh ~/Brevduva-corpus/test/*/"Brevduva (development)" ~/Brevduva-corpus/mac-0.11.3-*
# The copies go into $WORK (default: a new temporary folder) and are deleted afterwards; the folders given are only read.
set -u
here=$(cd "$(dirname "$0")" && pwd); root=$(cd "$here/../.." && pwd)
app=${APP:-$root/target/release/brevduva}
work=${WORK:-$(mktemp -d)}; mkdir -p "$work"
failed=0
for src in "$@"; do
  name=$(basename "$(dirname "$src")")/$(basename "$src")
  copy="$work/data"; rm -rf "$copy"; cp -a "$src" "$copy"
  before=$(node "$here/corpus-counts.mjs" "$copy") || { echo "$name: could not count before"; failed=1; continue; }
  started=""
  for n in 1 2; do
    BREVDUVA_SPIKE_DATA="$copy" BREVDUVA_SPIKE_SCRIPT="$here/started.js" "$app" > "$work/start$n.log" 2>&1 &
    pid=$!
    for i in $(seq 1 180); do grep -q "\] done" "$work/start$n.log" && break; sleep 1; done
    started="$started$(grep -o 'started: [0-9?]* accounts\|not started.*' "$work/start$n.log" | head -1); "
    kill $pid 2>/dev/null; wait $pid 2>/dev/null
    for i in $(seq 1 30); do pgrep -f "$copy/postgres" > /dev/null || break; sleep 1; done
  done
  after=$(node "$here/corpus-counts.mjs" "$copy") || { echo "$name: could not count after"; failed=1; continue; }
  diff=$(node -e '
    const [b, a] = [JSON.parse(process.argv[1]), JSON.parse(process.argv[2])];
    // tables the app fills or empties by itself as it runs: sessions, the instance it registers, new-mail notices
    const live = new Set(["service_instances", "sessions", "new_mail", "mail_server_status"]);
    const out = [];
    for (const t of new Set([...Object.keys(b), ...Object.keys(a)])) {
      // more rows: the accounts synced (new mail, calendars) while it ran; fewer would be data lost
      if (live.has(t) || (a[t] ?? -1) >= (b[t] ?? 0)) continue;
      out.push(`${t} ${b[t] ?? "-"} -> ${a[t] ?? "-"}`);
    }
    console.log(out.join(", "));' "$before" "$after")
  kept=$(cd "$copy" && ls -d config.json postgres uploads secret-key.enc 2>/dev/null | tr '\n' ' ')
  left=$(cd "$copy" && ls -d Cache GPUCache "Code Cache" "Session Storage" blob_storage 2>/dev/null | tr '\n' ' ')
  rows=$(node -e 'const c = JSON.parse(process.argv[1]); console.log(Object.values(c).reduce((s, n) => s + n, 0))' "$before")
  echo "$name: $started$rows rows; ${diff:-no rows lost}; kept: $kept; Electron's leftovers: ${left:-removed}"
  case "$started$diff$left" in *"not started"*|*" -> "*) failed=1;; esac
  [ -n "$left" ] && failed=1
done
rm -rf "$work/data"
[ -z "${WORK:-}" ] && rm -rf "$work"
exit $failed
