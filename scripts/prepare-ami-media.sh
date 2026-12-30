#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CORPUS_DIR="${AMI_CORPUS_DIR:-$ROOT/dist/ami-corpus}"
MEETING_ID="${AMI_MEETING_ID:-${MEETING_ID}}"
if [[ ! "$MEETING_ID" =~ ^[A-Z]{2}[0-9]{4}[a-z]$ ]]; then
  echo "Invalid AMI meeting ID: $MEETING_ID" >&2
  exit 1
fi
VIDEO_DIR="$CORPUS_DIR/video"
AUDIO_DIR="$CORPUS_DIR/audio"
SEGMENT_DIR="$CORPUS_DIR/segments"
WORD_DIR="$CORPUS_DIR/words"
VIDEO_BASE="https://groups.inf.ed.ac.uk/ami/AMICorpusMirror/amicorpus/${MEETING_ID}"
MIX_BASE="https://groups.inf.ed.ac.uk/ami/AMICorpusMirror/amicorpus/HeadsetAudio"
ANNOTATION_BASE="https://huggingface.co/datasets/ggfox00000/dia-AMICorpus-all/resolve/a249db53de253a3a0a864c93a51d613159dfec7c/ami_public_manual_1.6.2/segments"
WORD_ANNOTATION_BASE="https://huggingface.co/datasets/ggfox00000/dia-AMICorpus-all/resolve/a249db53de253a3a0a864c93a51d613159dfec7c/ami_public_manual_1.6.2/words"

mkdir -p "$VIDEO_DIR" "$AUDIO_DIR" "$SEGMENT_DIR" "$WORD_DIR"
command -v curl >/dev/null
command -v ffprobe >/dev/null
command -v python3 >/dev/null

download() {
  local url="$1" target="$2" tmp="$2.part"
  rm -f "$tmp"
  echo "Fetching $(basename "$target") from its pinned AMI fixture source..."
  if ! curl -fL --silent --show-error --retry 10 --retry-all-errors \
      --retry-delay 15 --retry-max-time 900 --connect-timeout 30 \
      --max-time 1200 --limit-rate 2M "$url" -o "$tmp"; then
    rm -f "$tmp"
    echo "AMI fixture download failed after retries: $url" >&2
    return 1
  fi
  if [[ ! -s "$tmp" ]]; then
    rm -f "$tmp"
    echo "AMI fixture download was empty: $url" >&2
    return 1
  fi
  mv "$tmp" "$target"
}

valid_video() {
  local path="$1" duration
  duration="$(ffprobe -v error -select_streams v:0 -show_entries format=duration \
    -of default=noprint_wrappers=1:nokey=1 "$path" 2>/dev/null)" || return 1
  awk -v value="$duration" 'BEGIN { exit !(value > 60) }'
}

valid_audio() {
  local path="$1" duration
  duration="$(ffprobe -v error -select_streams a:0 -show_entries format=duration \
    -of default=noprint_wrappers=1:nokey=1 "$path" 2>/dev/null)" || return 1
  awk -v value="$duration" 'BEGIN { exit !(value > 60) }'
}

valid_segments() {
  python3 - "$1" <<'PY'
import math, sys, xml.etree.ElementTree as ET
from pathlib import Path

path = Path(sys.argv[1])
try:
    root = ET.parse(path).getroot()
except (ET.ParseError, OSError) as exc:
    raise SystemExit(f"Invalid AMI NXT XML {path.name}: {exc}")
count = 0
for node in root.iter():
    if node.tag.split("}")[-1] != "segment":
        continue
    start = node.attrib.get("transcriber_start") or node.attrib.get("starttime")
    end = node.attrib.get("transcriber_end") or node.attrib.get("endtime")
    try:
        start, end = float(start), float(end)
    except (TypeError, ValueError):
        continue
    if not math.isfinite(start) or not math.isfinite(end) or start < 0 or end <= start:
        raise SystemExit(f"Invalid AMI segment in {path.name}: {start!r}..{end!r}")
    count += 1
if count < 5:
    raise SystemExit(f"Too few valid speaker turns in {path.name}: {count}")
print(f"Validated {count} annotated turns in {path.name}.")
PY
}

