#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORK="${ROOT}/dist/ami-av-benchmark"
BIN="${ROOT}/target/release/rustklap"
BASE="https://groups.inf.ed.ac.uk/ami/AMICorpusMirror/amicorpus/ES2010a"
CORPUS_DIR="${AMI_CORPUS_DIR:-}"
VIDEO="${WORK}/ES2010a.Closeup4.avi"
AUDIO="${WORK}/ES2010a.Headset-0.wav"
DIARIZATION="${WORK}/speakers.json"
SRT="${WORK}/speech-activity.srt"
OUTPUT="${WORK}/rustklap-output"
PAIRED_VIDEO="${WORK}/ES2010a.Closeup4-with-headset0.mp4"
LOG="${WORK}/rustklap-speaker-face.log"

mkdir -p "$WORK"
test -x "$BIN"
command -v ffmpeg >/dev/null
command -v ffprobe >/dev/null

download() {
  local url="$1" path="$2" tmp="$2.part"
  if [[ ! -s "$path" ]]; then
    rm -f "$tmp"
    echo "Downloading $(basename "$path") from the official AMI mirror..."
    if ! curl -fL --silent --show-error --retry 10 --retry-all-errors \
      --retry-delay 15 --retry-max-time 900 --connect-timeout 30 \
      --max-time 1200 --limit-rate 2M "$url" -o "$tmp"; then
      rm -f "$tmp"
      return 1
    fi
    mv "$tmp" "$path"
  fi
  test -s "$path"
}

# AMI's published ES2010a channel map identifies PM as Closeup4 / channel 0.
# CI stages the fixture once before both benchmark jobs run, avoiding parallel
# downloads from the AMI host. Direct invocation remains supported.
MANUAL_SEGMENTS="$WORK/ES2010a.A.segments.xml"
AUTO_DIARIZATION="$WORK/auto-speakers.json"
if [[ -n "$CORPUS_DIR" ]]; then
  cp "$CORPUS_DIR/video/ES2010a.Closeup4.avi" "$VIDEO"
  cp "$CORPUS_DIR/audio/ES2010a.Headset-0.wav" "$AUDIO"
  cp "$CORPUS_DIR/segments/ES2010a.A.segments.xml" "$MANUAL_SEGMENTS"
else
  download "$BASE/video/ES2010a.Closeup4.avi" "$VIDEO"
  download "$BASE/audio/ES2010a.Headset-0.wav" "$AUDIO"
  download "https://huggingface.co/datasets/ggfox00000/dia-AMICorpus-all/resolve/a249db53de253a3a0a864c93a51d613159dfec7c/ami_public_manual_1.6.2/segments/ES2010a.A.segments.xml" "$MANUAL_SEGMENTS"
fi
test -s "$VIDEO"
test -s "$AUDIO"
test -s "$MANUAL_SEGMENTS"

video_duration="$(ffprobe -v error -show_entries format=duration -of default=noprint_wrappers=1:nokey=1 "$VIDEO")"
audio_duration="$(ffprobe -v error -show_entries format=duration -of default=noprint_wrappers=1:nokey=1 "$AUDIO")"
COMMON_DURATION="$(python3 - "$video_duration" "$audio_duration" <<'PY'
import sys
v, a = map(float, sys.argv[1:])
if not (v > 60 and a > 60):
    raise SystemExit(f"AMI streams unexpectedly short: video={v:.3f}s audio={a:.3f}s")
if abs(v - a) > 2.0:
    raise SystemExit(f"AMI camera/headset duration mismatch exceeds 2 seconds: video={v:.3f}s audio={a:.3f}s")
common = min(v, a)
print(f"{common:.3f}")
print(f"AMI synchronized overlap verified: video={v:.3f}s audio={a:.3f}s common={common:.3f}s", file=sys.stderr)
PY
)"
test -n "$COMMON_DURATION"

# The original AVI is video-only. Mux the channel-matched headset WAV into a
# temporary audiovisual input so RustKlap's own FFmpeg audio scan and render
# path receive the same synchronized audio used for diarization.
ffmpeg -hide_banner -loglevel error -y -i "$VIDEO" -i "$AUDIO" \
  -map 0:v:0 -map 1:a:0 -c:v copy -c:a aac -b:a 128k -t "$COMMON_DURATION" -shortest "$PAIRED_VIDEO"
paired_streams="$(ffprobe -v error -show_entries stream=codec_type -of csv=p=0 "$PAIRED_VIDEO" | sort | tr '\n' ' ')"
if [[ "$paired_streams" != *audio* || "$paired_streams" != *video* ]]; then
  echo "Paired audiovisual input is missing an audio or video stream: $paired_streams"
  exit 1
