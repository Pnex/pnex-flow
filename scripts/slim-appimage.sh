#!/bin/sh
# Take the system libraries out of an AppImage of `dx bundle`, and give it a loader without FUSE 2.
#
# WebKitGTK starts helper programs from a fixed path of the system. A copy of the library in the
# AppImage does not agree with the helpers of another distribution, so the system must give both.
#
# The loader of `dx` needs `libfuse2`, which the current distributions do not install.
#
#     scripts/slim-appimage.sh FILE.AppImage
set -eu
image=$(realpath "$1")
# `dx` downloaded it to make the AppImage.
linuxdeploy="${XDG_DATA_HOME:-$HOME/.local/share}/.dx/tools/linuxdeploy-$(uname -m).AppImage"
case $(uname -m) in
  x86_64) sum=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d ;;
  aarch64) sum=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444 ;;
esac
work=$(mktemp -d "$image.XXXXXX")
trap 'rm -rf "$work"' EXIT
cd "$work"
curl -fsSL -o runtime "https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-$(uname -m)"
echo "$sum  runtime" | sha256sum -c
"$image" --appimage-extract >/dev/null
find squashfs-root/usr/lib -maxdepth 1 -name '*.so*' -delete
APPIMAGE_EXTRACT_AND_RUN=1 NO_STRIP=true LDAI_RUNTIME_FILE="$work/runtime" OUTPUT="$image" \
  "$linuxdeploy" --appdir squashfs-root --exclude-library '*' --output appimage
