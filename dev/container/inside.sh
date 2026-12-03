#!/bin/bash
# Runs inside the container: start a headless GNOME Shell with Aura Bar (fake
# helper) and the fake lyrics extension, take screenshots, report errors.
set -u
OUT=/out
export XDG_RUNTIME_DIR=/tmp/xdg; mkdir -p -m 700 $XDG_RUNTIME_DIR
EXT=$HOME/.local/share/gnome-shell/extensions; mkdir -p $EXT
cp -r /src/extension $EXT/aura-bar@rounak-agl.github.io
cp -r /src/dev/fake-lyrics@aura-bar.dev $EXT/
glib-compile-schemas $EXT/aura-bar@rounak-agl.github.io/schemas
export AURA_HELPER=/src/dev/fake-helper.py AURA_OPEN_MENU=${AURA_OPEN_MENU:-}
gnome-shell --version > $OUT/version.txt
dbus-run-session -- bash -c '
  gsettings set org.gnome.shell enabled-extensions "[\"aura-bar@rounak-agl.github.io\", \"fake-lyrics@aura-bar.dev\"]"
  gsettings set org.gnome.shell disable-user-extensions false
  gsettings set org.gnome.shell welcome-dialog-last-shown-version "999"
  gnome-shell --headless --virtual-monitor 1280x720 --wayland > /out/shell.log 2>&1 &
  P=$!
  sleep ${WAIT:-20}
  for n in 1 2 3; do python3 -I /src/dev/shot.py /out/shot-$n.png 500; done
  gdbus call --session -d org.gnome.Shell.Extensions -o /org/gnome/Shell/Extensions \
    -m org.gnome.Shell.Extensions.GetExtensionInfo aura-bar@rounak-agl.github.io > /out/info.txt 2>&1
  kill $P; sleep 2; kill -9 $P 2>/dev/null
'
