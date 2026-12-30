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
cd "$app"
cargo build --release --bin strims
install -D "${CARGO_TARGET_DIR:-target}/release/strims" "$prefix/bin/strims"
install -Dm644 "data/$id.desktop" "$prefix/share/applications/$id.desktop"
for size in 96 128 192 256 512; do
  install -Dm644 "../../assets/icons/icon_${size}x$size.png" \
    "$prefix/share/icons/hicolor/${size}x$size/apps/$id.png"
done
