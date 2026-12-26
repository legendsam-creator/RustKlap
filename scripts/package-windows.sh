#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
target="$root/target/x86_64-pc-windows-gnu/release/rustklap.exe"
stage="$root/dist/windows-x64"
package="$root/dist/RustKlap-windows-x64.zip"

test -s "$target"
rm -rf "$stage" "$package"
mkdir -p "$stage"

cp "$target" "$stage/RustKlap.exe"
cp "$root/windows/run-rustklap-studio.bat" "$stage/"
cp "$root/windows/check-prerequisites.ps1" "$stage/"
cp "$root/LICENSE" "$stage/"

cat > "$stage/README-WINDOWS.txt" <<'TXT'
RustKlap Studio — Windows x64

1. Install FFmpeg for Windows and add ffmpeg.exe and ffprobe.exe to PATH.
   RustKlap uses FFmpeg's subtitles/libass filter for caption rendering.
2. Extract this folder to a writable location.
3. Double-click run-rustklap-studio.bat. The launcher checks FFmpeg and FFprobe,
   starts the local server, and waits for the health endpoint before opening a browser.
4. The browser studio opens at http://127.0.0.1:8787.
5. Keep the minimized RustKlap Server window open while editing.
6. Close that server window to stop the local studio.

The application processes videos locally. It does not upload them to a cloud service.
Temporary source video and transcript uploads are removed after each render. Finished
clips are stored in the rustklap-data folder beside the executable.

Whisper transcription is optional. Install whisper.cpp separately and enter the
local model file path in the studio, or provide an SRT transcript. English is the
default; Kiswahili needs a multilingual model (not an English-only model).

RustKlap currently provides English and Kiswahili-first UI/transcription selection,
transcript-based clip ranking, karaoke captions, optional opening title overlays,
per-clip transcript/trim/reframe edits, clip ordering and local sequence export.
Ranking is heuristic, face tracking is experimental and does not detect the active
speaker. Other languages and social publishing are not included in this release.
TXT

for dll in libgcc_s_seh-1.dll libwinpthread-1.dll; do
  dll_path="$(x86_64-w64-mingw32-gcc -print-file-name="$dll" 2>/dev/null || true)"
  if [[ -n "$dll_path" && "$dll_path" != "$dll" && -f "$dll_path" ]]; then
    cp "$dll_path" "$stage/"
  fi
done

(
  cd "$root/dist"
  zip -qr "$(basename "$package")" windows-x64
)
test -s "$package"
echo "Created $package"
