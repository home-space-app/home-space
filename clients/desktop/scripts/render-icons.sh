#!/usr/bin/env bash
# Renders packaging/home-space.svg to the PNG sizes of the freedesktop hicolor icon theme, in
# packaging/icons/hicolor/<size>x<size>/apps/home-space.png (the same layout as
# /usr/share/icons/hicolor). Desktop environments pick the closest size they need; KDE, for one,
# shows the generic icon in its panels and menus when only 256x256 is there.
#
# Needs rsvg-convert (librsvg: brew install librsvg, apt install librsvg2-bin).
# The deb/rpm assets in desktop/Cargo.toml and the Flatpak manifest list these sizes.
#
# It also renders packaging/home-space-menubar.svg, the house alone, to
# packaging/icons/menubar/home-space{,@2x}.png: the macOS menu bar icon (src/tray.rs), 18pt.
set -euo pipefail

sizes=(16 22 24 32 48 64 128 256 512)

packaging=$(cd "$(dirname "${BASH_SOURCE[0]}")/../packaging" && pwd)
command -v rsvg-convert >/dev/null || { echo "rsvg-convert is not installed" >&2; exit 1; }

for size in "${sizes[@]}"; do
    dir=$packaging/icons/hicolor/${size}x${size}/apps
    mkdir -p "$dir"
    rsvg-convert -w "$size" -h "$size" "$packaging/home-space.svg" -o "$dir/home-space.png"
    echo "$dir/home-space.png"
done

menubar=$packaging/icons/menubar
mkdir -p "$menubar"
rsvg-convert -w 18 -h 18 "$packaging/home-space-menubar.svg" -o "$menubar/home-space.png"
rsvg-convert -w 36 -h 36 "$packaging/home-space-menubar.svg" -o "$menubar/home-space@2x.png"
echo "$menubar/home-space.png"
echo "$menubar/home-space@2x.png"
