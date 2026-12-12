#!/bin/sh
# Writes Weft's demo screens as PNGs (made-up data) into target/shots, or the folder given.
set -e
cd "$(dirname "$0")/.."
OUT=$(cd "$(dirname "${1:-target/shots}")" 2>/dev/null && pwd)/$(basename "${1:-target/shots}") || OUT=$PWD/target/shots
CHROME=${CHROME:-"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"}
cargo build --release --quiet
rm -rf "$OUT" && mkdir -p "$OUT"
./target/release/rexo --demo-html "$OUT" >/dev/null
for f in "$OUT"/*.html; do
  n=$(basename "$f" .html)
  case "$n" in
    compact) S=640,606 ;;
    agents|agent-prs|new-mission) S=1215,710 ;;
    repo-error) S=572,435 ;;
    help-small|draft-saved) S=640,435 ;;
    *narrow|blank) S=880,540 ;;
    *) S=1300,710 ;;
  esac
  "$CHROME" --headless=new --disable-gpu --hide-scrollbars --user-data-dir="$OUT/.chrome/$n" \
    --force-device-scale-factor=2 --window-size=$S --screenshot="$OUT/$n.png" "file://$f" >/dev/null 2>&1
done
rm -rf "$OUT/.chrome"
ls "$OUT"/*.png
