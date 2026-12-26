$ErrorActionPreference = "Continue"

Write-Host "RustKlap prerequisite check" -ForegroundColor Cyan

$missing = @()
foreach ($tool in @("ffmpeg", "ffprobe")) {
    $found = Get-Command $tool -ErrorAction SilentlyContinue
    if ($found) {
        Write-Host "[OK] $tool -> $($found.Source)" -ForegroundColor Green
    } else {
        Write-Host "[MISSING] $tool" -ForegroundColor Red
        $missing += $tool
    }
}

$whisper = Get-Command "whisper-cli" -ErrorAction SilentlyContinue
if ($whisper) {
    Write-Host "[OPTIONAL OK] whisper-cli -> $($whisper.Source)" -ForegroundColor Green
} else {
    Write-Host "[OPTIONAL] whisper-cli not found; provide an existing SRT transcript or install whisper.cpp for local transcription." -ForegroundColor DarkYellow
}

if ($missing.Count -gt 0) {
    Write-Host ""
    Write-Host "Install FFmpeg for Windows and add both ffmpeg.exe and ffprobe.exe to PATH." -ForegroundColor Yellow
    exit 1
}

Write-Host "Required media tools are ready." -ForegroundColor Green
exit 0
