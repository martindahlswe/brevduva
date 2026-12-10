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
  release)
    # the Linux release files (stage.mjs --release --prebuilt), for "$2" (a version), from the web app, service and
    # launcher built on the host (resources/web, resources/service, legacy/dist), signed with the key in /work/updates;
    # into /work/updates/files-<version>. Extra arguments go to stage.mjs (--bench, --config <file>).
    sync
    rsync -a --delete /repo/src-tauri/legacy/dist/ /work/src-tauri/legacy/dist/
    mkdir -p /work/resources && for d in web service; do rsync -a --delete /repo/resources/$d/ /work/resources/$d/; done
    rm -rf /work/resources/postgres
    command -v cargo-tauri >/dev/null || cargo install -q tauri-cli --version "^2" --locked
    mkdir -p /work/updates && [ -f /work/updates/test.key ] || cargo tauri signer generate --ci -p test -w /work/updates/test.key >/dev/null
    echo '{"plugins":{"updater":{"dangerousInsecureTransportProtocol":true}}}' > /work/updates/insecure.json
    cd /work && version="$2" && shift 2
    BREVDUVA_UPDATER_PUBKEY="$(cat /work/updates/test.key.pub)" TAURI_SIGNING_PRIVATE_KEY_PATH=/work/updates/test.key \
      TAURI_SIGNING_PRIVATE_KEY_PASSWORD=test APPIMAGE_EXTRACT_AND_RUN=1 NO_STRIP=1 \
      node src-tauri/stage.mjs --release --prebuilt --version "$version" "$@" 2>&1 | grep -vE "^\s+(Compiling|Downloaded|Downloading)"
    rm -rf /work/updates/files-$version && cp -R /work/release/tauri /work/updates/files-$version && ls -la /work/updates/files-$version ;;
  update)
    # the update path on Linux (docs/releasing-tauri.md), with the release files of "release 0.12.0" and "release 0.12.1"
    # (built with --bench): Electron 0.11's updater replaces an AppImage with 0.12.0, which then finds 0.12.1 through the
    # updater plugin, installs it over itself, restarts and reports it (checks/updates/restart.js)
    u=/work/updates && t=$u/try && rm -rf $t && mkdir -p $t
    node /repo/src-tauri/checks/updates/server.mjs $u 8765 0.12.0 0.12.1 > $t/server.log 2>&1 &
    sleep 1
    cp /bin/true $t/Brevduva.AppImage # stands in for the installed 0.11 AppImage: 0.11's updater replaces the file
    (cd /repo && node --experimental-strip-types src-tauri/checks/updates/old-updater.ts $t/Brevduva.AppImage http://127.0.0.1:8765)
    ls -la $t/Brevduva.AppImage
    cp -a "/work/bench/seeded/Brevduva (development)" $t/data
    export BREVDUVA_SPIKE_DATA=$t/data BREVDUVA_SPIKE_SCRIPT=/repo/src-tauri/checks/updates/restart.js NO_AT_BRIDGE=1 \
      BREVDUVA_UPDATE_ENDPOINT=http://127.0.0.1:8765/latest.json BREVDUVA_UPDATE_DELAY=15 APPIMAGE_EXTRACT_AND_RUN=1
    # a screen and a session bus of their own: xvfb-run and dbus-run-session would end with the first process, as it
    # hands over to the new version
    Xvfb :77 -screen 0 1440x900x24 >/dev/null 2>&1 & export DISPLAY=:77
    eval "$(dbus-launch --sh-syntax)"
    $t/Brevduva.AppImage > $t/app.log 2>&1 &
    for i in $(seq 1 "${TIMEOUT:-400}"); do grep -q "UPDATED to\|TIMEOUT" $t/app.log && break; sleep 1; done
    sleep 15 # it quits itself
    grep -E "^\[(spike|test)|panicked|update" $t/app.log | head -60; grep -A4 panicked $t/app.log | head -12
    echo "--- desktop.log"; grep -E "starting|update|install|restart" "$t/data/logs/desktop.log" | tail -20
    echo "--- server"; cat $t/server.log
    echo "--- the AppImage now"; ls -la $t/Brevduva.AppImage; cmp -s $t/Brevduva.AppImage $u/files-0.12.1/Brevduva-0.12.1-*.AppImage && echo "is 0.12.1" ;;
  notify)
    # a notification for new mail shown through the desktop's notification service (dunst here), clicked (dunstctl:
    # its default action), and the message it names asked of the page (checks/notifications.js)
    rsync -a --delete /repo/src-tauri/checks/ /work/src-tauri/checks/
    run=/work/bench/run && rm -rf $run && mkdir -p $run && cp -a "/work/bench/seeded/Brevduva (development)" $run/
    Xvfb :78 -screen 0 1440x900x24 >/dev/null 2>&1 & export DISPLAY=:78
    eval "$(dbus-launch --sh-syntax)"
    dunst >/dev/null 2>&1 & sleep 1
    BREVDUVA_SPIKE_DATA="$run/Brevduva (development)" BREVDUVA_SPIKE_SCRIPT=/work/src-tauri/checks/notifications.js NO_AT_BRIDGE=1 \
      /work/target/release/brevduva > $run/app.log 2>&1 &
    for i in $(seq 1 120); do grep -q "notify: shown" $run/app.log && break; sleep 1; done
    sleep 2; echo "dunst has: $(dunstctl count displayed) shown"
    dunstctl action 0; sleep 3
    grep -E "notif|navigate|spike\] (new mail|could)" $run/app.log | head -20
    pkill -f /work/target/release/brevduva || true ;;
  keystore)
    # the key moves from Electron's safeStorage to the app's own Secret Service entry (keystore.rs): a seeded folder's key
    # is kept by the real Electron in GNOME Keyring instead of in a plain file, then the app starts three times: it
    # reads Electron's key and keeps it, then uses its own entry, then (the folder's check changed) refuses the entry
    rsync -a --delete /repo/src-tauri/checks/ /work/src-tauri/checks/
    run=/work/bench/run && rm -rf $run && mkdir -p $run && cp -a "/work/bench/seeded/Brevduva (development)" $run/
    export data="$run/Brevduva (development)" run NO_AT_BRIDGE=1
    Xvfb :83 -screen 0 1440x900x24 >/dev/null 2>&1 & export DISPLAY=:83
    eval "$(dbus-launch --sh-syntax)"
    echo -n test | gnome-keyring-daemon --unlock --components=secrets >/dev/null
    key=$(cat "$data/secret-key")
    BD_KEY="$key" /opt/electron/node_modules/electron/dist/electron --no-sandbox /work/src-tauri/checks/updates/write-key.cjs "$data" --password-store=gnome-libsecret 2>/dev/null | grep wrote
    rm "$data/secret-key" "$data/expected.json"
    for n in 1 2 3; do
      [ $n = 3 ] && echo 0000 > "$data/secret-key.check"
      BREVDUVA_SPIKE_DATA="$data" BREVDUVA_KEYSTORE=1 /work/target/release/brevduva > $run/app-$n.log 2>&1 &
      for i in $(seq 1 120); do grep -q "the app is at\|could not start" $run/app-$n.log && break; sleep 1; done
      sleep 3; pkill -f /work/target/release/brevduva || true; sleep 3
      echo "--- start $n: $(grep -c "the app is at" $run/app-$n.log) ready"
      grep -iE "the key|keychain|could not start" $run/app-$n.log || true
      kept=$(secret-tool lookup application brevduva-data-key folder "$data" 2>/dev/null || true)
      echo "own entry: $([ -z "$kept" ] && echo none || ([ "$kept" = "$key" ] && echo "the folder's key" || echo "ANOTHER key"))"
      (grep -c "$key" $run/app-$n.log || true) | sed 's/^/lines in the log with the key in them: /'
    done ;;
  leftovers)
    # Electron's leftovers in the data folder (leftovers.rs): a seeded folder gets some of Chromium's files, the app
    # starts twice, and the folder is listed after each start; the second should have taken them away
    run=/work/bench/run && rm -rf $run && mkdir -p $run && cp -a "/work/bench/seeded/Brevduva (development)" $run/
    data="$run/Brevduva (development)"
    mkdir -p "$data/Cache/Cache_Data" "$data/GPUCache" "$data/Local Storage/leveldb" "$data/Session Storage"
    touch "$data/Cookies" "$data/Preferences" "$data/Local State" "$data/Network Persistent State"
    ln -s somehost-999999 "$data/SingletonLock"
    Xvfb :81 -screen 0 1440x900x24 >/dev/null 2>&1 & export DISPLAY=:81
    eval "$(dbus-launch --sh-syntax)"
    for n in 1 2; do
      BREVDUVA_SPIKE_DATA="$data" NO_AT_BRIDGE=1 /work/target/release/brevduva > $run/app-$n.log 2>&1 &
      for i in $(seq 1 120); do grep -q "the app is at" $run/app-$n.log && break; sleep 1; done
      sleep 3; pkill -f /work/target/release/brevduva || true; sleep 3
      echo "--- after start $n ($(grep -c "the app is at" $run/app-$n.log) ready):"; grep "Electron" $run/app-$n.log || true
      ls -A "$data" | tr '\n' ' '; echo; echo "mark: $(cat "$data/tauri-starts")"
    done ;;
  context-menu)
    # right-clicks (xdotool) on the message list, a link and a misspelled word in a composer, and logs what the
    # right-click menu offered and kept (trim_context_menu in main.rs; a bench build logs both)
    rsync -a --delete /repo/src-tauri/checks/ /work/src-tauri/checks/
    run=/work/bench/run && rm -rf $run && mkdir -p $run && cp -a "/work/bench/seeded/Brevduva (development)" $run/
    Xvfb :79 -screen 0 1440x900x24 >/dev/null 2>&1 & export DISPLAY=:79
    eval "$(dbus-launch --sh-syntax)"
    BREVDUVA_SPIKE_DATA="$run/Brevduva (development)" BREVDUVA_SPIKE_SCRIPT=/work/src-tauri/checks/context-menu.js NO_AT_BRIDGE=1 \
      /work/target/release/brevduva > $run/app.log 2>&1 &
    for i in $(seq 1 180); do grep -q "RIGHT-CLICKS READY" $run/app.log && break; sleep 1; done
    while read -r line; do
      set -- ${line##*RIGHT-CLICK }
      echo "right-click at $1,$2: ${*:3}"; xdotool mousemove "$1" "$2" click 3; sleep 2; xdotool key Escape; sleep 1
    done < <(grep "RIGHT-CLICK [0-9]" $run/app.log)
    sleep 1; grep -E "context menu|\[test" $run/app.log | head -30
    pkill -f /work/target/release/brevduva || true ;;
  safestorage)
    # the real Electron keeps a key with safeStorage (GNOME Keyring, and Chromium's fixed key without one), and the Tauri
    # app's reader reads it back (checks/updates/write-key.cjs, read-key.mjs)
    rsync -a --delete /repo/src-tauri/checks/ /work/src-tauri/checks/ && rsync -a --delete --exclude dist /repo/src-tauri/legacy/ /work/src-tauri/legacy/
    export NO_AT_BRIDGE=1
    dbus-run-session -- bash -c '
      echo -n test | gnome-keyring-daemon --unlock --components=secrets >/dev/null
      for store in gnome-libsecret basic; do
        d=$(mktemp -d)
        xvfb-run -a /opt/electron/node_modules/electron/dist/electron --no-sandbox /work/src-tauri/checks/updates/write-key.cjs "$d" --password-store=$store 2>/dev/null | grep wrote
        node /work/src-tauri/checks/updates/read-key.mjs "$d"
      done' ;;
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
