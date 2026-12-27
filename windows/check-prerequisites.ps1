$ErrorActionPreference = "Continue"

Write-Host "RustKlap prerequisite check" -ForegroundColor Cyan

$missing = @()
foreach ($tool in @("ffmpeg", "ffprobe")) {
    $localPath = Join-Path $PSScriptRoot ($tool + ".exe")
    if (Test-Path $localPath -PathType Leaf) {
        Write-Host "[OK] $tool -> $localPath (bundled)" -ForegroundColor Green
        continue
    }
    $found = Get-Command $tool -ErrorAction SilentlyContinue
    if ($found) {
        Write-Host "[OK] $tool -> $($found.Source) (PATH)" -ForegroundColor Green
    } else {
        Write-Host "[MISSING] $tool" -ForegroundColor Red
        $missing += $tool
    }
}

$whisperPath = Join-Path $PSScriptRoot "speech-runtime\whisper-cli.exe"
if (Test-Path $whisperPath -PathType Leaf) {
    Write-Host "[OK] whisper.cpp CPU runtime -> $whisperPath (bundled)" -ForegroundColor Green
} else {
    $whisper = Get-Command "whisper-cli" -ErrorAction SilentlyContinue
    if ($whisper) {
        Write-Host "[OPTIONAL OK] whisper-cli -> $($whisper.Source) (PATH)" -ForegroundColor Green
    } else {
        Write-Host "[OPTIONAL] Speech runtime not found. SRT transcript uploads remain available." -ForegroundColor DarkYellow
    }
}

$modelPath = Join-Path $PSScriptRoot "models\ggml-tiny.bin"
if (Test-Path $modelPath -PathType Leaf) {
    Write-Host "[OK] Bundled multilingual speech model found." -ForegroundColor Green
} else {
    Write-Host "[MISSING] Bundled multilingual speech model is missing. Re-extract the complete RustKlap release ZIP." -ForegroundColor Red
    $missing += "models/ggml-tiny.bin"
}

if ($missing.Count -gt 0) {
    Write-Host ""
    Write-Host "Required media tools are missing. Restore the bundled FFmpeg files or install FFmpeg." -ForegroundColor Yellow
    exit 1
}

Write-Host "Required media tools are ready." -ForegroundColor Green
exit 0
