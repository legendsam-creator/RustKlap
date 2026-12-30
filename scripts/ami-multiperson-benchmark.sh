#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORK="${ROOT}/dist/ami-multiperson-benchmark"
BIN="${ROOT}/target/release/rustklap"
BASE="https://groups.inf.ed.ac.uk/ami/AMICorpusMirror/amicorpus/ES2010a"
CORPUS_DIR="${AMI_CORPUS_DIR:-}"
ANNOTATIONS="https://huggingface.co/datasets/ggfox00000/dia-AMICorpus-all/resolve/a249db53de253a3a0a864c93a51d613159dfec7c/ami_public_manual_1.6.2/segments"
MODEL_DIR="${ROOT}/dist/native-models/models/diarization"
OUTPUT="${WORK}/rustklap-output"
LOG="${WORK}/rustklap-speaker-face.log"
mkdir -p "$WORK"
test -x "$BIN"
command -v ffmpeg >/dev/null
command -v ffprobe >/dev/null

# ES2010a official mapping from the AMI signal documentation:
# A=PM=Closeup4, B=ID=Closeup2, C=UI=Closeup3, D=ME=Closeup1.
# Use the manually transcribed speaker-turn XML (not RustKlap's own diarizer)
# as the independent reference labels for this benchmark.
declare -A CAMERA=( [A]=Closeup4 [B]=Closeup2 [C]=Closeup3 [D]=Closeup1 )

download() {
  local url="$1" path="$2" tmp="${2}.part"
  if [[ -s "$path" ]]; then
    echo "Reusing existing media: $(basename "$path")"
    return
  fi
  rm -f "$tmp"
  echo "Downloading $(basename "$path")..."
  # The AMI site asks clients to limit bandwidth. Serial, throttled downloads
  # plus a long retry window avoid hammering its intermittently overloaded mirror.
  if ! curl -fL --silent --show-error --retry 10 --retry-all-errors \
      --retry-delay 15 --retry-max-time 900 --connect-timeout 30 \
      --max-time 900 --limit-rate 2M "$url" -o "$tmp"; then
    rm -f "$tmp"
    echo "Download failed after retries: $url" >&2
    return 1
  fi
  if [[ ! -s "$tmp" ]]; then
    echo "Downloaded empty file: $url" >&2
    rm -f "$tmp"
    return 1
  fi
  mv "$tmp" "$path"
}

for speaker in A B C D; do
  camera="${CAMERA[$speaker]}"
  if [[ -n "$CORPUS_DIR" ]]; then
    cp "$CORPUS_DIR/video/ES2010a.$camera.avi" "$WORK/ES2010a.$camera.avi"
    cp "$CORPUS_DIR/segments/ES2010a.$speaker.segments.xml" "$WORK/ES2010a.$speaker.segments.xml"
  else
    download "$BASE/video/ES2010a.$camera.avi" "$WORK/ES2010a.$camera.avi"
    download "$ANNOTATIONS/ES2010a.$speaker.segments.xml" "$WORK/ES2010a.$speaker.segments.xml"
  fi
done
if [[ -n "$CORPUS_DIR" ]]; then
  cp "$CORPUS_DIR/audio/ES2010a.Mix-Headset.wav" "$WORK/ES2010a.Mix-Headset.wav"
else
  download "https://groups.inf.ed.ac.uk/ami/AMICorpusMirror/amicorpus/HeadsetAudio/ES2010a.Mix-Headset.wav" "$WORK/ES2010a.Mix-Headset.wav"
fi

# AMI camera recordings can end at slightly different points. Validate the
# shared timeline interval, then constrain reference turns to that interval.
COMMON_DURATION="$(python3 - "$WORK" <<'PY'
import subprocess,sys
from pathlib import Path
root=Path(sys.argv[1])
cameras=[]
for name in ["Closeup1","Closeup2","Closeup3","Closeup4"]:
 p=root/f"ES2010a.{name}.avi"
 d=float(subprocess.check_output(["ffprobe","-v","error","-show_entries","format=duration","-of","default=nw=1:nk=1",str(p)],text=True))
 cameras.append((name,d))
