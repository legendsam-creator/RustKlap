#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORK="${ROOT}/dist/ami-multiperson-benchmark"
BIN="${ROOT}/target/release/rustklap"
BASE="https://groups.inf.ed.ac.uk/ami/AMICorpusMirror/amicorpus/ES2010a"
MODEL_DIR="${ROOT}/dist/native-models/models/diarization"
OUTPUT="${WORK}/rustklap-output"
LOG="${WORK}/rustklap-speaker-face.log"
mkdir -p "$WORK"
test -x "$BIN"
command -v ffmpeg >/dev/null
command -v ffprobe >/dev/null

# AMI's official ES2010a channel map:
# PM=Closeup4/Headset-0, ID=Closeup2/Headset-1,
# UI=Closeup3/Headset-2, ME=Closeup1/Headset-3.
declare -A CAMERA=( [ME]=Closeup1 [ID]=Closeup2 [UI]=Closeup3 [PM]=Closeup4 )
declare -A CHANNEL=( [PM]=0 [ID]=1 [UI]=2 [ME]=3 )
for person in ME ID UI PM; do
  video="${WORK}/ES2010a.${CAMERA[$person]}.avi"
  audio="${WORK}/ES2010a.Headset-${CHANNEL[$person]}.wav"
  curl -fL --retry 5 --retry-all-errors --retry-delay 3 --connect-timeout 30 \
    "$BASE/video/$(basename "$video")" -o "$video"
  curl -fL --retry 5 --retry-all-errors --retry-delay 3 --connect-timeout 30 \
    "$BASE/audio/$(basename "$audio")" -o "$audio"
  test -s "$video" && test -s "$audio"
done

# Verify the four camera and four headset streams share the same meeting timeline.
python3 - "$WORK" <<'PY'
import subprocess,sys
from pathlib import Path
root=Path(sys.argv[1])
durations=[]
for name in ["Closeup1","Closeup2","Closeup3","Closeup4"]:
 p=root/f"ES2010a.{name}.avi"
 d=float(subprocess.check_output(["ffprobe","-v","error","-show_entries","format=duration","-of","default=nw=1:nk=1",str(p)],text=True))
 durations.append((name,d))
for i in range(4):
 p=root/f"ES2010a.Headset-{i}.wav"
 d=float(subprocess.check_output(["ffprobe","-v","error","-show_entries","format=duration","-of","default=nw=1:nk=1",str(p)],text=True))
 durations.append((f"Headset-{i}",d))
values=[d for _,d in durations]
if min(values)<60 or max(values)-min(values)>2.0:
 raise SystemExit(f"AMI multi-person stream timeline mismatch: {durations}")
print("Verified multi-person streams:",", ".join(f"{n}={d:.2f}s" for n,d in durations))
PY

# Independently diarize each participant's close-talking headset channel.
# The headset-to-participant mapping is taken from AMI's published signal map;
# labels in the merged reference file therefore come from separate channels.
for person in ME ID UI PM; do
  channel="${CHANNEL[$person]}"
  RUSTKLAP_DIARIZATION_MODEL_DIR="$MODEL_DIR" \
    "$BIN" diarize "$WORK/ES2010a.Headset-$channel.wav" --out "$WORK/$person.json"
done

python3 - "$WORK" <<'PY'
import json,sys
from pathlib import Path
root=Path(sys.argv[1])
segments=[]
for person in ["ME","ID","UI","PM"]:
 doc=json.loads((root/f"{person}.json").read_text(encoding="utf-8"))
 for s in doc.get("segments",[]):
  start,end=float(s["start"]),float(s["end"])
  if end>start and start>=0:
   segments.append({"start":start,"end":end,"speaker":person})
segments.sort(key=lambda s:s["start"])
if len({s["speaker"] for s in segments})<3:
 raise SystemExit("Independent headset diarization produced fewer than three participant labels.")
(root/"speakers.json").write_text(json.dumps({"segments":segments},indent=2),encoding="utf-8")
def stamp(t):
 ms=round(max(0,t)*1000); h,ms=divmod(ms,3600000); m,ms=divmod(ms,60000); s,ms=divmod(ms,1000)
 return f"{h:02}:{m:02}:{s:02},{ms:03}"
blocks=[]
for s in segments:
 if s["end"]-s["start"]>=0.08:
  blocks.append(f"{len(blocks)+1}\n{stamp(s['start'])} --> {stamp(s['end'])}\nSpeech {s['speaker']}\n")
(root/"speech-activity.srt").write_text("\n".join(blocks),encoding="utf-8")
print(f"Prepared {len(segments)} independently channel-labelled speaker intervals across {len(set(s['speaker'] for s in segments))} participants.")
PY

