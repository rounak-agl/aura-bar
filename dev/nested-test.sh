#!/usr/bin/env bash
# Test the extension in a throwaway, invisible GNOME Shell — your real desktop and
# settings are untouched. Takes 4 screenshots of the top bar ~130 ms apart.
#
#   dev/nested-test.sh          use the fake helper (synthetic beats, no Spotify needed)
#   dev/nested-test.sh --real   use the real ~/.local/bin/aura-helper and your Spotify
set -u
DEV="$(cd "$(dirname "$0")" && pwd)"
OUT="${OUT:-${TMPDIR:-/tmp}/aura-bar-test}"
rm -rf "$OUT"; mkdir -p "$OUT/config"

export AURA_DBUS_ADDRESS="$DBUS_SESSION_BUS_ADDRESS" # real helper can still reach Spotify
export XDG_CONFIG_HOME="$OUT/config"                  # isolated settings (dconf)
[[ "${1:-}" == "--real" ]] || export AURA_HELPER="$DEV/fake-helper.py"

dbus-run-session -- bash -c '
  OUT='"'$OUT'"' DEV='"'$DEV'"'
  gsettings set org.gnome.shell enabled-extensions "[\"aura-bar@runtime-terror\"]"
  gsettings set org.gnome.shell disable-user-extensions false
  gsettings set org.gnome.shell welcome-dialog-last-shown-version "999"
  gnome-shell --headless --virtual-monitor 1280x720 --mode=ubuntu > "$OUT/shell.log" 2>&1 &
  SHELL_PID=$!
  sleep 14
  for n in 1 2 3 4; do python3 -I "$DEV/shot.py" "$OUT/shot-$n.png"; sleep 0.13; done
  kill $SHELL_PID; sleep 2; kill -9 $SHELL_PID 2>/dev/null
' 2>/dev/null
sleep 1
echo "screenshots: $OUT/shot-{1..4}.png"
echo "leftover helpers: $(pgrep -af 'fake-helper|aura-helper --|pw-record' | grep -v pgrep || echo none)"
echo "--- shell log (aura / errors):"
grep -iE "aura|JS ERROR|GLSL|shader|compile" "$OUT/shell.log" | head -20 || true
