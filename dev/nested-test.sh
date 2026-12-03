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
# Isolated extensions folder: Aura Bar plus a fake lyrics extension. Everything
# else in ~/.local/share is linked in, otherwise the shell starts in the overview.
EXT="$OUT/data/gnome-shell/extensions"; mkdir -p "$EXT"
for f in "${XDG_DATA_HOME:-$HOME/.local/share}"/*; do [[ "$(basename "$f")" == gnome-shell ]] || ln -s "$f" "$OUT/data/"; done
for f in "${XDG_DATA_HOME:-$HOME/.local/share}"/gnome-shell/*; do [[ "$(basename "$f")" == extensions ]] || ln -s "$f" "$OUT/data/gnome-shell/"; done
ln -s "$(cd "$DEV/../extension" && pwd)" "$EXT/aura-bar@rounak-agl.github.io"
ln -s "$DEV/fake-lyrics@aura-bar.dev" "$EXT/fake-lyrics@aura-bar.dev"
export XDG_DATA_HOME="$OUT/data"
[[ "${1:-}" == "--real" ]] || export AURA_HELPER="$DEV/fake-helper.py"

dbus-run-session -- bash -c '
  OUT='"'$OUT'"' DEV='"'$DEV'"'
  gsettings set org.gnome.shell enabled-extensions "[\"aura-bar@rounak-agl.github.io\", \"fake-lyrics@aura-bar.dev\"]"
  gsettings set org.gnome.shell disable-user-extensions false
  gsettings set org.gnome.shell welcome-dialog-last-shown-version "999"
  gnome-shell --headless --virtual-monitor 1280x720 --mode=ubuntu > "$OUT/shell.log" 2>&1 &
  SHELL_PID=$!
  sleep 14
  for n in $(seq -w 1 ${SHOTS:-4}); do python3 -I "$DEV/shot.py" "$OUT/shot-$n.png" ${SHOT_H:-100}; done
  kill $SHELL_PID; sleep 2; kill -9 $SHELL_PID 2>/dev/null
' 2>/dev/null
sleep 1
echo "screenshots: $OUT/shot-{1..4}.png"
echo "leftover helpers: $(pgrep -af 'fake-helper|aura-helper --|pw-record' | grep -v pgrep || echo none)"
echo "--- shell log (aura / errors):"
grep -iE "aura|JS ERROR|GLSL|shader|compile" "$OUT/shell.log" | head -20 || true
