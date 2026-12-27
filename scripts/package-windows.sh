#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
target="$root/target/x86_64-pc-windows-gnu/release/rustklap.exe"
stage="$root/dist/windows-x64"
package="$root/dist/RustKlap-windows-x64.zip"
ffmpeg_archive="ffmpeg-n9.1-63-g97bfcd7fe3-win64-lgpl-shared-9.1.zip"
ffmpeg_url="https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/autobuild-2026-12-26-12-40/$ffmpeg_archive"
ffmpeg_sha256="c87b9288b5b292f679f3da9ee9a2db9a32fada9166c6f491326b463c5e375494"
whisper_archive="whisper-bin-x64.zip"
whisper_url="https://github.com/ggml-org/whisper.cpp/releases/download/b5907/$whisper_archive"
whisper_sha256="ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b"
model_url="https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.bin"
model_sha256="be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21"

test -s "$target"
rm -rf "$stage" "$package" "$root/dist/ffmpeg-download" "$root/dist/whisper-download"
mkdir -p "$stage" "$root/dist/ffmpeg-download" "$root/dist/whisper-download"

cp "$target" "$stage/RustKlap.exe"
cp "$root/windows/run-rustklap-studio.bat" "$stage/"
cp "$root/windows/check-prerequisites.ps1" "$stage/"
cp "$root/LICENSE" "$stage/"

archive_path="$root/dist/ffmpeg-download/$ffmpeg_archive"
curl -fL --retry 3 --retry-delay 2 "$ffmpeg_url" -o "$archive_path"
printf '%s  %s\n' "$ffmpeg_sha256" "$archive_path" | sha256sum -c -
extract_dir="$root/dist/ffmpeg-download/extracted"
rm -rf "$extract_dir"
mkdir -p "$extract_dir"
unzip -q "$archive_path" -d "$extract_dir"
echo "Unpacked FFmpeg archive; top-level entries:"
find "$extract_dir" -mindepth 1 -maxdepth 3 -print | sed -n "1,30p"
ffmpeg_path="$(find "$extract_dir" -type f -iname 'ffmpeg.exe' -print -quit)"
if [[ -z "$ffmpeg_path" ]]; then
  echo "The pinned FFmpeg archive does not contain bin/ffmpeg.exe."
  exit 1
fi
ffmpeg_bin="$(dirname "$ffmpeg_path")"
test -s "$ffmpeg_bin/ffprobe.exe"
cp "$ffmpeg_bin/ffmpeg.exe" "$stage/ffmpeg.exe"
cp "$ffmpeg_bin/ffprobe.exe" "$stage/ffprobe.exe"
find "$ffmpeg_bin" -maxdepth 1 -type f -iname '*.dll' -exec cp {} "$stage/" \;
file "$stage/ffmpeg.exe" | grep -Fq "PE32+"
file "$stage/ffprobe.exe" | grep -Fq "PE32+"
dll_count="$(find "$stage" -maxdepth 1 -type f -iname '*.dll' | wc -l)"
test "$dll_count" -gt 0
echo "Windows FFmpeg package contains two PE32+ executables and $dll_count DLLs."

mkdir -p "$stage/FFmpeg-Licenses"
find "$(dirname "$ffmpeg_path")/.." -maxdepth 3 -type f \( -iname 'LICENSE*' -o -iname 'COPYING*' -o -iname 'README*' \) -exec cp -n {} "$stage/FFmpeg-Licenses/" \; || true
curl -fL --retry 3 -o "$stage/FFmpeg-Licenses/COPYING.LGPLv2.1" "https://raw.githubusercontent.com/FFmpeg/FFmpeg/n9.1/COPYING.LGPLv2.1"
cat > "$stage/FFmpeg-Licenses/FFmpeg-BUILD-NOTICE.txt" <<TXT
Bundled FFmpeg: $ffmpeg_archive
Distribution: BtbN FFmpeg Builds, Windows x64, LGPL shared variant
Release: https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/tag/autobuild-2026-12-26-12-40
Archive SHA-256: $ffmpeg_sha256
FFmpeg source: https://github.com/FFmpeg/FFmpeg/tree/n9.1
Build scripts and configuration: https://github.com/FFmpeg-Builds/FFmpeg-Builds/tree/master
The runtime is distributed as shared executables and DLLs. The FFmpeg LGPL
license text and any upstream license/readme files found in the release archive
are included in this folder. The bundled build is an LGPL variant and does not
include GPL-only libx264; RustKlap detects the available encoder and falls back
to the native MPEG-4 encoder when an H.264 encoder is unavailable.
TXT

