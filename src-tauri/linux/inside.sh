#!/bin/bash
# Runs inside the Linux container (linux/run.sh starts it): the repository is mounted read-only at /repo, and /work (a
# volume) holds a copy of what the spike needs, laid out as in the repository, plus the build and the data.
#   inside.sh build              copy the sources in and build the spike (release, with the bench hook)
#   inside.sh seed               make /work/bench/seeded with legacy/seed.mjs
#   inside.sh run <check.js>     run the spike on a virtual display with that check on a fresh copy of the seeded data
set -euo pipefail
arch=$(dpkg --print-architecture | sed 's/amd64/x64/')

sync() {
  mkdir -p /work/build /work/dist /work/ui /work/node_modules/@embedded-postgres
  rsync -a --delete --exclude target --exclude gen /repo/src-tauri/ /work/src-tauri/
  for d in core adapters migrate; do rsync -a --delete /repo/$d/ /work/$d/; done
  cp /repo/Cargo.toml /repo/Cargo.lock /work/
  rsync -a --delete /repo/build/ /work/build/
  rsync -a --delete /repo/dist/ /work/dist/
  rsync -a --delete /repo/ui/dist/ /work/ui/dist/
  cp /repo/package.json /repo/CHANGELOG.md /work/ # (the shell builds the release notes in: updater.rs)
  ln -sfn /opt/pg/node_modules/@embedded-postgres/linux-$arch /work/node_modules/@embedded-postgres/linux-$arch
}

case "${1:-}" in
  build)
    sync
    cd /work/src-tauri && cargo build --release --features bench 2>&1 | grep -vE "^\s+(Compiling|Downloaded|Downloading)" ;;
  seed)
    rm -rf /work/bench/seeded && mkdir -p /work/bench/seeded
    node /work/src-tauri/legacy/dist/seed.mjs "/work/bench/seeded/Brevduva (development)" 50000 ;;
  run)
    check="$2"
    rsync -a --delete /repo/src-tauri/checks/ /work/src-tauri/checks/ # the checks as they are now, without a rebuild
    run=/work/bench/run && rm -rf $run && mkdir -p $run && cp -a "/work/bench/seeded/Brevduva (development)" $run/
    export BREVDUVA_SPIKE_DATA="$run/Brevduva (development)" BREVDUVA_SPIKE_SCRIPT="/work/src-tauri/checks/$check"
    export BREVDUVA_SPIKE_SHOTS=/work/bench/shots && mkdir -p $BREVDUVA_SPIKE_SHOTS
    export NO_AT_BRIDGE=1
    # a 1440x900 screen; the window is 1280x820
    timeout "${TIMEOUT:-300}" dbus-run-session -- xvfb-run -a -s "-screen 0 1440x900x24" /work/target/release/brevduva 2>&1 \
      | grep -E "^\[(spike|test)|panicked|error|Error|WARN|failed" | grep -vE "ECONNREFUSED|IDLE watcher|equality operator" | head -200 || true ;;
  electron|tauri)
    # a check through checks/bench-heavy.mjs in one shell, on the same virtual display, to compare the two
    rsync -a --delete /repo/src-tauri/checks/ /work/src-tauri/checks/
    export NO_AT_BRIDGE=1 BENCH_ONLY=$1 BENCH_ELECTRON=/opt/electron/node_modules/electron/dist/electron
    timeout "${TIMEOUT:-600}" dbus-run-session -- xvfb-run -a -s "-screen 0 1440x900x24" node /work/src-tauri/checks/bench-heavy.mjs /work/bench "${3:-1}" "$2" 2>&1 | grep -vE "ECONNREFUSED|IDLE watcher" ;;
  themes)
    # checks/themes.js, with a picture of the window each time it says "capture <theme>" (into /work/bench/shots)
    rsync -a --delete /repo/src-tauri/checks/ /work/src-tauri/checks/
    run=/work/bench/run && rm -rf $run && mkdir -p $run && cp -a "/work/bench/seeded/Brevduva (development)" $run/
    shots=/work/bench/shots && rm -rf $shots && mkdir -p $shots
    Xvfb :99 -screen 0 1440x900x24 -nolisten tcp >/dev/null 2>&1 & xvfb=$!
    sleep 1
    export DISPLAY=:99 NO_AT_BRIDGE=1 BREVDUVA_SPIKE_DATA="$run/Brevduva (development)" BREVDUVA_SPIKE_SCRIPT=/work/src-tauri/checks/themes.js
    timeout "${TIMEOUT:-400}" dbus-run-session -- /work/target/release/brevduva 2>&1 | while IFS= read -r line; do
      case "$line" in
        "[test main] capture "*)
          theme=$(echo "$line" | awk '{print $4}')
          # the window's place on the screen (no window manager, so no frame)
          geo=$(xwininfo -root -tree | grep '"Brevduva"' | grep -oE '[0-9]+x[0-9]+\+[0-9]+\+[0-9]+' | sort -t x -k1 -n | tail -1)
          import -display :99 -window root -crop "$geo" +repage "$shots/$theme-linux.png" && echo "captured $theme ($geo)" ;;
        "[test main] done"*) echo "$line"; pkill -f target/release/brevduva || true ;;
        "[test"*|*panicked*) echo "$line" ;;
      esac
    done
    kill $xvfb 2>/dev/null || true ;;
  *) echo "usage: inside.sh build|seed|run <check.js>|themes"; exit 2 ;;
esac
