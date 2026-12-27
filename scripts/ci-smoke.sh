#!/usr/bin/env bash
set -euo pipefail

tmp_dir="$(mktemp -d)"
server_pid=""
trace_file="$tmp_dir/smoke.trace"
exec 9>"$trace_file"
export BASH_XTRACEFD=9
set -x
cleanup() {
  local exit_status=$?
  if [[ "$exit_status" -ne 0 ]]; then
    echo "---- RustKlap smoke trace (last 120 lines) ----"
    tail -n 120 "$trace_file" || true
    if [[ -f "$tmp_dir/server.log" ]]; then
      echo "---- RustKlap server log (last 80 lines) ----"
      tail -n 80 "$tmp_dir/server.log" || true
    fi
  fi
  if [[ -n "$server_pid" ]]; then
    kill "$server_pid" 2>/dev/null || true
    wait "$server_pid" 2>/dev/null || true
  fi
  rm -rf "$tmp_dir"
}
trap cleanup EXIT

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

cargo run --release --locked -- "$tmp_dir/source.mp4" \
  --transcript "$tmp_dir/source.srt" \
  --count 1 --min-seconds 10 --max-seconds 12 \
  --caption-style punchy --focus-x 58 --quality light \
  --prompt "surprising result" \
  --hook-title "The big reveal" \
  --scene-aware \
  --speaker-aware \
  --out "$tmp_dir/cli-output" >"$tmp_dir/speaker-aware-cli.log" 2>&1

grep -q '\[speaker-framing\]' "$tmp_dir/speaker-aware-cli.log"
clip="$tmp_dir/cli-output/clip_01.mp4"
test -s "$clip"
test -s "$tmp_dir/cli-output/captions_01.srt"
test -s "$tmp_dir/cli-output/captions_01.ass"
grep -Fq '{\kf' "$tmp_dir/cli-output/captions_01.ass"
grep -q 'Style: Hook' "$tmp_dir/cli-output/captions_01.ass"
grep -q 'The big reveal' "$tmp_dir/cli-output/captions_01.ass"
grep -q 'PlayResX: 720' "$tmp_dir/cli-output/captions_01.ass"
test -s "$tmp_dir/cli-output/manifest.csv"
test "$(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=s=x:p=0 "$clip")" = "720x1280"
ffprobe -v error -show_entries format=duration -of csv=p=0 "$clip" >/dev/null

cargo run --release --locked -- "$tmp_dir/source.mp4" \
  --transcript "$tmp_dir/source.srt" \
  --count 1 --min-seconds 10 --max-seconds 12 \
  --caption-style clean --aspect-ratio 1:1 --quality light \
  --out "$tmp_dir/square-output"
test -s "$tmp_dir/square-output/clip_01.mp4"
test "$(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=s=x:p=0 "$tmp_dir/square-output/clip_01.mp4")" = "720x720"

# Exercise both animated ASS caption presets through real FFmpeg/libass rendering.
for style in pop typewriter; do
  ./target/release/rustklap "$tmp_dir/source.mp4" \
    --transcript "$tmp_dir/source.srt" \
    --count 1 --min-seconds 10 --max-seconds 12 \
    --caption-style "$style" --quality light \
    --out "$tmp_dir/$style-output"
  test -s "$tmp_dir/$style-output/clip_01.mp4"
  ffprobe -v error -show_entries format=duration -of csv=p=0 "$tmp_dir/$style-output/clip_01.mp4" >/dev/null
done
grep -Fq 'fscx125' "$tmp_dir/pop-output/captions_01.ass"
grep -Fq '{\k' "$tmp_dir/typewriter-output/captions_01.ass"
cat > "$tmp_dir/feedback.tsv" <<'FEEDBACK'
good-one	good	solar battery energy
good-two	good	solar battery design
bad-one	bad	celebrity gossip updates
bad-two	bad	football gossip scores
FEEDBACK
cargo run --release --locked -- "$tmp_dir/source.mp4" \
  --transcript "$tmp_dir/source.srt" \
  --count 1 --min-seconds 10 --max-seconds 12 \
  --feedback-file "$tmp_dir/feedback.tsv" \
  --out "$tmp_dir/feedback-output"
test -s "$tmp_dir/feedback-output/clip_01.mp4"

