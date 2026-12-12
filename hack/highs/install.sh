#!/usr/bin/env bash
# Installs the pinned HiGHS solver into target/tools and prints its path.
set -euo pipefail

version=1.16.1
case "$(uname -s)-$(uname -m)" in
Linux-x86_64) arch=x86_64 sum=c642f5d8115eed942be9a94f625eef05469a36a7bb93aeb7fb428a55bd906f5f ;;
Linux-aarch64) arch=aarch64 sum=7a23faa7f65e3b0cbb48e07718a72f73cf369c13cdb5e3fbab3dadd1c2417e72 ;;
*)
	echo "highs: no pinned build for $(uname -s) $(uname -m)" >&2
	exit 1
	;;
esac

root=$(cd "$(git rev-parse --path-format=absolute --git-common-dir)/.." && pwd)
dest=$root/target/tools/highs-$version
if [[ -x $dest/bin/highs ]]; then
	echo "$dest/bin/highs"
	exit 0
fi

name=highs-$version-$arch-linux-gnu-static-mit.tar.gz
tmp=$(mktemp -d "$root/target/tools/.highs.XXXXXX" 2>/dev/null || { mkdir -p "$root/target/tools" && mktemp -d "$root/target/tools/.highs.XXXXXX"; })
trap 'rm -rf "$tmp"' EXIT
curl -fsSL -o "$tmp/$name" "https://github.com/ERGO-Code/HiGHS/releases/download/v$version/$name"
echo "$sum  $tmp/$name" | sha256sum -c --quiet -
mkdir -p "$tmp/x"
tar xzf "$tmp/$name" -C "$tmp/x" bin/highs
mkdir -p "$dest/bin"
mv "$tmp/x/bin/highs" "$dest/bin/highs"
echo "$dest/bin/highs"