p=root/"ES2010a.Mix-Headset.wav"
audio=float(subprocess.check_output(["ffprobe","-v","error","-show_entries","format=duration","-of","default=nw=1:nk=1",str(p)],text=True))
common=min(d for _,d in cameras)
spread=max(d for _,d in cameras)-common
if common<60:
 raise SystemExit(f"AMI common camera overlap is unexpectedly short: {cameras}")
if spread>15.0:
 raise SystemExit(f"AMI camera duration spread exceeds 15 seconds; synchronization needs review: {cameras}")
if audio+0.25<common:
 raise SystemExit(f"AMI headset audio does not cover the common camera interval: audio={audio:.2f}s cameras={cameras}")
print(f"{common:.3f}")
print("Validated common overlap:",", ".join(f"{n}={d:.2f}s" for n,d in cameras),f"audio={audio:.2f}s",file=sys.stderr)
PY
)"
test -n "$COMMON_DURATION"
echo "Using synchronized common interval: ${COMMON_DURATION}s"

# Convert AMI's manual speaker-turn annotations to the same bounded interval
# used by the mosaic and paired headset audio.
python3 - "$WORK" "$COMMON_DURATION" <<'PY'
import json, math, sys, xml.etree.ElementTree as ET
from collections import defaultdict
from pathlib import Path

root=Path(sys.argv[1])
media_duration=float(sys.argv[2])
raw=[]
for speaker in ["A","B","C","D"]:
 path=root/f"ES2010a.{speaker}.segments.xml"
 for node in ET.parse(path).getroot().iter():
  if node.tag.split("}")[-1]!="segment":
   continue
  start=node.attrib.get("transcriber_start") or node.attrib.get("starttime")
  end=node.attrib.get("transcriber_end") or node.attrib.get("endtime")
  try:
   start,end=float(start),float(end)
  except (TypeError,ValueError):
   continue
  if not math.isfinite(start) or not math.isfinite(end) or start<0 or end<=start:
   raise SystemExit(f"Invalid manual AMI segment for speaker {speaker}: {start!r}..{end!r}")
  if start>=media_duration:
   continue
  raw.append({"start":start,"end":min(end,media_duration),"speaker":speaker})

# Keep only spans where exactly one participant is annotated as speaking.
# Overlapping turns are excluded instead of assigning an arbitrary winner.
boundaries=sorted({point for item in raw for point in (item["start"],item["end"])})
exclusive=[]
for left,right in zip(boundaries,boundaries[1:]):
 if right-left<0.08:
  continue
 active={
  item["speaker"] for item in raw
  if item["start"] < right and item["end"] > left
 }
 if len(active)!=1:
  continue
 speaker=next(iter(active))
 if exclusive and exclusive[-1]["speaker"]==speaker and abs(exclusive[-1]["end"]-left)<1e-6:
  exclusive[-1]["end"]=right
 else:
  exclusive.append({"start":left,"end":right,"speaker":speaker})

coverage=defaultdict(float)
turn_counts=defaultdict(int)
for item in exclusive:
 coverage[item["speaker"]]+=item["end"]-item["start"]
 turn_counts[item["speaker"]]+=1

for speaker in ["A","B","C","D"]:
 if turn_counts[speaker]<10 or coverage[speaker]<12.0:
  raise SystemExit(
   f"Insufficient exclusive annotated speech for {speaker}: "
   f"{turn_counts[speaker]} turns, {coverage[speaker]:.2f}s"
  )

(root/"speakers.json").write_text(
 json.dumps({"segments":exclusive},indent=2),encoding="utf-8"
)
mapping={
 "A":{"participant":"PM","camera":"Closeup4","quadrant":"bottom-right"},
 "B":{"participant":"ID","camera":"Closeup2","quadrant":"top-right"},
 "C":{"participant":"UI","camera":"Closeup3","quadrant":"bottom-left"},
 "D":{"participant":"ME","camera":"Closeup1","quadrant":"top-left"}
}
(root/"reference-identities.json").write_text(json.dumps(mapping,indent=2),encoding="utf-8")

