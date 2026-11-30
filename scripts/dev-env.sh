# Source before building/running when system -dev packages are unavailable:
#   source scripts/dev-env.sh
#   cargo run -p brow-app

PREFIX="${BROW_SYSROOT:-$HOME/.local/brow-sysroot}"
export PKG_CONFIG_PATH="$PREFIX/usr/lib/x86_64-linux-gnu/pkgconfig:$PREFIX/usr/share/pkgconfig:${PKG_CONFIG_PATH:-}"
export CPATH="$PREFIX/usr/include:${CPATH:-}"
export LIBRARY_PATH="$PREFIX/usr/lib/x86_64-linux-gnu:${LIBRARY_PATH:-}"
export LD_LIBRARY_PATH="$PREFIX/usr/lib/x86_64-linux-gnu:${LD_LIBRARY_PATH:-}"
