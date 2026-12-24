#!/usr/bin/env bash
# Installs Fenstr for the current user (no sudo): the release binary in ~/.local/bin,
# built from source or taken from a release tarball,
# the desktop entry and the icons under ~/.local/share. `--uninstall` removes them.
set -euo pipefail
cd "$(dirname "$0")/.."

bin_dir="${XDG_BIN_HOME:-$HOME/.local/bin}"
data_dir="${XDG_DATA_HOME:-$HOME/.local/share}"
apps="$data_dir/applications"
icons="$data_dir/icons/hicolor"
sizes="16 24 32 48 64 128 256 512"

refresh() {
    update-desktop-database -q "$apps" 2>/dev/null || true
    gtk-update-icon-cache -q -t -f "$icons" 2>/dev/null || true
}

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$bin_dir/fenstr" "$apps/fenstr.desktop" "$icons/scalable/apps/fenstr.svg"
    for s in $sizes; do
        rm -f "$icons/${s}x${s}/apps/fenstr.png"
    done
    refresh
    echo "Fenstr removed (your settings in ~/.config/fenstr are kept)."
    exit 0
fi

# From a source checkout, build; from a release tarball, the binary is next to us.
if [ -f Cargo.toml ]; then
    cargo build --release
    binary=target/release/fenstr
else
    binary=fenstr
fi
# `install` replaces the file instead of writing into it: safe while Fenstr runs.
install -Dm755 "$binary" "$bin_dir/fenstr"
mkdir -p "$apps"
sed "s|^Exec=.*|Exec=$bin_dir/fenstr|" assets/fenstr.desktop >"$apps/fenstr.desktop"
install -Dm644 assets/logo/fenstr.svg "$icons/scalable/apps/fenstr.svg"
for s in $sizes; do
    # 32 px and below use the solid variant (assets/logo/fenstr-small.svg).
    install -Dm644 "assets/logo/png/fenstr-$s.png" "$icons/${s}x${s}/apps/fenstr.png"
done
refresh
echo "Fenstr installed: $bin_dir/fenstr (in the app grid as \"Fenstr\")."
