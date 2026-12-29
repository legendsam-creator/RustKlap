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
echo "Using synchronized common interval: \${COMMON_DURATION}s"

# Convert AMI's manual speaker-turn annotations to the same bounded interval
# used by the mosaic and paired headset audio.
python3 - "$WORK" "$COMMON_DURATION" <<'PY'
import json,math,sys,xml.etree.ElementTree as ET
from pathlib import Path
root=Path(sys.argv[1])
media_duration=float(sys.argv[2])
segments=[]
trimmed=0
discarded=0
for speaker in ["A","B","C","D"]:
 path=root/f"ES2010a.{speaker}.segments.xml"
 tree=ET.parse(path)
 for node in tree.getroot().iter():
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
   discarded+=1
   continue
  if end>media_duration:
   end=media_duration
   trimmed+=1
  if end-start<0.08:
   discarded+=1
   continue
  segments.append({"start":start,"end":end,"speaker":speaker})
segments.sort(key=lambda x:x["start"])
speakers={s["speaker"] for s in segments}
if speakers!={"A","B","C","D"}:
 raise SystemExit(f"Manual AMI reference did not include all four participants in the synchronized interval: {sorted(speakers)}")
if len(segments)<20:
 raise SystemExit(f"Unexpectedly few in-range manual speaker segments: {len(segments)}")
(root/"speakers.json").write_text(json.dumps({"segments":segments},indent=2),encoding="utf-8")
mapping={
 "A":{"participant":"PM","camera":"Closeup4","quadrant":"bottom-right"},
 "B":{"participant":"ID","camera":"Closeup2","quadrant":"top-right"},
 "C":{"participant":"UI","camera":"Closeup3","quadrant":"bottom-left"},
 "D":{"participant":"ME","camera":"Closeup1","quadrant":"top-left"}
}
(root/"reference-identities.json").write_text(json.dumps(mapping,indent=2),encoding="utf-8")
def stamp(t):
 ms=round(max(0,t)*1000); h,ms=divmod(ms,3600000); m,ms=divmod(ms,60000); sec,ms=divmod(ms,1000)
 return f"{h:02}:{m:02}:{sec:02},{ms:03}"
blocks=[]
for item in segments:
 blocks.append(f"{len(blocks)+1}\n{stamp(item['start'])} --> {stamp(item['end'])}\nSpeech {item['speaker']}\n")
(root/"speech-activity.srt").write_text("\n".join(blocks),encoding="utf-8")
print(f"Loaded {len(segments)} in-range manually annotated speech turns across participants {','.join(sorted(speakers))}.")
print(f"Boundary normalization: clipped={trimmed}, discarded_after_video_end_or_too_short={discarded}, video_duration={media_duration:.3f}s.")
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

set +e
RUSTKLAP_DIARIZATION_MODEL_DIR="$MODEL_DIR" "$BIN" "$WORK/four-person-paired.mp4" \
  --transcript "$WORK/speech-activity.srt" --diarization "$WORK/speakers.json" \
  --speaker-aware --count 8 --min-seconds 25 --max-seconds 25 \
  --quality light --aspect-ratio 16:9 --out "$OUTPUT" 2>&1 | tee "$LOG"
status=${PIPESTATUS[0]}
set -e
if [[ "$status" -ne 0 ]]; then
 echo "RustKlap multi-person AV processing failed with exit code $status"
 exit "$status"
fi
test -s "$OUTPUT/clip_01.mp4"

# Compare confident face-to-quadrant votes with the independently labelled
# camera positions. Inconclusive remains a valid benchmark outcome, not a pass.
python3 - "$LOG" "$WORK/benchmark-result.txt" <<'PY'
import re,sys
from collections import defaultdict
from pathlib import Path
log=Path(sys.argv[1]).read_text(errors="replace")
expected={"D":"top-left","B":"top-right","C":"bottom-left","A":"bottom-right"}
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
if result != "result=multi-person-quadrant-match-pass":
 raise SystemExit("Four-participant face-association benchmark did not meet its release gate (at least 3 participants represented and >=70% correct quadrant votes).")
PY
echo "Reference labels are manually transcribed AMI speaker turns plus the official session-specific camera/participant map. This is not a human frame-by-frame face annotation study."
