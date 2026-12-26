$ErrorActionPreference = "Continue"

Write-Host "RustKlap prerequisite check" -ForegroundColor Cyan

foreach ($tool in @("cargo", "rustc", "ffmpeg", "ffprobe")) {
    $found = Get-Command $tool -ErrorAction SilentlyContinue
    if ($found) {
        Write-Host "[OK] $tool -> $($found.Source)" -ForegroundColor Green
    } else {
        Write-Host "[MISSING] $tool" -ForegroundColor Yellow
    }
}

$whisper = Get-Command "whisper-cli" -ErrorAction SilentlyContinue
if ($whisper) {
    Write-Host "[OPTIONAL OK] whisper-cli -> $($whisper.Source)" -ForegroundColor Green
} else {
    Write-Host "[OPTIONAL] whisper-cli not found; supply an existing .srt transcript instead." -ForegroundColor DarkYellow
}
