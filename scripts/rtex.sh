#!/bin/sh
# The rtex release the app pins (src/engine/download.rs) with the patches in patches/rtex, built
# for this Mac. Prints the folder to give scripts/dmg.sh as $RTEX_RELEASE.
set -e
cd "$(dirname "$0")/.."
app=$PWD
tag=$(sed -n 's/^const RTEX_TAG: &str = "\(.*\)";/\1/p' src/engine/download.rs)
case $(uname -m) in
  arm64) target=aarch64-apple-darwin ;;
  *) target=x86_64-apple-darwin ;;
esac
src=target/rtex-src
rm -rf "$src"
git clone -q --depth 1 --branch "$tag" https://github.com/HenryXiaoYang/realtime-tex.git "$src"
cd "$src"
git apply --whitespace=nowarn "$app"/patches/rtex/*.patch
# its own target folder, whatever this build's is
CARGO_TARGET_DIR=target cargo build --profile dist --locked --target "$target" -p rtex-cli -p rtex-core >&2
./scripts/package.sh "$target" >&2
ls -d "$PWD"/dist/rtex-*-"$target"
