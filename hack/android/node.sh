#!/usr/bin/env bash
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only

# node.sh: the node in the Android app (crates/strims-mobile).
#
#   hack/android/node.sh lib DIR    builds it for phones, as DIR/<abi>/; the
#                                   app's Gradle build runs this
#   hack/android/node.sh host DIR   builds it for this machine, for the app's
#                                   tests, into DIR
#   hack/android/node.sh bindings   writes its Kotlin side into the app, after
#                                   a change to what the crate exports
#
# `lib` needs Rust's Android target (rustup target add aarch64-linux-android)
# and the NDK, the newest in $ANDROID_HOME/ndk or $ANDROID_NDK_HOME.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
target=aarch64-linux-android
abi=arm64-v8a
api=28 # the app's minSdk

lib() {
  local out ndk bin env
  out=$(realpath -m "$1")
  ndk=${ANDROID_NDK_HOME:-$(printf '%s\n' "${ANDROID_HOME:?}"/ndk/* | sort -V | tail -1)}
  bin=$(echo "$ndk"/toolchains/llvm/prebuilt/*/bin)
  if [[ ! -x $bin/$target$api-clang ]]; then
    echo "node.sh: no NDK in $ndk" >&2
    exit 1
  fi
  env=${target//-/_}
  export "CC_$env=$bin/$target$api-clang" "AR_$env=$bin/llvm-ar"
  export "CARGO_TARGET_${env^^}_LINKER=$bin/$target$api-clang"
  cd "$root"
  cargo rustc -p strims-mobile --lib --crate-type cdylib --profile release-mobile --target $target
  mkdir -p "$out/$abi"
  cp "${CARGO_TARGET_DIR:-target}/$target/release-mobile/libstrims_mobile.so" "$out/$abi/"
}

host() {
  cd "$root"
  cargo build -p strims-mobile --lib
  mkdir -p "$1"
  cp "${CARGO_TARGET_DIR:-target}/debug/libstrims_mobile.so" "$1/"
}

bindings() {
  cd "$root"
  cargo build -p strims-mobile --lib
  cargo run -q -p strims-mobile --features bindgen --bin uniffi-bindgen -- generate \
    --no-format --config crates/strims-mobile/uniffi.toml --language kotlin --out-dir apps/android/app/src/main/java \
    "${CARGO_TARGET_DIR:-target}/debug/libstrims_mobile.so"
}

case "${1-}" in
lib) lib "${2:?usage: node.sh lib DIR}" ;;
host) host "$(realpath -m "${2:?usage: node.sh host DIR}")" ;;
bindings) bindings ;;
*)
  sed -n '5,15s/^# \{0,1\}//p' "${BASH_SOURCE[0]}" >&2
  exit 2
  ;;
esac
