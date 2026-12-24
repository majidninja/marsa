#!/bin/sh
# Draw the window offscreen into PNGs (default: target/screenshots), with the
# sample sessions from crates/marsa/screenshots/config. Needs a Vulkan or GL
# driver; a software one (Mesa lavapipe/llvmpipe) works without a display.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-$root/target/screenshots}
mkdir -p "$out"
cd "$root"
env -u DISPLAY -u WAYLAND_DISPLAY \
XDG_CONFIG_HOME="$root/crates/marsa/screenshots/config" \
XDG_DATA_HOME="$out/data" \
MARSA_SCREENSHOTS="$out" \
    cargo test -p marsa --bin marsa screenshots -- --ignored --nocapture
