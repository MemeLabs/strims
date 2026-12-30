#!/usr/bin/env bash
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
#
# Builds the app and installs it, its icons and its desktop entry under
# PREFIX (~/.local).
set -euo pipefail
app=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
prefix=${PREFIX:-$HOME/.local}
id=gg.strims.Strims
packages=(
  build-essential pkg-config libgtk-4-dev libadwaita-1-dev libwebkitgtk-6.0-dev
  libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev
  gstreamer1.0-gtk4 gstreamer1.0-plugins-base gstreamer1.0-plugins-good
  gstreamer1.0-plugins-bad gstreamer1.0-libav gstreamer1.0-pipewire
)
if ! pkg-config --exists gtk4 libadwaita-1 webkitgtk-6.0 gstreamer-app-1.0 2>/dev/null; then
  echo "Building needs GTK's, WebKitGTK's and GStreamer's headers. On Ubuntu:" >&2
  echo "  sudo apt install ${packages[*]}" >&2
  exit 1
fi
cd "$app"
STRIMS_REVISION=$(git rev-parse --short=7 HEAD)
export STRIMS_REVISION
cargo build --release --bin strims
install -D "${CARGO_TARGET_DIR:-target}/release/strims" "$prefix/bin/strims"
install -Dm644 "data/$id.desktop" "$prefix/share/applications/$id.desktop"
# So that strims:// links open it.
update-desktop-database "$prefix/share/applications" || true
for size in 96 128 192 256 512; do
  install -Dm644 "../../assets/icons/icon_${size}x$size.png" \
    "$prefix/share/icons/hicolor/${size}x$size/apps/$id.png"
done
