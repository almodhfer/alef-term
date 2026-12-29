#!/bin/sh
# Render the icons the Linux packages install. Run after `cargo build --release`.
set -eu
cd "$(dirname "$0")/.."
cargo build --release --example icon
for s in 48 128 256 512; do
  dir="target/linux/icons/${s}x${s}/apps"
  mkdir -p "$dir"
  ./target/release/examples/icon "$dir/alef-term.png" "$s" >/dev/null
done