def stamp(t):
 ms=round(max(0,t)*1000)
 h,ms=divmod(ms,3600000)
 m,ms=divmod(ms,60000)
 sec,ms=divmod(ms,1000)
 return f"{h:02}:{m:02}:{sec:02},{ms:03}"

# Select one shared interval containing sufficient exclusive speech from all
# four participants. RustKlap must see every label in the same render so the
# cross-speaker face/camera ownership state is exercised rather than reset.
window_seconds=180.0
candidate_windows=[]
for start in range(0, max(1, int(media_duration-window_seconds)+1)):
 coverage_window={
  speaker:sum(
   max(0.0,min(item["end"],start+window_seconds)-max(item["start"],start))
   for item in exclusive if item["speaker"]==speaker
  )
  for speaker in ["A","B","C","D"]
 }
 values=list(coverage_window.values())
 candidate_windows.append((
  min(values),
  max(values)-min(values),
  sum(values),
  start,
  coverage_window,
 ))
if not candidate_windows:
 raise SystemExit("Could not find a synchronized four-participant benchmark window.")
# First maximize the least-covered speaker, then allow a one-second tolerance
# so a nearly tied window can be selected for much better balance. Prefer the
# smallest participant-coverage spread; total coverage and earliest start are
# deterministic tie-breakers rather than incentives for one dominant speaker.
best_minimum_coverage=max(item[0] for item in candidate_windows)
balanced_candidates=[
 item for item in candidate_windows
 if item[0] >= best_minimum_coverage-1.0
]
minimum_coverage,coverage_spread,total_coverage,selected_start,selected_coverage=min(
 balanced_candidates,
 key=lambda item:(item[1],-item[2],item[3])
)
best_window=(
 (minimum_coverage,-coverage_spread,total_coverage,-selected_start),
 selected_start,
 selected_coverage,
)
if best_window[0][0]<10.0:
 raise SystemExit(
  "Could not find a 180-second synchronized window with at least 10.0 seconds "
  "of exclusive speech from every participant."
 )
window_start=float(best_window[1])
window_end=window_start+window_seconds
window_segments=[]
for item in exclusive:
 left=max(item["start"],window_start)
 right=min(item["end"],window_end)
 if right-left>=0.08:
  window_segments.append({
   "start":round(left-window_start,3),
   "end":round(right-window_start,3),
   "speaker":item["speaker"]
  })
# Preserve overlapping raw annotations in the reference input. RustKlap
# can distinguish an overlap (ambiguous) from a genuinely unlabeled interval.
window_reference_segments=[]
for item in raw:
 left=max(item["start"],window_start)
 right=min(item["end"],window_end)
 if right-left>=0.08:
  window_reference_segments.append({
   "start":round(left-window_start,3),
   "end":round(right-window_start,3),
   "speaker":item["speaker"]
  })
window_coverage={
 speaker:sum(
  item["end"]-item["start"] for item in window_segments
  if item["speaker"]==speaker
 )
 for speaker in ["A","B","C","D"]
}
(root/"speakers-benchmark.json").write_text(
 json.dumps({"segments":window_reference_segments},indent=2),encoding="utf-8"
)
(root/"benchmark-window.srt").write_text(
 f"1\n{stamp(0)} --> {stamp(window_seconds)}\n"
 "Four participant camera association acceptance window\n",
 encoding="utf-8"
)
(root/"benchmark-window.json").write_text(
 json.dumps({
  "start":window_start,
  "end":window_end,
  "seconds":window_seconds,
  "exclusive_speech_seconds":window_coverage,
  "turns":len(window_segments)
 },indent=2),encoding="utf-8"
)
print(
 f"Shared four-speaker window: {window_start:.0f}-{window_end:.0f}s; "
 + ", ".join(f"{speaker}={window_coverage[speaker]:.2f}s" for speaker in ["A","B","C","D"])
 + f"; {len(window_segments)} exclusive turns."
)

