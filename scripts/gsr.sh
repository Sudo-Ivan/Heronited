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
meson setup "$SRC" "$SRC/build" --prefix="$PREFIX" --buildtype=release \
  -Dsystemd=false -Dcapabilities=false -Dnvidia_suspend_fix=false
meson compile -C "$SRC/build"
meson install -C "$SRC/build"
