#!/bin/sh
# A stand-in for libasound to link the desktop app for Linux against (ADR-098):
# the names of its functions, no code. So the release needs no library of the
# build machine, for either processor, and stays the same byte for byte. On
# the user's computer the loader takes the real libasound.so.2.
# Prints the folder for PKG_CONFIG_PATH. Usage: scripts/alsa-stub.sh <zig target>
set -eu
cd "$(dirname "$0")/.."
target=$1
out=$PWD/target/alsa-stub/$target
mkdir -p "$out"
sys=$(cargo metadata --format-version 1 --locked --filter-platform "${target%%-*}-unknown-linux-gnu" |
    tr ',' '\n' | sed -n 's|^"manifest_path":"\(.*/alsa-sys-[^/]*\)/Cargo.toml"$|\1|p' | head -n 1)
[ -n "$sys" ] || { echo "alsa-stub: no alsa-sys in Cargo.lock" >&2; exit 1; }
sed -n 's/^ *pub fn \(snd_[a-z0-9_]*\).*/void \1(void) {}/p' "$sys/src/generated.rs" | sort -u > "$out/stub.c"
[ -s "$out/stub.c" ] || { echo "alsa-stub: no functions found" >&2; exit 1; }
${ZIG:-zig} cc -target "$target" -shared -nostdlib -Wl,-soname,libasound.so.2 -o "$out/libasound.so" "$out/stub.c"
cat > "$out/alsa.pc" <<PC
Name: alsa
Description: names only, see scripts/alsa-stub.sh
Version: 1.2.0
Libs: -L$out -lasound
PC
echo "$out"