for speaker in ["A","B","C","D"]:
 turns=[item for item in exclusive if item["speaker"]==speaker]
 (root/f"speakers-{speaker}.json").write_text(
  json.dumps({"segments":turns},indent=2),encoding="utf-8"
 )
 blocks=[
  f"{index}\n{stamp(item['start'])} --> {stamp(item['end'])}\nSpeech {speaker}\n"
  for index,item in enumerate(turns,1)
 ]
 (root/f"speech-activity-{speaker}.srt").write_text(
  "\n".join(blocks),encoding="utf-8"
 )
 print(
  f"Participant {speaker}: {len(turns)} exclusive turns, "
  f"{coverage[speaker]:.2f}s of unambiguous speech."
 )

print(
 f"Prepared {len(exclusive)} exclusive speaker turns from {len(raw)} raw "
 f"annotations; overlapping speech has been excluded from the reference timeline."
)
PY

# Four synchronized close-ups form a 2x2 mosaic:
# Closeup1 (D), Closeup2 (B), Closeup3 (C), Closeup4 (A).
ffmpeg -hide_banner -loglevel error -y \
  -i "$WORK/ES2010a.Closeup1.avi" -i "$WORK/ES2010a.Closeup2.avi" \
  -i "$WORK/ES2010a.Closeup3.avi" -i "$WORK/ES2010a.Closeup4.avi" \
  -filter_complex "[0:v]scale=320:240:force_original_aspect_ratio=decrease,pad=320:240:(ow-iw)/2:(oh-ih)/2[v0];[1:v]scale=320:240:force_original_aspect_ratio=decrease,pad=320:240:(ow-iw)/2:(oh-ih)/2[v1];[2:v]scale=320:240:force_original_aspect_ratio=decrease,pad=320:240:(ow-iw)/2:(oh-ih)/2[v2];[3:v]scale=320:240:force_original_aspect_ratio=decrease,pad=320:240:(ow-iw)/2:(oh-ih)/2[v3];[v0][v1][v2][v3]xstack=inputs=4:layout=0_0|320_0|0_240|320_240[v]" \
  -map "[v]" -t "$COMMON_DURATION" -an -c:v libx264 -preset ultrafast -crf 28 -pix_fmt yuv420p "$WORK/four-person-mosaic.mp4"

# Pair the actual synchronized headset mix with the four-person video.
ffmpeg -hide_banner -loglevel error -y -i "$WORK/four-person-mosaic.mp4" \
  -i "$WORK/ES2010a.Mix-Headset.wav" -map 0:v:0 -map 1:a:0 \
  -c:v copy -c:a aac -b:a 128k -t "$COMMON_DURATION" -shortest "$WORK/four-person-paired.mp4"
streams="$(ffprobe -v error -show_entries stream=codec_type -of csv=p=0 "$WORK/four-person-paired.mp4" | sort | tr '\n' ' ')"
if [[ "$streams" != *audio* || "$streams" != *video* ]]; then
 echo "Multi-person paired input is missing a stream: $streams"
 exit 1
fi

: > "$LOG"
WINDOW_START="$(python3 - "$WORK/benchmark-window.json" <<'PY'
import json,sys
with open(sys.argv[1],encoding="utf-8") as source:
 print(json.load(source)["start"])
PY
)"
WINDOW_SECONDS="$(python3 - "$WORK/benchmark-window.json" <<'PY'
import json,sys
with open(sys.argv[1],encoding="utf-8") as source:
 print(json.load(source)["seconds"])
PY
)"
BENCHMARK_INPUT="$WORK/four-person-benchmark-window.mp4"
BENCHMARK_OUTPUT="$OUTPUT/shared"
rm -rf "$BENCHMARK_OUTPUT"

# Trim to the exact balanced 180-second reference interval. RustKlap must
# process this full window rather than rank a second, speaker-imbalanced subclip.
ffmpeg -hide_banner -loglevel error -y -ss "$WINDOW_START" \
  -i "$WORK/four-person-paired.mp4" -t "$WINDOW_SECONDS" \
  -map 0:v:0 -map 0:a:0 -c:v libx264 -preset ultrafast -crf 28 \
  -pix_fmt yuv420p -c:a aac -b:a 128k -shortest "$BENCHMARK_INPUT"
