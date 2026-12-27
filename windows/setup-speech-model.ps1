$ErrorActionPreference = "Stop"

$ModelName = "ggml-tiny.bin"
$ModelUrl = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.bin"
$ExpectedSha256 = "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21"
$ModelsDir = Join-Path $PSScriptRoot "models"
$ModelPath = Join-Path $ModelsDir $ModelName
$TempPath = Join-Path $ModelsDir ($ModelName + ".download")

Write-Host ""
Write-Host "RustKlap speech model setup" -ForegroundColor Cyan
Write-Host "One multilingual English/Kiswahili model; approximately 78 MB."
Write-Host "It is stored locally and is not uploaded with your videos."
Write-Host ""

if (Test-Path $ModelPath -PathType Leaf) {
    $currentHash = (Get-FileHash -LiteralPath $ModelPath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($currentHash -eq $ExpectedSha256) {
        Write-Host "[OK] Verified speech model already installed." -ForegroundColor Green
        exit 0
    }
    Write-Host "[WARNING] Existing model failed its checksum and will be replaced." -ForegroundColor Yellow
}

$answer = Read-Host "Download the speech model now? [Y/n]"
if ($answer -and $answer.Trim().ToLowerInvariant() -notin @("y", "yes")) {
    Write-Host "Skipped. You can still upload an SRT transcript."
    exit 0
}

try {
    New-Item -ItemType Directory -Force -Path $ModelsDir | Out-Null
    Remove-Item -LiteralPath $TempPath -Force -ErrorAction SilentlyContinue
    Write-Host "Downloading from the official whisper.cpp model repository..."
    Invoke-WebRequest -Uri $ModelUrl -OutFile $TempPath -UseBasicParsing
    $downloadHash = (Get-FileHash -LiteralPath $TempPath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($downloadHash -ne $ExpectedSha256) {
        throw "Model checksum mismatch. The downloaded file will not be installed."
    }
    Move-Item -LiteralPath $TempPath -Destination $ModelPath -Force
    Write-Host "[OK] Speech model installed and SHA-256 verified." -ForegroundColor Green
    Write-Host "English and Kiswahili transcription are ready."
    exit 0
} catch {
    Remove-Item -LiteralPath $TempPath -Force -ErrorAction SilentlyContinue
    Write-Host "[ERROR] $($_.Exception.Message)" -ForegroundColor Red
    Write-Host "RustKlap can still create clips when you provide an SRT transcript."
    exit 1
}
