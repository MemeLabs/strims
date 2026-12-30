# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
#
# The Linux app's build and headless test image (dev.sh): GTK's, GStreamer's
# and WebKitGTK's headers, and a virtual display. The Rust toolchain is mounted
# from the host, so the base matches the host's glibc.
FROM ubuntu:26.04
RUN apt-get update \
 && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    build-essential pkg-config ca-certificates \
    libgtk-4-dev libadwaita-1-dev \
    libwebkitgtk-6.0-dev \
    libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
    gstreamer1.0-tools gstreamer1.0-gtk4 gstreamer1.0-plugins-base gstreamer1.0-plugins-good \
    gstreamer1.0-plugins-bad gstreamer1.0-libav ffmpeg \
    adwaita-icon-theme librsvg2-common fonts-cantarell fonts-noto-color-emoji fonts-dejavu-core \
    xvfb openbox xauth xdotool x11-utils imagemagick dbus dbus-x11 at-spi2-core \
    desktop-file-utils appstream \
 && rm -rf /var/lib/apt/lists/*
# WebKit's sandbox needs user namespaces, which a container has none of. Here
# it shows only the stories' and tests' own pages.
ENV WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1