# Bundle the pinned CPU runtime and multilingual model together. The release ZIP
# is self-contained: end users do not download or install speech assets.
whisper_path="$root/dist/whisper-download/$whisper_archive"
curl -fL --retry 3 --retry-delay 2 "$whisper_url" -o "$whisper_path"
printf '%s  %s\n' "$whisper_sha256" "$whisper_path" | sha256sum -c -
whisper_extract="$root/dist/whisper-download/extracted"
mkdir -p "$whisper_extract" "$stage/speech-runtime" "$stage/Whisper-Licenses"
unzip -q "$whisper_path" -d "$whisper_extract"
whisper_cli="$(find "$whisper_extract" -type f -iname 'whisper-cli.exe' -print -quit)"
if [[ -z "$whisper_cli" ]]; then
  echo "The pinned whisper.cpp archive does not contain whisper-cli.exe."
  find "$whisper_extract" -maxdepth 4 -type f | sed -n "1,80p"
  exit 1
fi
whisper_bin="$(dirname "$whisper_cli")"
cp "$whisper_cli" "$stage/speech-runtime/whisper-cli.exe"
find "$whisper_bin" -maxdepth 1 -type f -iname '*.dll' -exec cp {} "$stage/speech-runtime/" \;
file "$stage/speech-runtime/whisper-cli.exe" | grep -Fq "PE32+"
runtime_dll_count="$(find "$stage/speech-runtime" -maxdepth 1 -type f -iname '*.dll' | wc -l)"
test "$runtime_dll_count" -gt 0
curl -fL --retry 3 -o "$stage/Whisper-Licenses/LICENSE" "https://raw.githubusercontent.com/ggml-org/whisper.cpp/b5907/LICENSE"
test -s "$stage/Whisper-Licenses/LICENSE"
cat > "$stage/Whisper-Licenses/WHISPER-RUNTIME-NOTICE.txt" <<TXT
Bundled CPU runtime: whisper.cpp
Pinned upstream build: b5907
Archive: $whisper_archive
Archive SHA-256: $whisper_sha256
Source: https://github.com/ggml-org/whisper.cpp/tree/b5907
The multilingual tiny model is bundled at ../models/ggml-tiny.bin and its
SHA-256 is verified during packaging. Model weights are from the upstream
ggerganov/whisper.cpp model repository; see MODEL-WEIGHTS-NOTICE.txt.
TXT

mkdir -p "$stage/models"
model_path="$stage/models/ggml-tiny.bin"
curl -fL --retry 3 --retry-delay 2 "$model_url" -o "$model_path"
printf '%s  %s\\n' "$model_sha256" "$model_path" | sha256sum -c -
test -s "$model_path"

cat > "$stage/Whisper-Licenses/MODEL-WEIGHTS-NOTICE.txt" <<TXT
Model: Whisper multilingual tiny (ggml-tiny.bin)
Source: https://huggingface.co/ggerganov/whisper.cpp
Model file SHA-256: $model_sha256
The model is distributed under the MIT license as published by the
upstream whisper.cpp model repository. The upstream license text is included
in LICENSE in this folder; the source repository and model card are linked
above. Model weights are bundled unmodified.
TXT
curl -fL --retry 3 -o "$stage/Whisper-Licenses/MODEL-LICENSE" "https://raw.githubusercontent.com/ggml-org/whisper.cpp/b5907/LICENSE"
test -s "$stage/Whisper-Licenses/MODEL-LICENSE"

for dll in libgcc_s_seh-1.dll libwinpthread-1.dll; do
  dll_path="$(x86_64-w64-mingw32-gcc -print-file-name="$dll" 2>/dev/null || true)"
  if [[ -n "$dll_path" && "$dll_path" != "$dll" && -f "$dll_path" && ! -e "$stage/$dll" ]]; then
    cp "$dll_path" "$stage/"
  fi
done

cat > "$stage/README-WINDOWS.txt" <<'TXT'
RustKlap Studio — Windows x64

1. Extract this folder to a writable location.
2. Double-click run-rustklap-studio.bat.
3. RustKlap starts with transcription ready; the CPU runtime and multilingual
   English/Kiswahili tiny model are already included in this ZIP.
4. The launcher opens http://127.0.0.1:8787.
5. Keep the minimized RustKlap Server window open while editing.
6. Close that server window to stop the local studio.

FFmpeg, FFprobe, whisper.cpp and the verified speech model are bundled. No
separate installer, model download, Python environment or PATH configuration
is required.
All processing is local. Source videos and uploaded transcripts are removed from
temporary input storage after each render. Finished clips are stored in
rustklap-data beside the executable.

The bundled model is the small multilingual Whisper tiny model. Larger models
can improve recognition but need more memory and are not required. Speaker
diarization remains an optional external adapter; visual speaker framing is
experimental. See FFmpeg-Licenses and Whisper-Licenses for notices.
TXT

(
  cd "$root/dist"
  zip -qr "$(basename "$package")" windows-x64
)
test -s "$package"
test -s "$stage/speech-runtime/whisper-cli.exe"
test -s "$stage/models/ggml-tiny.bin"
test ! -e "$stage/setup-speech-model.ps1"
rm -rf "$root/dist/ffmpeg-download" "$root/dist/whisper-download"
echo "Created $package"
