#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

MINGW_BIN="${MINGW_BIN:-/c/msys64/mingw64/bin}"
export PATH="$ROOT/scripts/winres-bin:$MINGW_BIN:$PATH"

mkdir -p "$ROOT/scripts/winres-bin"
if [[ ! -f "$ROOT/scripts/winres-bin/windres.exe" ]]; then
  RUSTUP_TOOLCHAIN=1.100.1-x86_64-pc-windows-gnu rustc \
    -C linker="$MINGW_BIN/x86_64-w64-mingw32-gcc.exe" \
    -O scripts/windres-wrapper.rs -o "$ROOT/scripts/winres-bin/windres.exe"
fi

cargo test -p mocha-core -- --test-threads=1
