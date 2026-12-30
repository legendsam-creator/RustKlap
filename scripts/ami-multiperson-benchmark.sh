#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MEETING_ID="${AMI_MEETING_ID:-ES2010a}"
WORK="${ROOT}/dist/ami-multiperson-benchmark"
BIN="${ROOT}/target/release/rustklap"
BASE="https://groups.inf.ed.ac.uk/ami/AMICorpusMirror/amicorpus/${MEETING_ID}"
CORPUS_DIR="${AMI_CORPUS_DIR:-}"
ANNOTATIONS="https://huggingface.co/datasets/ggfox00000/dia-AMICorpus-all/resolve/a249db53de253a3a0a864c93a51d613159dfec7c/ami_public_manual_1.6.2/segments"
WORD_ANNOTATIONS="https://huggingface.co/datasets/ggfox00000/dia-AMICorpus-all/resolve/a249db53de253a3a0a864c93a51d613159dfec7c/ami_public_manual_1.6.2/words"
MODEL_DIR="${ROOT}/dist/native-models/models/diarization"
OUTPUT="${WORK}/rustklap-output"
LOG="${WORK}/rustklap-speaker-face.log"
mkdir -p "$WORK"
command -v python3 >/dev/null
python3 "$ROOT/scripts/test_ami_word_timeline.py"
test -x "$BIN"
command -v ffmpeg >/dev/null
command -v ffprobe >/dev/null

# Camera and participant assignments come from the official AMI signal map
# for the selected meeting. Quadrants are fixed by the 2x2 mosaic layout.
declare -A CAMERA=(
  [A]="${AMI_CAMERA_A:-Closeup4}"
  [B]="${AMI_CAMERA_B:-Closeup2}"
  [C]="${AMI_CAMERA_C:-Closeup3}"
  [D]="${AMI_CAMERA_D:-Closeup1}"
)
declare -A PARTICIPANT=(
  [A]="${AMI_PARTICIPANT_A:-PM}"
  [B]="${AMI_PARTICIPANT_B:-ID}"
  [C]="${AMI_PARTICIPANT_C:-UI}"
  [D]="${AMI_PARTICIPANT_D:-ME}"
)
declare -A CAMERA_SEEN=()
for speaker in A B C D; do
  camera="${CAMERA[$speaker]}"
  [[ "$camera" =~ ^Closeup[1-4]$ ]] || { echo "Invalid camera for speaker $speaker: $camera" >&2; exit 1; }
  [[ -z "${CAMERA_SEEN[$camera]:-}" ]] || { echo "Duplicate camera assignment: $camera" >&2; exit 1; }
  CAMERA_SEEN[$camera]=1
done
if [[ ! "$MEETING_ID" =~ ^[A-Z]{2}[0-9]{4}[a-z]$ ]]; then
  echo "Invalid AMI meeting ID: $MEETING_ID" >&2
  exit 1
fi
export AMI_MEETING_ID="$MEETING_ID"
export AMI_CAMERA_A="${CAMERA[A]}" AMI_CAMERA_B="${CAMERA[B]}" AMI_CAMERA_C="${CAMERA[C]}" AMI_CAMERA_D="${CAMERA[D]}"
export AMI_PARTICIPANT_A="${PARTICIPANT[A]}" AMI_PARTICIPANT_B="${PARTICIPANT[B]}" AMI_PARTICIPANT_C="${PARTICIPANT[C]}" AMI_PARTICIPANT_D="${PARTICIPANT[D]}"
echo "Running AMI ${MEETING_ID} with camera map: A=${CAMERA[A]}, B=${CAMERA[B]}, C=${CAMERA[C]}, D=${CAMERA[D]}"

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
    cp "$CORPUS_DIR/video/${MEETING_ID}.$camera.avi" "$WORK/${MEETING_ID}.$camera.avi"
    cp "$CORPUS_DIR/segments/${MEETING_ID}.$speaker.segments.xml" "$WORK/${MEETING_ID}.$speaker.segments.xml"
    cp "$CORPUS_DIR/words/${MEETING_ID}.$speaker.words.xml" "$WORK/${MEETING_ID}.$speaker.words.xml"
  else
    download "$BASE/video/${MEETING_ID}.$camera.avi" "$WORK/${MEETING_ID}.$camera.avi"
    download "$ANNOTATIONS/${MEETING_ID}.$speaker.segments.xml" "$WORK/${MEETING_ID}.$speaker.segments.xml"
    download "$WORD_ANNOTATIONS/${MEETING_ID}.$speaker.words.xml" "$WORK/${MEETING_ID}.$speaker.words.xml"
  fi
