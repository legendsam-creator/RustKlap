#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
target="$root/target/x86_64-pc-windows-gnu/release/rustklap.exe"
stage="$root/dist/windows-x64"
package="$root/dist/RustKlap-windows-x64.zip"
ffmpeg_archive="ffmpeg-n9.1-63-g97bfcd7fe3-win64-lgpl-shared-9.1.zip"
ffmpeg_url="https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/autobuild-2026-12-26-12-40/$ffmpeg_archive"
ffmpeg_sha256="c87b9288b5b292f679f3da9ee9a2db9a32fada9166c6f491326b463c5e375494"

test -s "$target"
rm -rf "$stage" "$package" "$root/dist/ffmpeg-download"
mkdir -p "$stage" "$root/dist/ffmpeg-download"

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
if ! "$stage/ffmpeg.exe" -version >"$root/dist/ffmpeg-version.txt" 2>&1; then
  echo "Bundled ffmpeg.exe cannot start; its runtime DLL set may be incomplete:"
  cat "$root/dist/ffmpeg-version.txt"
  exit 1
fi
filters="$("$stage/ffmpeg.exe" -hide_banner -filters 2>&1)" || {
  echo "Bundled FFmpeg could not list filters:"
  printf '%s\n' "$filters"
  exit 1
}
for filter in subtitles xfade; do
  if ! printf '%s\n' "$filters" | grep -Eq "[[:space:]]$filter[[:space:]]"; then
    echo "Bundled FFmpeg is missing required filter: $filter"
    printf '%s\n' "$filters" | grep -E 'subtitles|xfade' || true
    exit 1
  fi
done
encoders="$("$stage/ffmpeg.exe" -hide_banner -encoders 2>&1)" || {
  echo "Bundled FFmpeg could not list encoders:"
  printf '%s\n' "$encoders"
  exit 1
}
for encoder in mpeg4 aac; do
  if ! printf '%s\n' "$encoders" | grep -Eq "[[:space:]]$encoder[[:space:]]"; then
    echo "Bundled FFmpeg is missing required encoder: $encoder"
    printf '%s\n' "$encoders" | grep -E 'mpeg4|aac' || true
    exit 1
  fi
done
"$stage/ffprobe.exe" -version >/dev/null
rm -f "$root/dist/ffmpeg-version.txt"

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

cat > "$stage/README-WINDOWS.txt" <<'TXT'
RustKlap Studio — Windows x64

1. Extract this folder to a writable location. FFmpeg and FFprobe are bundled,
   together with their required DLLs; the launcher uses this local copy first.
2. Double-click run-rustklap-studio.bat. The launcher checks FFmpeg and FFprobe,
   starts the local server, and waits for the health endpoint before opening a browser.
3. The browser studio opens at http://127.0.0.1:8787.
4. Keep the minimized RustKlap Server window open while editing.
5. Close that server window to stop the local studio.

The application processes videos locally. It does not upload them to a cloud service.
Temporary source video and transcript uploads are removed after each render. Finished
clips are stored in the rustklap-data folder beside the executable.

Whisper transcription is optional. Install whisper.cpp separately and enter the
local model file path in the studio, or provide an SRT transcript. English is the
default; Kiswahili needs a multilingual model (not an English-only model).

RustKlap currently provides English and Kiswahili-first UI/transcription selection,
transcript-based clip ranking, karaoke captions, optional opening title overlays,
per-clip transcript/trim/reframe edits, clip splitting, clip ordering and local
sequence export. Ranking is heuristic, face tracking is experimental and does not
detect the active speaker. Other languages and social publishing are not included.
See FFmpeg-Licenses for bundled third-party notices and licence information.
TXT

for dll in libgcc_s_seh-1.dll libwinpthread-1.dll; do
  dll_path="$(x86_64-w64-mingw32-gcc -print-file-name="$dll" 2>/dev/null || true)"
  if [[ -n "$dll_path" && "$dll_path" != "$dll" && -f "$dll_path" && ! -e "$stage/$dll" ]]; then
    cp "$dll_path" "$stage/"
  fi
done

(
  cd "$root/dist"
  zip -qr "$(basename "$package")" windows-x64
)
test -s "$package"
rm -rf "$root/dist/ffmpeg-download"
echo "Created $package"
