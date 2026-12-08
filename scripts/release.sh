#!/usr/bin/env bash
# Build the portable release tarball from the app in app/.
#
# The binary is built inside an Ubuntu 24.04 container so it links against
# glibc 2.39 and runs on Arch (Omarchy), Fedora 40+, Ubuntu 24.04+ and Debian
# 13+. The GTK, libadwaita and libpulse libraries stay dynamically linked:
# bin/install installs them from the distribution.
#
# Every build input is pinned: the container image by digest, rustup-init by
# version and SHA256, and the Rust toolchain by version (app/rust-toolchain.toml
# carries the same pin for --from-source builds). No downloaded script is piped
# into a shell: rustup-init is verified before it runs, and rustup checks each
# toolchain component against the signed channel manifest.
#
# Output: dist/holdmic-VERSION-x86_64-linux.tar.gz and dist/SHA256SUMS. There
# is no unversioned alias: bin/install pins the version and the SHA256 above.
set -euo pipefail

cd "$(dirname "$0")/.."

# Pinned build inputs. Update all four together and rebuild.
RUSTUP_VERSION=1.29.3
RUSTUP_INIT_URL="https://static.rust-lang.org/rustup/archive/${RUSTUP_VERSION}/x86_64-unknown-linux-gnu/rustup-init"
RUSTUP_INIT_SHA256=b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55
# Upstream rustup-init is about 21 MB; this is a ceiling, not a target.
RUSTUP_INIT_MAX_BYTES=33554432
RUST_TOOLCHAIN=1.100.1

IMAGE=${HOLDMIC_BUILD_IMAGE:-docker.io/library/ubuntu:24.04@sha256:168a88cc61bdd95c8f871e3903d4e0a525e340c2b28a70dadd6d1503ecc7c391}
CACHE=${HOLDMIC_BUILD_CACHE:-"$HOME/.cache/holdmic-release-build"}
mkdir -p "$CACHE" dist

podman_run=(podman)
if ! podman info >/dev/null 2>&1; then
  podman_run=(sudo podman)
fi

echo "Building app/ in $IMAGE (cache: $CACHE)"
echo "rustup $RUSTUP_VERSION, toolchain $RUST_TOOLCHAIN"
"${podman_run[@]}" run --rm \
  -e DEBIAN_FRONTEND=noninteractive \
  -e RUSTUP_INIT_URL="$RUSTUP_INIT_URL" \
  -e RUSTUP_INIT_SHA256="$RUSTUP_INIT_SHA256" \
  -e RUSTUP_INIT_MAX_BYTES="$RUSTUP_INIT_MAX_BYTES" \
  -e RUST_TOOLCHAIN="$RUST_TOOLCHAIN" \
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

if [ ! -x /cache/cargo/bin/rustup ]; then
  init=/tmp/rustup-init
  echo "Downloading rustup $RUSTUP_INIT_URL"
  curl --proto "=https" --tlsv1.2 -fsSL --connect-timeout 20 --max-time 300 \
    --max-filesize "$RUSTUP_INIT_MAX_BYTES" "$RUSTUP_INIT_URL" -o "$init"
  printf "%s  %s\n" "$RUSTUP_INIT_SHA256" "$init" > "$init.sha256"
  ( cd /tmp && sha256sum -c rustup-init.sha256 >/dev/null ) \
    || { echo "rustup-init checksum mismatch: expected $RUSTUP_INIT_SHA256. Nothing was run." >&2; rm -f "$init" "$init.sha256"; exit 1; }
  chmod 755 "$init"
  "$init" -y --profile minimal --default-toolchain "$RUST_TOOLCHAIN" --no-modify-path
  rm -f "$init" "$init.sha256"
fi

# The cache keeps cargo and rustup between runs; make sure the pinned
# toolchain is installed and is the one the build uses.
. /cache/cargo/env
if ! rustup toolchain list | grep -q "^${RUST_TOOLCHAIN}-"; then
  rustup toolchain install "$RUST_TOOLCHAIN" --profile minimal
fi
rustup toolchain list
rustc +"$RUST_TOOLCHAIN" --version
cargo +"$RUST_TOOLCHAIN" --version

cargo +"$RUST_TOOLCHAIN" build --release --locked --manifest-path app/Cargo.toml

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
