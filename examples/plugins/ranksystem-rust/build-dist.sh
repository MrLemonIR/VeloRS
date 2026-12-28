#!/usr/bin/env bash
# Build the single-file RankSystem plugin (wasm + Linux + Windows)
# and refresh dist/ (base64 in repo, hashes of decoded files).
#
#   ./build-dist.sh            # both platforms
#   ./build-dist.sh linux      # only ranksystem.so
#   ./build-dist.sh windows    # only ranksystem.dll
#   ./build-dist.sh wasm       # only ranksystem.wasm
#
# CI equivalent: ubuntu runner `cargo build --release`,
# windows runner (or cross) `cargo build --release
# --target x86_64-pc-windows-gnu`, rename outputs to
# ranksystem.so / ranksystem.dll. The download served to
# users is that single file, never a zip.
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
mkdir -p dist
what="${1:-all}"

if [ "$what" = "all" ] || [ "$what" = "linux" ]; then
  cargo build --release
  cp target/release/libranksystem.so dist/ranksystem.so
  base64 -w 76 dist/ranksystem.so > dist/ranksystem.so.b64
fi

if [ "$what" = "all" ] || [ "$what" = "windows" ]; then
  cargo build --release --target x86_64-pc-windows-gnu
  cp target/x86_64-pc-windows-gnu/release/ranksystem.dll \
     dist/ranksystem.dll
  base64 -w 76 dist/ranksystem.dll > dist/ranksystem.dll.b64
fi

if [ "$what" = "all" ] || [ "$what" = "wasm" ]; then
  RUSTFLAGS="-C panic=abort ${RUSTFLAGS:-}" \
    cargo build --release --target wasm32-unknown-unknown
  cp target/wasm32-unknown-unknown/release/ranksystem.wasm \
     dist/ranksystem.wasm
  base64 -w 76 dist/ranksystem.wasm > dist/ranksystem.wasm.b64
fi

# Hashes are of the decoded single files users install.
(cd dist && sha256sum ranksystem.wasm ranksystem.so \
  ranksystem.dll > SHA256SUMS.txt 2>/dev/null || true)
ls -la dist/
cat dist/SHA256SUMS.txt 2>/dev/null || true