# Verify actual FFmpeg scene-cut detection on a deliberately hard-cut two-scene video.
ffmpeg -hide_banner -loglevel error \
  -f lavfi -i "color=c=black:size=640x360:rate=24:duration=5" \
  -f lavfi -i "color=c=white:size=640x360:rate=24:duration=5" \
  -filter_complex "[0:v][1:v]concat=n=2:v=1:a=0,format=yuv420p[v]" \
  -map "[v]" -an -c:v libx264 -preset ultrafast "$tmp_dir/scene-source.mp4"
cat > "$tmp_dir/scene-source.srt" <<'SRT'
1
00:00:00,000 --> 00:00:02,500
Kwa nini jambo hili hufanya kazi?

2
00:00:02,500 --> 00:00:05,000
Lakini matokeo yanabadilika ghafla.

3
00:00:05,000 --> 00:00:07,500
Hii ndiyo sababu suluhisho linafanya kazi.

4
00:00:07,500 --> 00:00:10,000
Hatimaye tunapata matokeo bora.
SRT
./target/release/rustklap "$tmp_dir/scene-source.mp4" \
  --transcript "$tmp_dir/scene-source.srt" \
  --count 1 --min-seconds 5 --max-seconds 8 \
  --scene-aware --out "$tmp_dir/scene-output" \
  >"$tmp_dir/scene-aware.log" 2>&1
grep -Eq 'Scene-aware scan detected [1-9][0-9]* potential scene boundaries' "$tmp_dir/scene-aware.log"
test -s "$tmp_dir/scene-output/clip_01.mp4"

# Exercise animated captions with real Kiswahili Unicode transcript cues.
for style in pop typewriter; do
  ./target/release/rustklap "$tmp_dir/scene-source.mp4" \
    --transcript "$tmp_dir/scene-source.srt" \
    --count 1 --min-seconds 5 --max-seconds 8 \
    --caption-style "$style" --language sw --quality light \
    --out "$tmp_dir/sw-$style-output"
  test -s "$tmp_dir/sw-$style-output/clip_01.mp4"
  grep -Fq 'Kwa' "$tmp_dir/sw-$style-output/captions_01.ass"
  grep -Fq 'fanya' "$tmp_dir/sw-$style-output/captions_01.ass"
done
grep -Fq 'fscx125' "$tmp_dir/sw-pop-output/captions_01.ass"
grep -Fq '{\\k' "$tmp_dir/sw-typewriter-output/captions_01.ass"


./target/release/rustklap serve --port 18787 --data "$tmp_dir/server-data" >"$tmp_dir/server.log" 2>&1 &
server_pid=$!
ready=0
for _ in $(seq 1 40); do
  if curl -fsS "http://127.0.0.1:18787/api/health" >"$tmp_dir/health.json"; then
    ready=1
    break
  fi
  sleep 0.5
done
if [[ "$ready" != "1" ]]; then
  cat "$tmp_dir/server.log"
  echo "Local studio did not start."
  exit 1
fi

curl -fsS "http://127.0.0.1:18787/" >"$tmp_dir/studio.html"
grep -q "RustKlap Studio" "$tmp_dir/studio.html"
grep -q 'id="uiLanguage"' "$tmp_dir/studio.html"
grep -q 'id="transcriptLanguage"' "$tmp_dir/studio.html"
grep -q 'id="sceneAware"' "$tmp_dir/studio.html"
grep -q 'sequenceCheckbox.checked = !isRevision || isSplit' "$tmp_dir/studio.html"
grep -q 'const transition = sequenceTransition.value;' "$tmp_dir/studio.html"
grep -q 'Crossfade · 0.5 seconds' "$tmp_dir/studio.html"
grep -q 'Tengeneza toleo lililohaririwa' "$tmp_dir/studio.html"
grep -q 'Hariri vipande vya SRT hapa chini' "$tmp_dir/studio.html"
grep -q 'sequenceTransition.value' "$tmp_dir/studio.html"
grep -q 'Create two parts' "$tmp_dir/studio.html"
grep -q 'value="sw">Kiswahili' "$tmp_dir/studio.html"
grep -q 'rustklap-language' "$tmp_dir/studio.html"

curl -fsS -X POST -H "Content-Type: text/plain" \
  --data-binary @"$tmp_dir/source.srt" \
  "http://127.0.0.1:18787/api/transcript?job=ci-smoke" >/dev/null

curl -fsS -X POST -H "Content-Type: application/octet-stream" \
  --data-binary @"$tmp_dir/source.mp4" \
  "http://127.0.0.1:18787/api/process?job=ci-smoke&filename=source.mp4&count=1&min_seconds=10&max_seconds=12&caption_style=punchy&focus_x=58&quality=light&prompt=surprising%20result&face_tracking=true&language=sw&scene_aware=true&hook_title=The%20big%20reveal" \
  >"$tmp_dir/server-result.json"

