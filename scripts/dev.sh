#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

MODE="${1:-}"
if [[ "$MODE" != "server" && "$MODE" != "client" ]]; then
  echo "用法：bash scripts/dev.sh server|client" >&2
  exit 2
fi

MINGW_BIN="${MINGW_BIN:-/c/msys64/mingw64/bin}"
WRAPPER_DIR="$ROOT/scripts/winres-bin"
mkdir -p "$WRAPPER_DIR"
if [[ ! -f "$WRAPPER_DIR/windres.exe" ]]; then
  RUSTUP_TOOLCHAIN=1.100.1-x86_64-pc-windows-gnu rustc \
    -C linker="$MINGW_BIN/x86_64-w64-mingw32-gcc.exe" \
    -O scripts/windres-wrapper.rs -o "$WRAPPER_DIR/windres.exe"
fi
export PATH="$WRAPPER_DIR:$MINGW_BIN:$PATH"

if [[ "$MODE" == "server" ]]; then
  exec cargo run -p mocha-server
else
  exec cargo run -p mocha-client
fi