fi
echo "Explicit AV pairing verified: $PAIRED_VIDEO ($paired_streams)"

echo "Running RustKlap native diarization as a separate audio diagnostic..."
RUSTKLAP_DIARIZATION_MODEL_DIR="$ROOT/dist/native-models/models/diarization" \
  "$BIN" diarize "$AUDIO" --out "$AUTO_DIARIZATION"

# The Headset-0 channel and Closeup4 camera both belong to participant PM.
# Use AMI's independent manual PM turns as the face-association reference.
# Automatic diarization above remains an audio diagnostic, not ground truth.
python3 - "$MANUAL_SEGMENTS" "$DIARIZATION" "$SRT" "$COMMON_DURATION" <<'PY'
import json, math, sys, xml.etree.ElementTree as ET
from pathlib import Path
source, json_target, srt_target, duration_arg = sys.argv[1:]
duration = float(duration_arg)
segments = []
trimmed = discarded = 0
for node in ET.parse(source).getroot().iter():
    if node.tag.split("}")[-1] != "segment":
        continue
    start = node.attrib.get("transcriber_start") or node.attrib.get("starttime")
    end = node.attrib.get("transcriber_end") or node.attrib.get("endtime")
    try:
        start, end = float(start), float(end)
    except (TypeError, ValueError):
        continue
    if not math.isfinite(start) or not math.isfinite(end) or start < 0 or end <= start:
        raise SystemExit(f"Invalid manual PM segment: {start!r}..{end!r}")
    if start >= duration:
        discarded += 1
        continue
    if end > duration:
        end = duration
        trimmed += 1
    if end - start < 0.08:
        discarded += 1
        continue
    segments.append({"start": start, "end": end, "speaker": "PM"})
segments.sort(key=lambda item: item["start"])
if len(segments) < 10:
    raise SystemExit(f"Too few in-range manual PM turns for the single-person fixture: {len(segments)}")
Path(json_target).write_text(json.dumps({"segments": segments}, indent=2), encoding="utf-8")
def stamp(value):
    ms = round(max(0.0, value) * 1000)
    h, ms = divmod(ms, 3_600_000)
    m, ms = divmod(ms, 60_000)
    s, ms = divmod(ms, 1000)
    return f"{h:02}:{m:02}:{s:02},{ms:03}"
blocks = [
    f"{index}\n{stamp(item['start'])} --> {stamp(item['end'])}\nSpeech PM\n"
    for index, item in enumerate(segments, 1)
]
Path(srt_target).write_text("\n".join(blocks), encoding="utf-8")
print(
    f"Prepared {len(segments)} independent manual PM turns "
    f"(clipped={trimmed}, discarded={discarded}, duration={duration:.3f}s)."
)
PY

echo "Running the actual RustKlap speaker-aware video path..."
set +e
RUSTKLAP_DIARIZATION_MODEL_DIR="${ROOT}/dist/native-models/models/diarization" \
  "$BIN" "$PAIRED_VIDEO" --transcript "$SRT" --diarization "$DIARIZATION" \
  --speaker-aware --count 1 --min-seconds 25 --max-seconds 25 \
  --quality light --aspect-ratio 16:9 --out "$OUTPUT" 2>&1 | tee "$LOG"
status=${PIPESTATUS[0]}
set -e
if [[ "$status" -ne 0 ]]; then
  echo "RustKlap AV processing failed with exit code $status"
  exit "$status"
fi

test -s "$OUTPUT/clip_01.mp4"
ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=s=x:p=0 "$OUTPUT/clip_01.mp4"

if grep -q "Used subtitle-timed mouth-motion estimates" "$LOG"; then
  echo "AMI AV SMOKE: PASS — RustKlap exercised its diarization-guided mouth-motion face path on manual PM turns and synchronized audiovisual media."
  grep "Used subtitle-timed mouth-motion estimates" "$LOG"
  printf "result=active-speaker-path-exercised\n" > "$WORK/benchmark-result.txt"
elif grep -q "falling back to dominant-face framing" "$LOG"; then
  echo "AMI AV SMOKE: FAIL — the app processed the video but did not meet the active-speaker evidence threshold."
  grep "falling back to dominant-face framing" "$LOG"
  printf "result=processed-fallback-inconclusive\n" > "$WORK/benchmark-result.txt"
  exit 1
else
  echo "AMI AV SMOKE: FAIL — no explicit active-speaker face-association diagnostic was emitted."
  printf "result=processed-no-diagnostic\n" > "$WORK/benchmark-result.txt"
  exit 1
fi

echo "This is a single-participant close-up integration smoke, not a multi-face accuracy benchmark."