grep -q "clip_01.mp4" "$tmp_dir/server-result.json"
grep -q '"start_seconds":' "$tmp_dir/server-result.json"
grep -q '"manifest_url":' "$tmp_dir/server-result.json"
grep -q '"prompt_applied":true' "$tmp_dir/server-result.json"
grep -q '"face_tracking_requested":true' "$tmp_dir/server-result.json"
grep -q '"language":"sw"' "$tmp_dir/server-result.json"
curl -fsS -X POST "http://127.0.0.1:18787/api/feedback?job=ci-smoke&clip=clip_01.mp4&rating=good" >"$tmp_dir/feedback-good.json"
grep -q '"rating":"good"' "$tmp_dir/feedback-good.json"
test -s "$tmp_dir/server-data/preferences/feedback.tsv"
curl -fsS -X POST "http://127.0.0.1:18787/api/feedback?job=ci-smoke&clip=clip_01.mp4&rating=bad" >"$tmp_dir/feedback-bad.json"
grep -q '"rating":"bad"' "$tmp_dir/feedback-bad.json"
test "$(grep -c '^ci-smoke-clip-01[[:space:]]' "$tmp_dir/server-data/preferences/feedback.tsv")" = "1"
grep -q '^ci-smoke-clip-01[[:space:]]bad[[:space:]]' "$tmp_dir/server-data/preferences/feedback.tsv"
curl -fsS "http://127.0.0.1:18787/media/ci-smoke/captions_01.ass" -o "$tmp_dir/server-captions.ass"
grep -Fq '{\kf' "$tmp_dir/server-captions.ass"
grep -q 'Style: Hook' "$tmp_dir/server-captions.ass"
grep -q 'The big reveal' "$tmp_dir/server-captions.ass"
grep -q 'PlayResX: 720' "$tmp_dir/server-captions.ass"
curl -fsS "http://127.0.0.1:18787/media/ci-smoke/clip_01.mp4" \
  -o "$tmp_dir/server-clip.mp4"
test -s "$tmp_dir/server-clip.mp4"
test "$(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=s=x:p=0 "$tmp_dir/server-clip.mp4")" = "720x1280"
ffprobe -v error -show_entries format=duration -of csv=p=0 "$tmp_dir/server-clip.mp4" >/dev/null
test -s "$tmp_dir/server-data/jobs/ci-smoke/base_01.mp4"

curl -fsS -X POST -H "Content-Type: text/plain" \
  --data-binary @"$tmp_dir/server-data/jobs/ci-smoke/captions_01.srt" \
  "http://127.0.0.1:18787/api/edit?job=ci-smoke&clip=clip_01.mp4&start_seconds=1&end_seconds=7&caption_style=clean&aspect_ratio=1%3A1&quality=light&focus_x=72&hook_title=Edited%20hook" \
  >"$tmp_dir/edit-result.json"
grep -q "clip_01_edit_01.mp4" "$tmp_dir/edit-result.json"
grep -q '"duration_seconds":6.000' "$tmp_dir/edit-result.json"
test -s "$tmp_dir/server-data/jobs/ci-smoke/captions_01_edit_01.srt"
test -s "$tmp_dir/server-data/jobs/ci-smoke/captions_01_edit_01.ass"
grep -q 'Style: Hook' "$tmp_dir/server-data/jobs/ci-smoke/captions_01_edit_01.ass"
grep -q 'Edited hook' "$tmp_dir/server-data/jobs/ci-smoke/captions_01_edit_01.ass"
curl -fsS "http://127.0.0.1:18787/media/ci-smoke/clip_01_edit_01.mp4" \
  -o "$tmp_dir/server-edited-clip.mp4"
test -s "$tmp_dir/server-edited-clip.mp4"
test "$(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=s=x:p=0 "$tmp_dir/server-edited-clip.mp4")" = "720x720"
grep -q '"aspect_ratio":"1:1"' "$tmp_dir/edit-result.json"
grep -q '"focus_x":72.0' "$tmp_dir/edit-result.json"
edited_duration="$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$tmp_dir/server-edited-clip.mp4")"
awk -v duration="$edited_duration" 'BEGIN { if (duration < 5.8 || duration > 6.2) exit 1 }'