# Four synchronized close-ups form a 2x2 meeting view. Quadrants have known
# participant identities from the official AMI camera/channel map.
ffmpeg -hide_banner -loglevel error -y \
  -i "$WORK/ES2010a.Closeup1.avi" -i "$WORK/ES2010a.Closeup2.avi" \
  -i "$WORK/ES2010a.Closeup3.avi" -i "$WORK/ES2010a.Closeup4.avi" \
  -filter_complex "[0:v]scale=320:240:force_original_aspect_ratio=decrease,pad=320:240:(ow-iw)/2:(oh-ih)/2[v0];[1:v]scale=320:240:force_original_aspect_ratio=decrease,pad=320:240:(ow-iw)/2:(oh-ih)/2[v1];[2:v]scale=320:240:force_original_aspect_ratio=decrease,pad=320:240:(ow-iw)/2:(oh-ih)/2[v2];[3:v]scale=320:240:force_original_aspect_ratio=decrease,pad=320:240:(ow-iw)/2:(oh-ih)/2[v3];[v0][v1][v2][v3]xstack=inputs=4:layout=0_0|320_0|0_240|320_240[v]" \
  -map "[v]" -an -c:v libx264 -preset ultrafast -crf 28 -pix_fmt yuv420p "$WORK/four-person-mosaic.mp4"

# Mix the four mapped headsets so the AV input has actual audio; diarization
# labels remain separately sourced from each participant's headset channel.
ffmpeg -hide_banner -loglevel error -y \
  -i "$WORK/ES2010a.Headset-0.wav" -i "$WORK/ES2010a.Headset-1.wav" \
  -i "$WORK/ES2010a.Headset-2.wav" -i "$WORK/ES2010a.Headset-3.wav" \
  -filter_complex "[0:a][1:a][2:a][3:a]amix=inputs=4:duration=longest:normalize=0,alimiter=limit=0.95[a]" \
  -map "[a]" -c:a pcm_s16le -ar 16000 -ac 1 "$WORK/headset-mix.wav"
ffmpeg -hide_banner -loglevel error -y -i "$WORK/four-person-mosaic.mp4" -i "$WORK/headset-mix.wav" \
  -map 0:v:0 -map 1:a:0 -c:v copy -c:a aac -b:a 128k -shortest "$WORK/four-person-paired.mp4"

streams="$(ffprobe -v error -show_entries stream=codec_type -of csv=p=0 "$WORK/four-person-paired.mp4" | sort | tr '\n' ' ')"
if [[ "$streams" != *audio* || "$streams" != *video* ]]; then
 echo "Multi-person paired input is missing a stream: $streams"
 exit 1
fi

set +e
RUSTKLAP_DIARIZATION_MODEL_DIR="$MODEL_DIR" "$BIN" "$WORK/four-person-paired.mp4" \
  --transcript "$WORK/speech-activity.srt" --diarization "$WORK/speakers.json" \
  --speaker-aware --count 1 --min-seconds 25 --max-seconds 25 \
  --quality light --aspect-ratio 16:9 --out "$OUTPUT" 2>&1 | tee "$LOG"
status=${PIPESTATUS[0]}
set -e
if [[ "$status" -ne 0 ]]; then
 echo "RustKlap multi-person AV processing failed with exit code $status"
 exit "$status"
fi
test -s "$OUTPUT/clip_01.mp4"

# Score confident quadrant votes against the independently published mapping.
python3 - "$LOG" "$WORK/benchmark-result.txt" <<'PY'
import re,sys
from collections import defaultdict
from pathlib import Path
log=Path(sys.argv[1]).read_text(errors="replace")
expected={"ME":"top-left","ID":"top-right","UI":"bottom-left","PM":"bottom-right"}
votes=defaultdict(lambda:defaultdict(int))
for speaker,quadrant,count in re.findall(r"identity-vote speaker=(\w+) quadrant=(\w+-\w+) votes=(\d+)",log):
 if speaker in expected: votes[speaker][quadrant]+=int(count)
correct=total=covered=0
for speaker in expected:
 row=votes[speaker]; n=sum(row.values())
 if n: covered+=1
 total+=n; correct+=row.get(expected[speaker],0)
accuracy=(correct/total) if total else 0.0
if covered>=3 and accuracy>=0.70:
 result="result=multi-person-quadrant-match-pass"
elif total:
 result="result=multi-person-quadrant-match-inconclusive"
else:
 result="result=multi-person-no-confident-face-associations"
Path(sys.argv[2]).write_text(f"{result}\nparticipants_with_votes={covered}/4\ncorrect_quadrant_votes={correct}\ntotal_quadrant_votes={total}\nquadrant_vote_accuracy={accuracy:.4f}\n",encoding="utf-8")
print(Path(sys.argv[2]).read_text())
PY
echo "Multi-person benchmark uses channel-derived speaker labels and the official AMI camera map; it is not a human frame-by-frame annotation study."
