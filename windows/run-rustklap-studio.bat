@echo off
setlocal
set "APP=%~dp0RustKlap.exe"
if not exist "%APP%" set "APP=%~dp0..\target\release\rustklap.exe"
if not exist "%APP%" (
  echo RustKlap.exe was not found.
  echo Use the packaged RustKlap Windows ZIP or build with cargo build --release.
  pause
  exit /b 1
)
set "DATA=%~dp0rustklap-data"
echo Starting RustKlap Studio at http://127.0.0.1:8787
echo Keep the RustKlap server window open while using the studio.
start "RustKlap Server" /min "%APP%" serve --port 8787 --data "%DATA%"
timeout /t 2 /nobreak >nul
start "" "http://127.0.0.1:8787"
echo.
echo RustKlap is running. Close the minimized RustKlap Server window to stop it.
endlocal
