#!/usr/bin/env bash
# Builds gpu-screen-recorder into the prefix given as the first argument.
# Tag 6.1.7 is pinned to a commit. A clone that does not match is not built.
set -euo pipefail
PREFIX=${1:?prefix}
TAG=6.1.7
COMMIT=1d4946a16139b446e6308f741e9ba99f2ed5b3a7
SRC=$(mktemp -d)
trap 'rm -rf "$SRC"' EXIT
git clone --depth 1 --branch "$TAG" https://repo.dec05eba.com/gpu-screen-recorder "$SRC"
got=$(git -C "$SRC" rev-parse HEAD)
if [[ $got != "$COMMIT" ]]; then
  echo "gsr.sh: tag $TAG is $got, expected $COMMIT" >&2
  exit 1
fi
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
patch -d "$SRC" -p1 < "$ROOT/packaging/flatpak/gsr-cuda-array.patch"
patch -d "$SRC" -p1 < "$ROOT/packaging/gsr-static-ffmpeg-library-path.patch"
VK_TAG=vulkan-sdk-1.4.321.0
VK_COMMIT=2cd90f9d20df57eac214c148f3aed885372ddcfe
git clone --depth 1 --branch "$VK_TAG" https://github.com/KhronosGroup/Vulkan-Headers.git "$SRC/vulkan-headers-src"
got=$(git -C "$SRC/vulkan-headers-src" rev-parse HEAD)
if [[ $got != "$VK_COMMIT" ]]; then
  echo "gsr.sh: Vulkan-Headers $VK_TAG is $got, expected $VK_COMMIT" >&2
  exit 1
fi
cmake -S "$SRC/vulkan-headers-src" -B "$SRC/vulkan-headers-build" -DCMAKE_INSTALL_PREFIX="$SRC/vulkan-prefix" -DCMAKE_BUILD_TYPE=Release
cmake --install "$SRC/vulkan-headers-build"
mkdir -p "$SRC/vulkan-prefix/lib/pkgconfig"
cat > "$SRC/vulkan-prefix/lib/pkgconfig/vulkan.pc" <<EOF
prefix=$SRC/vulkan-prefix
includedir=\${prefix}/include

Name: Vulkan-Loader
Description: Vulkan headers used at build time
Version: 1.4.321
Cflags: -I\${includedir}
Libs:
EOF
export PKG_CONFIG_PATH="$SRC/vulkan-prefix/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
export CPATH="$SRC/vulkan-prefix/include${CPATH:+:$CPATH}"
meson setup "$SRC" "$SRC/build" --prefix="$PREFIX" --buildtype=release \
  -Dsystemd=false -Dcapabilities=false -Dnvidia_suspend_fix=false -Dffmpeg_static=true
meson compile -C "$SRC/build"
meson install -C "$SRC/build"