# A square clip must not be concatenated with the vertical source clip.
set +e
printf 'clip_01.mp4\nclip_01_edit_01.mp4\n' | curl -sS -X POST -H "Content-Type: text/plain; charset=utf-8" \
  --data-binary @- \
  "http://127.0.0.1:18787/api/sequence?job=ci-smoke" \
  >"$tmp_dir/sequence-mismatch.json"
mismatch_status=$?
set -e
test "$mismatch_status" -eq 0
grep -q 'Selected clips must use the same output dimensions' "$tmp_dir/sequence-mismatch.json"

# Render a vertical edit with matching dimensions and export the ordered pair.
curl -fsS -X POST -H "Content-Type: text/plain" \
  --data-binary @"$tmp_dir/server-data/jobs/ci-smoke/captions_01.srt" \
  "http://127.0.0.1:18787/api/edit?job=ci-smoke&clip=clip_01.mp4&start_seconds=0&end_seconds=6&caption_style=clean&aspect_ratio=9%3A16&quality=light&focus_x=50&hook_title=Sequence%20intro" \
  >"$tmp_dir/edit-vertical-result.json"
grep -q 'clip_01_edit_02.mp4' "$tmp_dir/edit-vertical-result.json"
test "$(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=s=x:p=0 "$tmp_dir/server-data/jobs/ci-smoke/clip_01_edit_02.mp4")" = "720x1280"

hardcut_http_code="$(curl -sS -o "$tmp_dir/sequence-result.json" -w '%{http_code}' -X POST -H "Content-Type: text/plain; charset=utf-8" \
  --data-binary @- \
  "http://127.0.0.1:18787/api/sequence?job=ci-smoke" \
  <<<"clip_01.mp4
clip_01_edit_02.mp4" || true)"
if [[ "$hardcut_http_code" != "200" ]]; then
  echo "Hard-cut sequence request failed with HTTP $hardcut_http_code:"
  cat "$tmp_dir/sequence-result.json"
  exit 1
fi
grep -q '"name":"sequence_01.mp4"' "$tmp_dir/sequence-result.json"
grep -q '"clip_count":2' "$tmp_dir/sequence-result.json"
curl -fsS "http://127.0.0.1:18787/media/ci-smoke/sequence_01.mp4" -o "$tmp_dir/sequence.mp4"
test -s "$tmp_dir/sequence.mp4"
test "$(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=s=x:p=0 "$tmp_dir/sequence.mp4")" = "720x1280"
sequence_duration="$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$tmp_dir/sequence.mp4")"
awk -v duration="$sequence_duration" 'BEGIN { if (duration < 12.0) exit 1 }'

# Crossfade export re-encodes video and audio with a 0.5-second overlap.
crossfade_http_code="$(curl -sS -o "$tmp_dir/crossfade-result.json" -w '%{http_code}' -X POST -H "Content-Type: text/plain; charset=utf-8" \
  --data-binary @- \
  "http://127.0.0.1:18787/api/sequence?job=ci-smoke&transition=crossfade" \
  <<<"clip_01.mp4
clip_01_edit_02.mp4" || true)"
if [[ "$crossfade_http_code" != "200" ]]; then
  echo "Crossfade request failed with HTTP $crossfade_http_code:"
  cat "$tmp_dir/crossfade-result.json"
  exit 1
fi
grep -q '"name":"sequence_02.mp4"' "$tmp_dir/crossfade-result.json"
curl -fsS "http://127.0.0.1:18787/media/ci-smoke/sequence_02.mp4" -o "$tmp_dir/crossfade.mp4"
test -s "$tmp_dir/crossfade.mp4"
test "$(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=s=x:p=0 "$tmp_dir/crossfade.mp4")" = "720x1280"
crossfade_duration="$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$tmp_dir/crossfade.mp4")"
# Compare to this run's measured hard-cut duration. The selected clip length
# can vary with the highlight ranker, while the transition itself must overlap
# the sequence by approximately half a second.
awk -v hardcut="$sequence_duration" -v crossfade="$crossfade_duration" 'BEGIN {
  overlap = hardcut - crossfade;
  if (overlap < 0.35 || overlap > 0.65) exit 1
}'





# Split a rendered clip into two persistent parts at five seconds.
split_http_code="$(curl -sS -o "$tmp_dir/split-result.json" -w '%{http_code}' -X POST "http://127.0.0.1:18787/api/split?job=ci-smoke&clip=clip_01.mp4&split_seconds=5" || true)"
if [[ "$split_http_code" != "200" ]]; then
  echo "Split request failed with HTTP $split_http_code:"
  cat "$tmp_dir/split-result.json"
  exit 1