done
if [[ -n "$CORPUS_DIR" ]]; then
  cp "$CORPUS_DIR/audio/${MEETING_ID}.Mix-Headset.wav" "$WORK/${MEETING_ID}.Mix-Headset.wav"
else
  download "https://groups.inf.ed.ac.uk/ami/AMICorpusMirror/amicorpus/HeadsetAudio/${MEETING_ID}.Mix-Headset.wav" "$WORK/${MEETING_ID}.Mix-Headset.wav"
fi

# AMI camera recordings can end at slightly different points. Validate the
# shared timeline interval, then constrain reference turns to that interval.
COMMON_DURATION="$(python3 - "$WORK" "$MEETING_ID" <<'PY'
import json, subprocess, sys
from fractions import Fraction
from pathlib import Path

root=Path(sys.argv[1])
meeting_id=sys.argv[2]
def probe(path, selector):
    result=subprocess.check_output([
        "ffprobe","-v","error","-select_streams",selector,
        "-show_entries","stream=start_time,duration,r_frame_rate,avg_frame_rate:format=start_time,duration",
        "-of","json",str(path)
    ],text=True)
    payload=json.loads(result)
    if not payload.get("streams"):
        raise SystemExit(f"No {selector} stream in {path.name}")
    stream=payload["streams"][0]
    fmt=payload.get("format",{})
    start=float(stream.get("start_time",fmt.get("start_time",0.0)))
    duration=float(fmt.get("duration",stream.get("duration",0.0)))
    return start,duration,stream.get("r_frame_rate"),stream.get("avg_frame_rate")

cameras=[]
for name in ["Closeup1","Closeup2","Closeup3","Closeup4"]:
    path=root/f"{meeting_id}.{name}.avi"
    start,duration,r_fps,avg_fps=probe(path,"v:0")
    cameras.append((name,start,duration,r_fps,avg_fps))
audio_path=root/f"{meeting_id}.Mix-Headset.wav"
audio_start,audio_duration,_,_=probe(audio_path,"a:0")
starts=[item[1] for item in cameras]
common=min(item[2] for item in cameras)
spread=max(item[2] for item in cameras)-common
start_spread=max(starts)-min(starts)
if common<60:
    raise SystemExit(f"AMI common camera overlap is unexpectedly short: {cameras}")
if spread>15.0:
    raise SystemExit(f"AMI camera duration spread exceeds 15 seconds: {cameras}")
if start_spread>0.04 or max(abs(value) for value in starts)>0.04:
    raise SystemExit(f"AMI camera start PTS are not aligned within one 25-fps frame: {cameras}")
if abs(audio_start)>0.05 or abs(audio_start-min(starts))>0.05:
    raise SystemExit(f"AMI headset mix start PTS is not aligned within 50ms: audio_start={audio_start:.6f}, cameras={cameras}")
rates={item[3] for item in cameras}
if len(rates)!=1:
    raise SystemExit(f"AMI camera frame-rate declarations differ: {cameras}")
try:
    fps=float(Fraction(next(iter(rates))))
except (ValueError, ZeroDivisionError):
    raise SystemExit(f"Could not parse AMI camera frame rate: {rates}")
if abs(fps-25.0)>0.01:
    raise SystemExit(f"Expected synchronized 25-fps AMI close-ups, got {fps}: {cameras}")
if audio_duration+0.25<common:
    raise SystemExit(f"AMI headset mix does not cover the common camera interval: audio={audio_duration:.2f}s cameras={cameras}")
print(f"{common:.3f}")
print(
    "Validated synchronized inputs:",
    ", ".join(f"{n} start={s:.3f}s duration={d:.2f}s fps={r}" for n,s,d,r,a in cameras),
    f"audio start={audio_start:.3f}s duration={audio_duration:.2f}s",
    file=sys.stderr
)
PY
)"
test -n "$COMMON_DURATION"
echo "Using synchronized common interval: ${COMMON_DURATION}s"

