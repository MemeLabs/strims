#!/usr/bin/env bash
# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only

# setup-emulator.sh: installs a pinned Android emulator on an x86_64 Ubuntu
# 24.04 host with KVM, and makes the "phone" virtual device, whose screen is
# the storybook's portrait frame (390x844) at 3x. Then:
#
#   ~/android-sdk/emulator/emulator -avd phone -no-window -no-audio \
#     -gpu swiftshader_indirect
#
# On EC2, take an Intel type with nested virtualization (m8i, c8i) and launch
# it with --cpu-options NestedVirtualization=enabled.
#
# Running it accepts the Android SDK licence:
# https://developer.android.com/studio/terms
set -euo pipefail

sdk=${ANDROID_HOME:-$HOME/android-sdk}
avds=${ANDROID_AVD_HOME:-$HOME/.android/avd}
image=system-images/android-36/google_apis
repo=https://dl.google.com/android/repository

if [[ $(uname -s)-$(uname -m) != Linux-x86_64 ]]; then
  echo "setup-emulator: no pinned build for $(uname -s) $(uname -m)" >&2
  exit 1
fi
if [[ ! -e /dev/kvm ]]; then
  echo "setup-emulator: no /dev/kvm; the emulator needs it" >&2
  exit 1
fi

sudo apt-get -o DPkg::Lock::Timeout=120 update -q
sudo DEBIAN_FRONTEND=noninteractive apt-get -o DPkg::Lock::Timeout=120 install -yq --no-install-recommends \
  ca-certificates curl unzip libasound2t64 libdbus-1-3 libgl1 libnss3 \
  libpulse0 libx11-xcb1 libxcomposite1 libxcursor1 libxdamage1 libxi6 \
  libxkbcommon0 libxkbfile1 libxrandr2 libxtst6
sudo usermod -aG kvm "$(id -un)"

mkdir -p "$sdk/platforms"
tmp=$(mktemp -d "$sdk/.setup.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

# fetch URL_PATH SHA256 DIR DEST: unpacks the archive's DIR as DEST, unless
# DEST already holds that archive.
fetch() {
  local path=$1 sum=$2 dir=$3 dest=$sdk/$4
  local work=$tmp/$dir
  [[ $(cat "$dest/.sha256" 2>/dev/null) == "$sum" ]] && return
  mkdir -p "$work" "$(dirname "$dest")"
  curl -fsSL --retry 3 -o "$work.zip" "$repo/$path"
  echo "$sum  $work.zip" | sha256sum -c --quiet -
  unzip -q "$work.zip" -d "$work"
  echo "$sum" >"$work/$dir/.sha256"
  rm -rf "$dest"
  mv "$work/$dir" "$dest"
}

# platform-tools 37.0.3, emulator 37.3.10, Android 16 (API 36) image r07.
pids=()
fetch platform-tools_r37.0.3-linux.zip \
  214548146cadb2ca3508143d8a1d4be4c59de5bb837253e3ede89ed74cf450d1 \
  platform-tools platform-tools &
pids+=($!)
fetch emulator-linux_x64-16970787.zip \
  a4405349d8a9c52136ab7861e5331dc40e85574bd91cb8889a298a2ff4c52e26 \
  emulator emulator &
pids+=($!)
fetch sys-img/google_apis/x86_64-36_r07.zip \
  b1bb0769d0bed7698e61f203d7dc9bf6e7c37cd01a39d0d8788a11186bc78160 \
  x86_64 "$image/x86_64" &
pids+=($!)
for pid in "${pids[@]}"; do wait "$pid"; done

if [[ ! -e $avds/phone.ini ]]; then
  mkdir -p "$avds/phone.avd"
  cat >"$avds/phone.avd/config.ini" <<INI
AvdId=phone
abi.type=x86_64
disk.dataPartition.size=6G
hw.cpu.arch=x86_64
hw.cpu.ncore=4
hw.gpu.enabled=yes
hw.keyboard=no
hw.lcd.density=480
hw.lcd.height=2532
hw.lcd.width=1170
hw.mainKeys=no
hw.ramSize=4096
image.sysdir.1=$image/x86_64/
tag.id=google_apis
INI
  cat >"$avds/phone.ini" <<INI
avd.ini.encoding=UTF-8
path=$avds/phone.avd
target=android-36
INI
fi
echo "$sdk/emulator/emulator"
