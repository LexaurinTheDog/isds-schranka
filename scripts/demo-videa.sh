#!/usr/bin/env bash
# Vyrobí předváděcí videa do README z ukázkových dat (bez sítě, bez Klíčenky).
# Potřebuje Rust a ffmpeg. Volitelně ISDS_DEMO_ONLY=04-nova-zprava,06-otevreni-zfo
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
cargo run --release --features demo -- --demo "$tmp"
out=docs/video
mkdir -p "$out"
for v in "$tmp"/0*.mp4; do
  n=$(basename "$v" .mp4)
  cp "$v" "$out/$n.mp4"
  ffmpeg -loglevel error -y -i "$v" -vf "fps=12,scale=860:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=128:stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle" "$out/$n.gif"
done
ls "$out"/0*.mp4 | sed "s|^|file '$PWD/|;s|$|'|" > "$tmp/list.txt"
ffmpeg -loglevel error -y -f concat -safe 0 -i "$tmp/list.txt" -c copy "$out/predstaveni.mp4"
echo "Hotovo: $out (kontrolní snímky v $tmp/keyframes)"
