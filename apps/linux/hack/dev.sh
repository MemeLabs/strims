#!/usr/bin/env bash
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
#
# Runs a command in the Linux app's build and test image (Dockerfile), from
# apps/linux, with a virtual display and the host's Rust toolchain:
#
#   hack/dev.sh cargo build
#   hack/dev.sh cargo test
#   hack/dev.sh cargo run --bin strims-storybook -- --shoot target/stories
#
# The container has no network once its dependencies are fetched unless
# NETWORK is set (NETWORK=bridge).
set -euo pipefail
app=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
root=$(cd "$app/../.." && pwd)
image=strims-linux-ui:latest
if [ -z "$(docker images -q "$image")" ]; then
  docker build -t "$image" "$app/hack"
fi
cargo_home=${CARGO_HOME:-$HOME/.cargo}
rustup_home=${RUSTUP_HOME:-$HOME/.rustup}
mkdir -p "$cargo_home/registry" "$cargo_home/git" "$app/target/home"
exec docker run --rm --init \
  --network "${NETWORK:-none}" \
  --user "$(id -u):$(id -g)" \
  -v "$root:$root" \
  -v "$cargo_home/registry:$cargo_home/registry" \
  -v "$cargo_home/git:$cargo_home/git" \
  -v "$cargo_home/bin:$cargo_home/bin:ro" \
  -v "$rustup_home:$rustup_home:ro" \
  -e CARGO_HOME="$cargo_home" -e RUSTUP_HOME="$rustup_home" \
  -e PATH="$cargo_home/bin:/usr/local/bin:/usr/bin:/bin" \
  -e HOME="$app/target/home" \
  -e XDG_RUNTIME_DIR=/tmp/runtime \
  -e GDK_BACKEND=x11 -e GSK_RENDERER=cairo -e LIBGL_ALWAYS_SOFTWARE=1 \
  -e GTK_A11Y=none -e NO_AT_BRIDGE=1 -e GSETTINGS_BACKEND=memory \
  -e RUST_LOG -e CARGO_INCREMENTAL \
  -w "$app" "$image" \
  sh -c 'mkdir -p -m 700 /tmp/runtime && exec xvfb-run -a -s "-screen 0 1600x1100x24" "$@"' sh "$@"