# Convert AMI's manual speaker-turn annotations to the same bounded interval
# used by the mosaic and paired headset audio.
python3 - "$WORK" "$COMMON_DURATION" "$ROOT/scripts" "$MEETING_ID" <<'PY'
import json, os, sys
from collections import defaultdict
from pathlib import Path
sys.path.insert(0, sys.argv[3])
from ami_word_timeline import build_speech_intervals

root=Path(sys.argv[1])
media_duration=float(sys.argv[2])
meeting_id=sys.argv[4]
raw=[]
word_counts={}
for speaker in ["A","B","C","D"]:
 segment_path=root/f"{meeting_id}.{speaker}.segments.xml"
 word_path=root/f"{meeting_id}.{speaker}.words.xml"
 intervals,count=build_speech_intervals(
  segment_path,word_path,speaker,media_duration,
  pad_before=0.08,pad_after=0.08,merge_gap=0.16
 )
 if count<100:
  raise SystemExit(f"Insufficient timed word annotations for {speaker}: {count}")
 word_counts[speaker]=count
 raw.extend(intervals)
 print(f"Speaker {speaker}: {count} accepted words, {len(intervals)} merged intervals.")

# Overlapping word activity is ambiguous. Only single-speaker intervals are
# accepted as active evidence; all other labelled spans are excluded.
boundaries=sorted({point for item in raw for point in (item["start"],item["end"])})
exclusive=[]
for left,right in zip(boundaries,boundaries[1:]):
 if right-left<0.08:
  continue
 active={item["speaker"] for item in raw if item["start"]<right and item["end"]>left}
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
  raise SystemExit(f"Insufficient exclusive word-timed speech for {speaker}: {turn_counts[speaker]} intervals, {coverage[speaker]:.2f}s")

(root/"speakers.json").write_text(json.dumps({"segments":exclusive},indent=2),encoding="utf-8")
camera_quadrants={
 "Closeup1":"top-left",
 "Closeup2":"top-right",
 "Closeup3":"bottom-left",
 "Closeup4":"bottom-right"
}
mapping={
 speaker:{
  "participant":os.environ[f"AMI_PARTICIPANT_{speaker}"],
  "camera":os.environ[f"AMI_CAMERA_{speaker}"],
  "quadrant":camera_quadrants[os.environ[f"AMI_CAMERA_{speaker}"]]
 }
 for speaker in ["A","B","C","D"]
}
(root/"reference-identities.json").write_text(json.dumps(mapping,indent=2),encoding="utf-8")

def stamp(t):
 ms=round(max(0,t)*1000)
 h,ms=divmod(ms,3600000)
 m,ms=divmod(ms,60000)
 sec,ms=divmod(ms,1000)
 return f"{h:02}:{m:02}:{sec:02},{ms:03}"

window_seconds=180.0
candidate_windows=[]
for start in range(0,max(1,int(media_duration-window_seconds)+1)):
 coverage_window={speaker:sum(max(0.0,min(item["end"],start+window_seconds)-max(item["start"],start)) for item in exclusive if item["speaker"]==speaker) for speaker in ["A","B","C","D"]}
 values=list(coverage_window.values())
 candidate_windows.append((min(values),max(values)-min(values),sum(values),start,coverage_window))
if not candidate_windows:
 raise SystemExit("Could not find a synchronized four-participant benchmark window.")
best_minimum=max(item[0] for item in candidate_windows)
balanced=[item for item in candidate_windows if item[0]>=best_minimum-1.0]
minimum,spread,total,selected_start,selected_coverage=min(balanced,key=lambda item:(item[1],-item[2],item[3]))
if minimum<10.0:
 raise SystemExit("Could not find 180 seconds with at least 10 seconds of exclusive word-timed speech from every participant.")
window_start=float(selected_start)
window_end=window_start+window_seconds
window_reference=[]
for item in raw:
 left=max(item["start"],window_start)
 right=min(item["end"],window_end)
 if right-left>=0.08:
  window_reference.append({"start":round(left-window_start,3),"end":round(right-window_start,3),"speaker":item["speaker"]})