streams="$(ffprobe -v error -show_entries stream=codec_type -of csv=p=0 "$BENCHMARK_INPUT" | sort | tr '\\n' ' ')"
if [[ "$streams" != *audio* || "$streams" != *video* ]]; then
  echo "Shared multi-person benchmark input is missing a stream: $streams"
  exit 1
fi

echo "=== Shared four-speaker face-association test ===" | tee -a "$LOG"
set +e
RUSTKLAP_DIARIZATION_MODEL_DIR="$MODEL_DIR" "$BIN" "$BENCHMARK_INPUT" \
  --transcript "$WORK/benchmark-window.srt" \
  --diarization "$WORK/speakers-benchmark.json" --speaker-aware \
  --count 1 --min-seconds 180 --max-seconds 180 \
  --quality light --aspect-ratio 16:9 --out "$BENCHMARK_OUTPUT" 2>&1 | tee -a "$LOG"
status=${PIPESTATUS[0]}
set -e
if [[ "$status" -ne 0 ]]; then
  echo "Shared RustKlap four-speaker face-association run failed with exit code $status"
  exit "$status"
fi
clip_count="$(find "$BENCHMARK_OUTPUT" -maxdepth 1 -type f -name 'clip_*.mp4' -size +0c | wc -l)"
if [[ "$clip_count" -lt 1 ]]; then
  echo "RustKlap produced no shared multi-person benchmark clip."
  exit 1
fi
echo "Shared four-speaker run: generated $clip_count candidate clip." | tee -a "$LOG"

# Require repeated evidence for all four participants, the correct official
# camera quadrant, and a globally one-to-one mapping.
python3 - "$LOG" "$WORK/benchmark-result.txt" <<'PY'
import re,sys
from collections import defaultdict
from pathlib import Path

log=Path(sys.argv[1]).read_text(errors="replace")
expected={
 "A":"bottom-right",
 "B":"top-right",
 "C":"bottom-left",
 "D":"top-left",
}
votes=defaultdict(lambda:defaultdict(int))
for speaker,quadrant,count in re.findall(
 r"identity-vote speaker=(\w+) quadrant=(\w+-\w+) votes=(\d+)",log
):
 if speaker in expected:
  votes[speaker][quadrant]+=int(count)

total=0
correct=0
predicted={}
minimum_votes=3
for speaker,quadrant in expected.items():
 row=votes[speaker]
 count=sum(row.values())
 total+=count
 correct+=row.get(quadrant,0)
 ranked=sorted(row.items(),key=lambda item:(-item[1],item[0]))
 if count>=minimum_votes and ranked and (
  len(ranked)==1 or ranked[0][1]>ranked[1][1]
 ):
  predicted[speaker]=ranked[0][0]

accuracy=(correct/total) if total else 0.0
unique_mapping=len(set(predicted.values()))==len(predicted)
all_correct=all(predicted.get(speaker)==quadrant for speaker,quadrant in expected.items())
passed=(
 len(predicted)==4
 and unique_mapping
 and all_correct
 and accuracy>=0.70
)
result="result=multi-person-four-way-speaker-face-pass" if passed else "result=multi-person-speaker-face-inconclusive"
lines=[
 result,
 f"participants_with_repeated_votes={len(predicted)}/4",
 f"correct_quadrant_votes={correct}",
 f"total_quadrant_votes={total}",
 f"quadrant_vote_accuracy={accuracy:.4f}",
 f"unique_quadrant_predictions={unique_mapping}",
]
for speaker,quadrant in expected.items():
 lines.append(
  f"speaker_{speaker}_votes={sum(votes[speaker].values())};"
  f"predicted={predicted.get(speaker,'inconclusive')};expected={quadrant}"
 )
Path(sys.argv[2]).write_text("\n".join(lines)+"\n",encoding="utf-8")
print("\n".join(lines))
if not passed:
 raise SystemExit(
  "Four-participant face-association benchmark did not establish a repeated, "
  "correct, one-to-one mapping for all four speakers."
 )
PY
echo "Reference labels are manually transcribed AMI speaker turns plus the official session-specific camera/participant map. This is not a human frame-by-frame face annotation study."
