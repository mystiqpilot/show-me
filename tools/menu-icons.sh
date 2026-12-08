#!/bin/bash
# Cuts the menu's icon font, assets/fonts/phosphor-menu.ttf, out of Phosphor's
# regular font (MIT; the npm package @phosphor-icons/web has it as
# src/regular/Phosphor.ttf), keeping only the glyphs src/icons.rs names.
# Needs fonttools (pyftsubset). The result is committed, so a build needs neither.
#
#   tools/menu-icons.sh path/to/Phosphor.ttf
root="$(cd "$(dirname "$0")/.." && pwd)"
src="$1"
[ -f "$src" ] || { echo "usage: $0 path/to/Phosphor.ttf" >&2; exit 2; }
codes="$(grep -oE "'\\\\u\{[0-9a-f]+\}'" "$root/src/icons.rs" | grep -oE '[0-9a-f]{4,}' | sort -u | sed 's/^/U+/' | paste -sd, -)"
[ -n "$codes" ] || { echo "no icons found in src/icons.rs" >&2; exit 1; }
pyftsubset "$src" --unicodes="$codes" --layout-features='' --no-hinting \
  --output-file="$root/assets/fonts/phosphor-menu.ttf" || exit 1
echo "$(echo "$codes" | tr ',' '\n' | wc -l) icons: $codes"
ls -l "$root/assets/fonts/phosphor-menu.ttf"