window_coverage={speaker:sum(item["end"]-item["start"] for item in exclusive if item["speaker"]==speaker and item["start"]<window_end and item["end"]>window_start) for speaker in ["A","B","C","D"]}
(root/"speakers-benchmark.json").write_text(json.dumps({"segments":window_reference},indent=2),encoding="utf-8")
(root/"benchmark-window.srt").write_text(f"1\n{stamp(0)} --> {stamp(window_seconds)}\nFour participant camera association acceptance window for {meeting_id}\n",encoding="utf-8")
(root/"benchmark-window.json").write_text(json.dumps({"start":window_start,"end":window_end,"seconds":window_seconds,"exclusive_speech_seconds":window_coverage,"word_counts":word_counts,"raw_word_intervals":len(raw),"exclusive_intervals":len(exclusive)},indent=2),encoding="utf-8")
print(f"Word-timed shared window: {window_start:.0f}-{window_end:.0f}s; "+", ".join(f"{s}={window_coverage[s]:.2f}s" for s in ["A","B","C","D"])+f"; {len(window_reference)} raw intervals, {len(exclusive)} exclusive intervals.")

for speaker in ["A","B","C","D"]:
 turns=[item for item in exclusive if item["speaker"]==speaker]
 (root/f"speakers-{speaker}.json").write_text(json.dumps({"segments":turns},indent=2),encoding="utf-8")
 blocks=[f"{i}\n{stamp(item['start'])} --> {stamp(item['end'])}\nSpeech {speaker}\n" for i,item in enumerate(turns,1)]
 (root/f"speech-activity-{speaker}.srt").write_text("\n".join(blocks),encoding="utf-8")
 print(f"Participant {speaker}: {len(turns)} exclusive word-timed intervals, {coverage[speaker]:.2f}s full-meeting activity.")
print(f"Prepared {len(exclusive)} exclusive intervals from {sum(word_counts.values())} accepted word timings.")
PY
# Four synchronized close-ups form a 2x2 mosaic:
# The fixed tile order is Closeup1, Closeup2, Closeup3, Closeup4; the official session map determines the speakers.
ffmpeg -hide_banner -loglevel error -y \
  -i "$WORK/${MEETING_ID}.Closeup1.avi" -i "$WORK/${MEETING_ID}.Closeup2.avi" \
  -i "$WORK/${MEETING_ID}.Closeup3.avi" -i "$WORK/${MEETING_ID}.Closeup4.avi" \
  -filter_complex "[0:v]scale=320:240:force_original_aspect_ratio=decrease,pad=320:240:(ow-iw)/2:(oh-ih)/2[v0];[1:v]scale=320:240:force_original_aspect_ratio=decrease,pad=320:240:(ow-iw)/2:(oh-ih)/2[v1];[2:v]scale=320:240:force_original_aspect_ratio=decrease,pad=320:240:(ow-iw)/2:(oh-ih)/2[v2];[3:v]scale=320:240:force_original_aspect_ratio=decrease,pad=320:240:(ow-iw)/2:(oh-ih)/2[v3];[v0][v1][v2][v3]xstack=inputs=4:layout=0_0|320_0|0_240|320_240[v]" \
  -map "[v]" -t "$COMMON_DURATION" -an -c:v libx264 -preset ultrafast -crf 28 -pix_fmt yuv420p "$WORK/four-person-mosaic.mp4"

# Pair the actual synchronized headset mix with the four-person video.
ffmpeg -hide_banner -loglevel error -y -i "$WORK/four-person-mosaic.mp4" \
  -i "$WORK/${MEETING_ID}.Mix-Headset.wav" -map 0:v:0 -map 1:a:0 \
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
python3 - "$LOG" "$WORK/benchmark-result.txt" "$MEETING_ID" <<'PY'
import os, re, sys
from collections import defaultdict
from pathlib import Path

log=Path(sys.argv[1]).read_text(errors="replace")
camera_quadrants={
 "Closeup1":"top-left",
 "Closeup2":"top-right",
 "Closeup3":"bottom-left",
 "Closeup4":"bottom-right"
}
expected={
 speaker:camera_quadrants[os.environ[f"AMI_CAMERA_{speaker}"]]
 for speaker in ["A","B","C","D"]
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
meeting_id=sys.argv[3]
result="result=multi-person-four-way-speaker-face-pass" if passed else "result=multi-person-speaker-face-inconclusive"
lines=[
 result,
 f"participants_with_repeated_votes={len(predicted)}/4",
 f"correct_quadrant_votes={correct}",
 f"total_quadrant_votes={total}",
 f"quadrant_vote_accuracy={accuracy:.4f}",
 f"unique_quadrant_predictions={unique_mapping}",
 f"meeting_id={meeting_id}",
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
