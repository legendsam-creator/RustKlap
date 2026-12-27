@echo off
setlocal
cd /d "%~dp0"
set "PATH=%~dp0speech-runtime;%~dp0;%PATH%"
set "APP=%~dp0RustKlap.exe"
if not exist "%APP%" set "APP=%~dp0..\target\release\rustklap.exe"
if not exist "%APP%" (
  echo RustKlap.exe was not found.
  echo Use the packaged RustKlap Windows ZIP or build with cargo build --release.
  pause
  exit /b 1
)
set "DATA=%~dp0rustklap-data"
echo Checking required media tools...
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0check-prerequisites.ps1"
if errorlevel 1 (
  echo.
  echo RustKlap cannot start until FFmpeg and FFprobe are available.
  pause
  exit /b 1
)
if exist "%~dp0speech-runtime\whisper-cli.exe" (
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0setup-speech-model.ps1"
  if errorlevel 1 (
    echo.
    echo Speech setup was not completed. You can still use uploaded SRT transcripts.
  )
)
echo Starting RustKlap Studio at http://127.0.0.1:8787
echo Keep the RustKlap server window open while using the studio.
start "RustKlap Server" /min "%APP%" serve --port 8787 --data "%DATA%"
powershell.exe -NoProfile -Command "$ready=$false; for($i=0; $i -lt 30; $i++){try{$h=Invoke-RestMethod -TimeoutSec 1 -Uri 'http://127.0.0.1:8787/api/health'; if($h.ok -and $h.ffmpeg -and $h.ffprobe){$ready=$true; break}}catch{}; Start-Sleep -Milliseconds 500}; if(-not $ready){exit 1}"
if errorlevel 1 (
  echo.
  echo RustKlap did not become ready at http://127.0.0.1:8787.
  echo Check the minimized RustKlap Server window for an error.
  pause
  exit /b 1
)
start "" "http://127.0.0.1:8787"
echo.
echo RustKlap is ready. Close the minimized RustKlap Server window to stop it.
endlocal