fi
grep -q 'clip_01_split_001_part_01.mp4' "$tmp_dir/split-result.json"
grep -q 'clip_01_split_001_part_02.mp4' "$tmp_dir/split-result.json"
test -s "$tmp_dir/server-data/jobs/ci-smoke/captions_01_split_001_part_01.srt"
test -s "$tmp_dir/server-data/jobs/ci-smoke/captions_01_split_001_part_02.srt"
grep -q 'Why does this important trick work?' "$tmp_dir/server-data/jobs/ci-smoke/captions_01_split_001_part_01.srt"
grep -q 'The surprising result is better than expected.' "$tmp_dir/server-data/jobs/ci-smoke/captions_01_split_001_part_02.srt"
for part in 01 02; do
  curl -fsS "http://127.0.0.1:18787/media/ci-smoke/clip_01_split_001_part_${part}.mp4" -o "$tmp_dir/split-part-${part}.mp4"
  test -s "$tmp_dir/split-part-${part}.mp4"
  test "$(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=s=x:p=0 "$tmp_dir/split-part-${part}.mp4")" = "720x1280"
done
first_split_duration="$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$tmp_dir/split-part-01.mp4")"
awk -v duration="$first_split_duration" 'BEGIN { if (duration < 4.8 || duration > 5.2) exit 1 }'

# A saved split part retains enough duration metadata to be split again.
recursive_split_code="$(curl -sS -o "$tmp_dir/recursive-split.json" -w '%{http_code}' -X POST "http://127.0.0.1:18787/api/split?job=ci-smoke&clip=clip_01_split_001_part_01.mp4&split_seconds=2.5" || true)"
if [[ "$recursive_split_code" != "200" ]]; then
  echo "Recursive split failed with HTTP $recursive_split_code:"
  cat "$tmp_dir/recursive-split.json"
  exit 1
fi
grep -q 'clip_01_split_002_part_01.mp4' "$tmp_dir/recursive-split.json"
grep -q 'clip_01_split_002_part_02.mp4' "$tmp_dir/recursive-split.json"
test -s "$tmp_dir/server-data/jobs/ci-smoke/captions_01_split_002_part_01.srt"
test -s "$tmp_dir/server-data/jobs/ci-smoke/captions_01_split_002_part_02.srt"

curl -fsS "http://127.0.0.1:18787/api/jobs" >"$tmp_dir/saved-sessions.json"
grep -q '"job":"ci-smoke"' "$tmp_dir/saved-sessions.json"
grep -q '"aspect_ratio":"9:16"' "$tmp_dir/saved-sessions.json"
grep -q '"name":"clip_01.mp4"' "$tmp_dir/saved-sessions.json"
grep -q '"name":"clip_01_edit_01.mp4"' "$tmp_dir/saved-sessions.json"
grep -q '"name":"clip_01_edit_02.mp4"' "$tmp_dir/saved-sessions.json"
grep -q '"is_revision":true' "$tmp_dir/saved-sessions.json"
grep -q '"name":"sequence_01.mp4"' "$tmp_dir/saved-sessions.json"
grep -q '"name":"sequence_02.mp4"' "$tmp_dir/saved-sessions.json"
grep -q 'clip_01_split_001_part_01.mp4' "$tmp_dir/saved-sessions.json"
grep -q 'clip_01_split_001_part_02.mp4' "$tmp_dir/saved-sessions.json"
grep -q '"duration_seconds":5.000' "$tmp_dir/saved-sessions.json"
grep -q 'clip_01_split_002_part_01.mp4' "$tmp_dir/saved-sessions.json"
grep -q '"is_split":true' "$tmp_dir/saved-sessions.json"
grep -q '"aspect_ratio":"9:16"' "$tmp_dir/split-result.json"
grep -q '"sequences":\[{' "$tmp_dir/saved-sessions.json"
grep -q '"bytes":' "$tmp_dir/saved-sessions.json"
curl -fsS -X POST "http://127.0.0.1:18787/api/jobs/delete?job=ci-smoke" >"$tmp_dir/delete-session.json"
grep -q '"ok":true' "$tmp_dir/delete-session.json"
test ! -d "$tmp_dir/server-data/jobs/ci-smoke"
curl -fsS "http://127.0.0.1:18787/api/jobs" >"$tmp_dir/jobs-after-delete.json"
! grep -q '"job":"ci-smoke"' "$tmp_dir/jobs-after-delete.json"

echo "RustKlap CLI, bilingual UI/API, split parts, sequence transitions and saved-session smoke tests passed."
