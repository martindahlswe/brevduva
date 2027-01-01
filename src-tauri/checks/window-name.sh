#!/bin/bash
# With the Linux package installed: the app's windows carry the name of its menu entry (the .desktop file), which is how
# the desktop finds their icon for Alt+Tab and the taskbar. Under X11 (WM_CLASS), and where weston is installed under
# Wayland too (the app id). ci.yml runs it in the "Installs on" jobs.
set -eu
file=$(cd /usr/share/applications && ls | grep -i '^brevduva.*\.desktop$')
entry=${file%.desktop}
grep -qxF "StartupWMClass=$entry" "/usr/share/applications/$file" || { echo "$file doesn't name its windows $entry"; exit 1; }
export HOME=${HOME:-/tmp/home}
t=$(mktemp -d)

printf '%s\n' "(sleep 20; xwininfo -root -tree >$t/x11 2>&1) &" "exec brevduva" >"$t/run"
timeout 25 xvfb-run -a dbus-run-session -- bash "$t/run" >"$t/x11.log" 2>&1 || true
grep -F "(\"$entry\" " "$t/x11" || { echo "X11: no window is called $entry"; cat "$t/x11"; tail -20 "$t/x11.log"; exit 1; }

if command -v weston >/dev/null; then
  export XDG_RUNTIME_DIR=$t/runtime && mkdir -m 700 "$XDG_RUNTIME_DIR"
  weston --backend=headless-backend.so --socket=brevduva-check >"$t/weston.log" 2>&1 &
  weston=$!
  for _ in $(seq 1 20); do [ -S "$XDG_RUNTIME_DIR/brevduva-check" ] && break; sleep 1; done
  # WAYLAND_DEBUG: every request the app makes, the app id among them
  env -u DISPLAY WAYLAND_DISPLAY=brevduva-check GDK_BACKEND=wayland WAYLAND_DEBUG=1 \
    timeout 25 dbus-run-session -- brevduva >"$t/wayland.log" 2>&1 || true
  kill "$weston"
  grep 'set_app_id' "$t/wayland.log" | sort -u | head -5
  grep -qF "set_app_id(\"$entry\")" "$t/wayland.log" || { echo "Wayland: no window is called $entry"; tail -5 "$t/weston.log" "$t/wayland.log"; exit 1; }
fi
echo "the windows carry the menu entry's name, $entry"
