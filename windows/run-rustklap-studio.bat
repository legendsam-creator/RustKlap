@echo off
setlocal
cd /d "%~dp0.."
if not exist "target\release\rustklap.exe" (
  echo RustKlap is not built yet.
  echo Run: cargo build --release
  pause
  exit /b 1
)
echo Starting RustKlap Studio at http://127.0.0.1:8787
echo Keep this window open while using the browser studio.
start "" "http://127.0.0.1:8787"
target\release\rustklap.exe serve --port 8787 --data rustklap-data
endlocal