valid_words() {
  python3 - "$1" <<'PY'
import math, sys, xml.etree.ElementTree as ET
from pathlib import Path
path = Path(sys.argv[1])
try:
    root = ET.parse(path).getroot()
except (ET.ParseError, OSError) as exc:
    raise SystemExit(f"Invalid AMI word-level NXT XML {path.name}: {exc}")
count = 0
for node in root.iter():
    if node.tag.split("}")[-1] != "w":
        continue
    try:
        start, end = float(node.attrib["starttime"]), float(node.attrib["endtime"])
    except (KeyError, TypeError, ValueError):
        continue
    if math.isfinite(start) and math.isfinite(end) and start >= 0 and end > start and "".join(node.itertext()).strip():
        count += 1
if count < 100:
    raise SystemExit(f"Too few valid timed words in {path.name}: {count}")
print(f"Validated {count} timed words in {path.name}.")
PY
}
for camera in Closeup1 Closeup2 Closeup3 Closeup4; do
  target="$VIDEO_DIR/${MEETING_ID}.$camera.avi"
  if [[ ! -s "$target" ]] || ! valid_video "$target"; then
    rm -f "$target" "$target.part"
    download "$VIDEO_BASE/video/${MEETING_ID}.$camera.avi" "$target"
  else
    echo "Reusing validated cached media: $(basename "$target")"
  fi
  valid_video "$target" || { echo "Invalid AMI camera video: $target" >&2; exit 1; }
done

if [[ "${AMI_INCLUDE_SINGLE_PERSON_AUDIO:-1}" == "1" ]]; then
  target="$AUDIO_DIR/${MEETING_ID}.Headset-0.wav"
  if [[ ! -s "$target" ]] || ! valid_audio "$target"; then
    rm -f "$target" "$target.part"
    download "$VIDEO_BASE/audio/${MEETING_ID}.Headset-0.wav" "$target"
  else
    echo "Reusing validated cached media: $(basename "$target")"
  fi
  valid_audio "$target" || { echo "Invalid AMI headset audio: $target" >&2; exit 1; }
else
  echo "Skipping the single-person headset channel for this multi-person-only fixture."
fi

target="$AUDIO_DIR/${MEETING_ID}.Mix-Headset.wav"
if [[ ! -s "$target" ]] || ! valid_audio "$target"; then
  rm -f "$target" "$target.part"
  download "$MIX_BASE/${MEETING_ID}.Mix-Headset.wav" "$target"
else
  echo "Reusing validated cached media: $(basename "$target")"
fi
valid_audio "$target" || { echo "Invalid AMI headset mix: $target" >&2; exit 1; }

for speaker in A B C D; do
  target="$SEGMENT_DIR/${MEETING_ID}.$speaker.segments.xml"
  if [[ ! -s "$target" ]] || ! valid_segments "$target"; then
    rm -f "$target" "$target.part"
    download "$ANNOTATION_BASE/${MEETING_ID}.$speaker.segments.xml" "$target"
  else
    echo "Reusing validated cached annotation: $(basename "$target")"
  fi
  valid_segments "$target"
done

for speaker in A B C D; do
  target="$WORD_DIR/${MEETING_ID}.$speaker.words.xml"
  if [[ ! -s "$target" ]] || ! valid_words "$target"; then
    rm -f "$target" "$target.part"
    download "$WORD_ANNOTATION_BASE/${MEETING_ID}.$speaker.words.xml" "$target"
  else
    echo "Reusing validated cached word annotation: $(basename "$target")"
  fi
  valid_words "$target"
done
(
  cd "$CORPUS_DIR"
  find video audio segments words -type f -print0 | sort -z | xargs -0 sha256sum > SHA256SUMS
)
echo "Prepared the shared ${MEETING_ID} corpus fixture. SHA-256 manifest:"
cat "$CORPUS_DIR/SHA256SUMS"
