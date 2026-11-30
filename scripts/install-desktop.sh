#!/usr/bin/env bash
# Build release brow and register it as a desktop browser under ~/.local.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PREFIX="${BROW_PREFIX:-$HOME/.local}"
BIN_DIR="$PREFIX/bin"
LIBEXEC="$PREFIX/libexec/brow"
APP_DIR="$PREFIX/share/applications"
ICON_DIR="$PREFIX/share/icons/hicolor/scalable/apps"

cd "$ROOT"

if [[ -f "$HOME/.local/brow-sysroot/usr/lib/x86_64-linux-gnu/libwebkit2gtk-4.1.so" ]] \
  || [[ -n "${BROW_SYSROOT:-}" ]]; then
  # shellcheck disable=SC1091
  source "$ROOT/scripts/dev-env.sh"
fi

# Prefer an on-disk target dir (sandbox /tmp cargo caches can hit quota).
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"

echo "==> building release brow (CARGO_TARGET_DIR=$CARGO_TARGET_DIR)"
cargo build -p brow-app --release

echo "==> installing to $PREFIX"
install -d "$BIN_DIR" "$LIBEXEC" "$APP_DIR" "$ICON_DIR"
install -m755 "$CARGO_TARGET_DIR/release/brow" "$LIBEXEC/brow-bin"
install -m644 "$ROOT/packaging/brow.desktop" "$APP_DIR/brow.desktop"
install -m644 "$ROOT/packaging/brow.svg" "$ICON_DIR/brow.svg"

# Wrapper so WebKit sysroot / runtime paths stay available when launched from the menu.
cat > "$BIN_DIR/brow" <<EOF
#!/usr/bin/env bash
set -euo pipefail
ROOT_SYS="\${BROW_SYSROOT:-$HOME/.local/brow-sysroot}"
if [[ -d "\$ROOT_SYS/usr/lib/x86_64-linux-gnu" ]]; then
  export PKG_CONFIG_PATH="\$ROOT_SYS/usr/lib/x86_64-linux-gnu/pkgconfig:\$ROOT_SYS/usr/share/pkgconfig:\${PKG_CONFIG_PATH:-}"
  export CPATH="\$ROOT_SYS/usr/include:\${CPATH:-}"
  export LIBRARY_PATH="\$ROOT_SYS/usr/lib/x86_64-linux-gnu:\${LIBRARY_PATH:-}"
  export LD_LIBRARY_PATH="\$ROOT_SYS/usr/lib/x86_64-linux-gnu:\${LD_LIBRARY_PATH:-}"
fi
exec "$LIBEXEC/brow-bin" "\$@"
EOF
chmod 755 "$BIN_DIR/brow"

# Prefer user PATH entry.
case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *) echo "NOTE: add $BIN_DIR to PATH if 'brow' is not found" ;;
esac

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -f -t "$PREFIX/share/icons/hicolor" >/dev/null 2>&1 || true
fi
if command -v xdg-mime >/dev/null 2>&1; then
  xdg-mime default brow.desktop x-scheme-handler/http || true
  xdg-mime default brow.desktop x-scheme-handler/https || true
fi

echo "installed:"
echo "  launcher: $BIN_DIR/brow"
echo "  desktop:  $APP_DIR/brow.desktop"
echo "  icon:     $ICON_DIR/brow.svg"
echo "Open from the app menu as 'brow', or: brow https://example.com"
