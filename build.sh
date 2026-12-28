#!/bin/sh
set -eu
cd "$(dirname "$0")"
mkdir -p dist
cargo test --locked
for platform in arm64 armv7; do
    case "$platform" in
        arm64) target=aarch64-unknown-linux-musl;;
        armv7) target=armv7-unknown-linux-musleabihf;;
    esac
    cpu=arm64
    if [ "$platform" = armv7 ]; then cpu=arm; fi
    if [ "${BUILD_LINK:-0}" = 1 ]; then
    (cd link && GOOS=linux GOARCH=$cpu GOARM=7 CGO_ENABLED=0 go build -trimpath -ldflags="-s -w" -o "../dist/friend-$cpu" .)
    gzip -n -7 -c "dist/friend-$cpu" > "dist/blockport-link-$platform.gz"
    fi
    cargo zigbuild --locked --release --target "$target"
    python3 package.py "$platform" "${CARGO_TARGET_DIR:-target}/$target/release/blockport"
done
(cd dist && sha256sum jarvis-plugin-arm*.zip > SHA256SUMS)
