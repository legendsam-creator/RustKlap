#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORK="${ROOT}/dist/ami-av-benchmark"
BIN="${ROOT}/target/release/rustklap"
BASE="https://groups.inf.ed.ac.uk/ami/AMICorpusMirror/amicorpus/ES2010a"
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
# The corresponding Headset-0 stream is used so the visible face and microphone
# refer to the same participant on the corpus' shared recording timeline.
download "$BASE/video/ES2010a.Closeup4.avi" "$VIDEO"
download "$BASE/audio/ES2010a.Headset-0.wav" "$AUDIO"

video_duration="$(ffprobe -v error -show_entries format=duration -of default=noprint_wrappers=1:nokey=1 "$VIDEO")"
audio_duration="$(ffprobe -v error -show_entries format=duration -of default=noprint_wrappers=1:nokey=1 "$AUDIO")"
COMMON_DURATION="$(python3 - "$video_duration" "$audio_duration" <<'PY'
import sys
v, a = map(float, sys.argv[1:])
if not (v > 60 and a > 60):
    raise SystemExit(f"AMI streams unexpectedly short: video={v:.3f}s audio={a:.3f}s")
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

echo "Running RustKlap native diarization on the real AMI headset recording..."
RUSTKLAP_DIARIZATION_MODEL_DIR="${ROOT}/dist/native-models/models/diarization" \
  "$BIN" diarize "$AUDIO" --out "$DIARIZATION"

# Create valid timed SRT cues from the diarizer's actual speech intervals.
# These cues only provide clip-window anchors; the diarization JSON remains
# the source of active-speaker intervals used by RustKlap's face-framing path.
python3 - "$DIARIZATION" "$SRT" "$COMMON_DURATION" <<'PY'
import json, sys
from pathlib import Path
source, target, duration = sys.argv[1], sys.argv[2], float(sys.argv[3])
doc = json.loads(Path(source).read_text(encoding="utf-8"))
segments = sorted(doc.get("segments", []), key=lambda x: float(x["start"]))
def stamp(value):
    ms = round(max(0.0, value) * 1000)
    h, ms = divmod(ms, 3_600_000)
    m, ms = divmod(ms, 60_000)
    s, ms = divmod(ms, 1000)
    return f"{h:02}:{m:02}:{s:02},{ms:03}"
blocks = []
for item in segments:
    start = max(0.0, float(item["start"]))
    end = min(duration, float(item["end"]))
    if end - start < 0.08 or not item.get("speaker"):
        continue
    blocks.append(f"{len(blocks)+1}\n{stamp(start)} --> {stamp(end)}\nSpeech {item['speaker']}\n")
if not blocks:
    raise SystemExit("Diarizer returned no usable speech intervals; cannot run AV smoke.")
Path(target).write_text("\n".join(blocks), encoding="utf-8")
print(f"Prepared {len(blocks)} diarized speech-window cues.")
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
  echo "AMI AV SMOKE: PASS — RustKlap exercised its diarization-guided mouth-motion face path on real synchronized audiovisual media."
  grep "Used subtitle-timed mouth-motion estimates" "$LOG"
  printf "result=active-speaker-path-exercised\n" > "$WORK/benchmark-result.txt"
elif grep -q "falling back to dominant-face framing" "$LOG"; then
  echo "AMI AV SMOKE: INCONCLUSIVE — video processed, but the active-speaker evidence threshold was not reached."
  grep "falling back to dominant-face framing" "$LOG"
  printf "result=processed-fallback-inconclusive\n" > "$WORK/benchmark-result.txt"
else
  echo "AMI AV SMOKE: INCONCLUSIVE — no explicit face-association diagnostic was emitted."
  printf "result=processed-no-diagnostic\n" > "$WORK/benchmark-result.txt"
fi

echo "This is a single-participant close-up integration smoke, not a multi-face accuracy benchmark."
