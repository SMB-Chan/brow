#!/usr/bin/env bash
# Remove the user-local brow desktop registration installed by install-desktop.sh.
set -euo pipefail

PREFIX="${BROW_PREFIX:-$HOME/.local}"

rm -f "$PREFIX/bin/brow"
rm -f "$PREFIX/libexec/brow/brow-bin"
rmdir "$PREFIX/libexec/brow" 2>/dev/null || true
rm -f "$PREFIX/share/applications/brow.desktop"
rm -f "$PREFIX/share/icons/hicolor/scalable/apps/brow.svg"

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$PREFIX/share/applications" >/dev/null 2>&1 || true
fi

echo "brow desktop files removed from $PREFIX"
