#!/usr/bin/env bash
# Test Aura Bar on another GNOME version inside a Fedora container.
#   dev/container-test.sh 45            # Fedora 45 = GNOME 51 (41=47, 42=48, 43=49, 44=50)
#   OUT=/tmp/x dev/container-test.sh 44
# Needs Docker; renders in software. The first run per version downloads ~1 GB.
# Remove the image afterwards: docker rmi aura-gnome:f45 && docker builder prune -f
set -euo pipefail
FEDORA=${1:?fedora version, e.g. 45}
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${OUT:-${TMPDIR:-/tmp}/aura-bar-fedora-$FEDORA}"
rm -rf "$OUT"; mkdir -p "$OUT"; chmod 777 "$OUT"
docker build -q -t "aura-gnome:f$FEDORA" --build-arg FEDORA="$FEDORA" "$ROOT/dev/container" >/dev/null
docker run --rm -v "$ROOT:/src:ro" -v "$OUT:/out" "aura-gnome:f$FEDORA" bash -c "
    mkdir -p /run/dbus && dbus-daemon --system --fork &&
    (python3 -m dbusmock --system --template logind >/dev/null 2>&1 &) && sleep 1 &&
    runuser -u tester -- env HOME=/home/tester AURA_OPEN_MENU='${AURA_OPEN_MENU:-}' WAIT='${WAIT:-20}' /src/dev/container/inside.sh"
echo "GNOME: $(cat "$OUT/version.txt")   output: $OUT"
grep -oE "'state': <[0-9.]+>|'error': <'[^']*'>" "$OUT/info.txt" || cat "$OUT/info.txt"
grep -iE "JS ERROR|aura|GLSL|shader|TypeError|is not a" "$OUT/shell.log" | grep -v "BrokenPipe\|fake-helper.py" | head -20 || true
