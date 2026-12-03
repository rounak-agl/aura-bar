#!/usr/bin/env bash
# Build the helper, put it in ~/.local/bin, and link the extension into GNOME.
set -euo pipefail
cd "$(dirname "$0")"
UUID=aura-bar@runtime-terror
EXT_DIR="$HOME/.local/share/gnome-shell/extensions/$UUID"

. "$HOME/.cargo/env" 2>/dev/null || true
(cd helper && cargo build --release)
install -Dm755 helper/target/release/aura-helper "$HOME/.local/bin/aura-helper"
echo "helper  -> ~/.local/bin/aura-helper"

glib-compile-schemas extension/schemas
mkdir -p "$(dirname "$EXT_DIR")"
ln -sfn "$PWD/extension" "$EXT_DIR"
echo "extension -> $EXT_DIR (symlink, so edits here apply after re-login)"

cat <<'EOF'

Next:
  1. Reload GNOME Shell: on X11 press Alt+F2, type r, Enter. On Wayland log out and back in.
  2. gnome-extensions enable aura-bar@runtime-terror
  3. Play something on Spotify.
Controls: click the Aura Bar icon in the top bar (mode, brightness, beat reaction, glow, ripples).
Terminal preview:            ~/.local/bin/aura-helper --preview
Logs:                        journalctl --user -f -o cat | grep -i aura
EOF
