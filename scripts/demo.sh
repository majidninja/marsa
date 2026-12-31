#!/bin/sh
# Make the moving picture at the top of the README (docs/images/demo.gif):
# the window is drawn offscreen frame by frame, as in scripts/screenshots.sh,
# and ffmpeg puts the frames together. Needs ffmpeg and a Vulkan or GL driver;
# a software one (Mesa lavapipe/llvmpipe) works without a display.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-$root/docs/images/demo.gif}
frames=$root/target/demo
rm -rf "$frames"
mkdir -p "$frames"
cd "$root"
env -u DISPLAY -u WAYLAND_DISPLAY \
XDG_CONFIG_HOME="$root/crates/wharfterm/screenshots/config" \
XDG_DATA_HOME="$frames/data" \
WHARFTERM_DEMO="$frames" \
    cargo test -p wharfterm --bin wharfterm demo_frames -- --ignored --nocapture
# One palette for the whole picture (dark and light scenes both count), and
# only the changed part of each frame.
ffmpeg -loglevel error -y -f concat -i "$frames/frames.txt" -filter_complex \
    "split[a][b];[a]palettegen=stats_mode=full[p];[b][p]paletteuse=dither=none:diff_mode=rectangle" \
    -fps_mode vfr "$out"
echo "wrote $out"
