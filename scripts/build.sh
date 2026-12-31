#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

PROFILE="release"
CARGO_PROFILE_ARGS=(--release)
if [[ "${1:-}" == "--debug" || "${1:-}" == "-d" ]]; then
  PROFILE="debug"
  CARGO_PROFILE_ARGS=()
fi

MINGW_BIN="${MINGW_BIN:-/c/msys64/mingw64/bin}"
if [[ ! -x "$MINGW_BIN/x86_64-w64-mingw32-gcc.exe" ]]; then
  GCC_PATH="$(command -v x86_64-w64-mingw32-gcc.exe || command -v x86_64-w64-mingw32-gcc || true)"
  if [[ -z "$GCC_PATH" ]]; then
    echo "未找到 MinGW-w64 GCC，请安装 MSYS2 mingw-w64-gcc 或通过 MINGW_BIN 指定目录。" >&2
    exit 1
  fi
  MINGW_BIN="$(cd "$(dirname "$GCC_PATH")" && pwd)"
fi

WRAPPER_DIR="$ROOT/scripts/winres-bin"
mkdir -p "$WRAPPER_DIR"
if [[ ! -f "$WRAPPER_DIR/windres.exe" || scripts/windres-wrapper.rs -nt "$WRAPPER_DIR/windres.exe" ]]; then
  RUSTUP_TOOLCHAIN=1.100.1-x86_64-pc-windows-gnu rustc \
    -C linker="$MINGW_BIN/x86_64-w64-mingw32-gcc.exe" \
    -O scripts/windres-wrapper.rs -o "$WRAPPER_DIR/windres.exe"
fi

export PATH="$WRAPPER_DIR:$MINGW_BIN:$PATH"

cargo build -p mocha-server -p mocha-client "${CARGO_PROFILE_ARGS[@]}"
MOCHA_INNER_PROFILE="$PROFILE" cargo build --release -p mocha-portable-server -p mocha-portable-client

mkdir -p dist/server dist/client
cp target/x86_64-pc-windows-gnu/release/mocha-portable-server.exe "dist/server/摩卡局域网考试系统-服务端.exe"
cp target/x86_64-pc-windows-gnu/release/mocha-portable-client.exe "dist/client/摩卡局域网考试系统-客户端.exe"

ls -lh "dist/server/摩卡局域网考试系统-服务端.exe" "dist/client/摩卡局域网考试系统-客户端.exe"
