#!/bin/sh
# Writes mission control's demo screens as PNGs (made-up data) into target/shots, or the folder given.
set -e
cd "$(dirname "$0")/.."
OUT=$(cd "$(dirname "${1:-target/shots}")" 2>/dev/null && pwd)/$(basename "${1:-target/shots}") || OUT=$PWD/target/shots
CHROME=${CHROME:-"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"}
cargo build --release --quiet
rm -rf "$OUT" && mkdir -p "$OUT"
./target/release/rexo --demo-html "$OUT" >/dev/null
for f in "$OUT"/*.html; do
  n=$(basename "$f" .html)
  if [ "$n" = narrow ]; then S=640,606; else S=1300,710; fi
  "$CHROME" --headless=new --disable-gpu --hide-scrollbars --user-data-dir="$OUT/.chrome" \
    --force-device-scale-factor=2 --window-size=$S --screenshot="$OUT/$n.png" "file://$f" >/dev/null 2>&1
done
rm -rf "$OUT/.chrome"
ls "$OUT"/*.png
