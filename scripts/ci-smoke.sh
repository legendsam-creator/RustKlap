#!/usr/bin/env bash
set -euo pipefail

tmp_dir="$(mktemp -d)"
trap 'rm -rf "$tmp_dir"' EXIT

ffmpeg -hide_banner -loglevel error \
  -f lavfi -i "testsrc2=size=640x360:rate=24" \
  -f lavfi -i "sine=frequency=440:sample_rate=44100" \
  -t 20 -c:v libx264 -preset ultrafast -pix_fmt yuv420p \
  -c:a aac -shortest "$tmp_dir/source.mp4"

cat > "$tmp_dir/source.srt" <<'SRT'
1
00:00:00,000 --> 00:00:03,000
Why does this important trick work?

2
00:00:03,000 --> 00:00:06,000
Here are three simple steps to learn.

3
00:00:06,000 --> 00:00:09,000
The surprising result is better than expected.

4
00:00:09,000 --> 00:00:12,000
This is the reason it works.
SRT

cargo run --release -- "$tmp_dir/source.mp4" \
  --transcript "$tmp_dir/source.srt" \
  --count 1 --min-seconds 10 --max-seconds 12 \
  --out "$tmp_dir/output"

clip="$tmp_dir/output/clip_01.mp4"
test -s "$clip"
test -s "$tmp_dir/output/captions_01.srt"
test -s "$tmp_dir/output/manifest.csv"
ffprobe -v error -show_entries format=duration -of csv=p=0 "$clip" >/dev/null

echo "RustKlap media smoke test passed."
