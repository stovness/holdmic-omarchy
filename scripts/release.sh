#!/usr/bin/env bash
# Build the portable release tarball from the app in app/.
#
# The binary is built inside an Ubuntu 24.04 container so it links against
# glibc 2.39 and runs on Arch (Omarchy), Fedora 40+, Ubuntu 24.04+ and Debian
# 13+. The GTK, libadwaita and libpulse libraries stay dynamically linked:
# bin/install installs them from the distribution.
#
# Output: dist/holdmic-VERSION-x86_64-linux.tar.gz and dist/SHA256SUMS. There
# is no unversioned alias: bin/install pins the version and the SHA256 above.
set -euo pipefail

cd "$(dirname "$0")/.."

IMAGE=${HOLDMIC_BUILD_IMAGE:-docker.io/library/ubuntu:24.04}
CACHE=${HOLDMIC_BUILD_CACHE:-"$HOME/.cache/holdmic-release-build"}
mkdir -p "$CACHE" dist

podman_run=(podman)
if ! podman info >/dev/null 2>&1; then
  podman_run=(sudo podman)
fi

echo "Building app/ in $IMAGE (cache: $CACHE)"
"${podman_run[@]}" run --rm \
  -e DEBIAN_FRONTEND=noninteractive \
  -v "$PWD:/src" \
  -v "$CACHE:/cache" \
  -w /src \
  "$IMAGE" \
  bash -c '
set -euo pipefail
export CARGO_HOME=/cache/cargo
export RUSTUP_HOME=/cache/rustup
export CARGO_TARGET_DIR=/cache/target

apt-get update -qq
apt-get install -y -qq --no-install-recommends \
  build-essential pkg-config libgtk-4-dev libadwaita-1-dev libpulse-dev \
  curl ca-certificates

if [ ! -x /cache/cargo/bin/cargo ]; then
  curl --proto "=https" --tlsv1.2 -sSf https://sh.rustup.rs \
    | sh -s -- -y --profile minimal --default-toolchain stable
fi
. /cache/cargo/env

cargo build --release --locked --manifest-path app/Cargo.toml

version=$(sed -n "s/^version = \"\\(.*\\)\"/\\1/p" app/Cargo.toml | head -1)
stage=/cache/stage
rm -rf "$stage"
mkdir -p "$stage"
install -m 755 /cache/target/release/holdmic "$stage/holdmic"
strip "$stage/holdmic"
cp -r app/data "$stage/data"
cp LICENSE "$stage/LICENSE"

rm -f "dist/holdmic-$version-x86_64-linux.tar.gz"
tar -czf "dist/holdmic-$version-x86_64-linux.tar.gz" -C "$stage" \
  holdmic data LICENSE
( cd dist && sha256sum "holdmic-$version-x86_64-linux.tar.gz" > SHA256SUMS )
echo "Built $version"
'

# Rootful podman writes the tarball as root; hand it back.
if [ "$(id -u)" -ne 0 ] && [ -n "$(find dist -user 0 -print -quit 2>/dev/null)" ]; then
  sudo chown -R "$(id -u):$(id -g)" dist
fi

ls -l dist/
cat dist/SHA256SUMS
