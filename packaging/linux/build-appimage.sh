#!/usr/bin/env bash
# Build streamforge-<version>-linux-<arch>.AppImage from a release binary.
#
#   packaging/linux/build-appimage.sh <binary> <output.AppImage>
#
# Run from the repository root on the oldest Linux the AppImage should
# support (it carries that system's WebKitGTK and GTK). Needs the -dev
# packages CI installs, plus curl and file.
#
# WebKitGTK starts its helper processes (WebKitWebProcess,
# WebKitNetworkProcess) from a directory compiled into libwebkit2gtk, such
# as /usr/lib/x86_64-linux-gnu/webkit2gtk-4.1. So that the bundled helpers
# are used rather than the host's (or none), they are copied to that same
# path inside the AppDir, the libraries' "/usr" is rewritten to "././"
# (same length, so the ELF files keep their layout), and AppRun starts the
# app from inside AppDir/usr, where "././lib/..." then points. This is what
# Tauri's AppImages do.
set -euo pipefail

binary=$1
output=$2
# A relative output path is taken from the repository root.
case "$output" in
    /*) ;;
    *) output="$(pwd)/$output" ;;
esac
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
appdir="$work/AppDir"

case "$(uname -m)" in
    x86_64) arch=x86_64 ;;
    aarch64) arch=aarch64 ;;
    *) echo "unsupported architecture $(uname -m)" >&2; exit 1 ;;
esac

# The tools, pinned to the releases this script was tested with.
tools="$work/tools"
mkdir -p "$tools"
curl -fsSL -o "$tools/linuxdeploy" \
    "https://github.com/linuxdeploy/linuxdeploy/releases/download/1-alpha-20251107-1/linuxdeploy-$arch.AppImage"
curl -fsSL -o "$tools/linuxdeploy-plugin-gtk.sh" \
    "https://raw.githubusercontent.com/linuxdeploy/linuxdeploy-plugin-gtk/7a3fbc31a9e5075073ff8790f26effbac5f84453/linuxdeploy-plugin-gtk.sh"
chmod +x "$tools/linuxdeploy" "$tools/linuxdeploy-plugin-gtk.sh"
# No FUSE needed (CI containers and WSL have none).
export APPIMAGE_EXTRACT_AND_RUN=1
export PATH="$tools:$PATH"

# The app, its desktop entry and icon.
install -Dm755 "$binary" "$appdir/usr/bin/streamforge"
install -Dm644 packaging/linux/streamforge.desktop \
    "$appdir/usr/share/applications/streamforge.desktop"
install -Dm644 assets/taskbar-icon.png \
    "$appdir/usr/share/icons/hicolor/256x256/apps/streamforge.png"
install -Dm644 -t "$appdir/usr/share/doc/streamforge" \
    README.md THIRD-PARTY-NOTICES.md LICENSE-MIT LICENSE-APACHE

# WebKit's helpers, at the same path as on this system.
webkit_dir=$(pkg-config --variable=libdir webkit2gtk-4.1)/webkit2gtk-4.1
for helper in WebKitWebProcess WebKitNetworkProcess \
    injected-bundle/libwebkit2gtkinjectedbundle.so; do
    install -Dm755 "$webkit_dir/$helper" "$appdir$webkit_dir/$helper"
done

# Start from inside usr/, for the "././" paths (see the top).
cat > "$appdir/AppRun" <<'EOF'
#!/bin/sh
here=$(dirname "$(readlink -f "$0")")
cd "$here/usr" || exit 1
exec "$here/usr/bin/streamforge" "$@"
EOF
chmod +x "$appdir/AppRun"

# Copy the libraries the app and the helpers need (GTK 3 with its modules,
# themes and schemas through the gtk plugin).
export DEPLOY_GTK_VERSION=3
linuxdeploy --appdir "$appdir" --plugin gtk \
    --executable "$appdir/usr/bin/streamforge" \
    --executable "$appdir$webkit_dir/WebKitWebProcess" \
    --executable "$appdir$webkit_dir/WebKitNetworkProcess" \
    --library "$appdir$webkit_dir/injected-bundle/libwebkit2gtkinjectedbundle.so" \
    --desktop-file "$appdir/usr/share/applications/streamforge.desktop" \
    --icon-file "$appdir/usr/share/icons/hicolor/256x256/apps/streamforge.png"

find "$appdir"/usr/lib* -name 'libwebkit*' -type f -exec sed -i -e 's|/usr|././|g' '{}' +

# Pack it.
OUTPUT="$output" linuxdeploy --appdir "$appdir" --output appimage
echo "built $output"
