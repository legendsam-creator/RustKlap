$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$root = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $root "target\release\rustklap.exe"
$downloads = Join-Path $root "dist\diarization-test-data"
New-Item -ItemType Directory -Force -Path $downloads | Out-Null
if (-not (Test-Path $exe -PathType Leaf)) { throw "Native RustKlap executable is missing." }

function Get-TestAudio([string]$Url, [string]$Path, [string]$ExpectedHash) {
    if (-not (Test-Path $Path -PathType Leaf)) {
        Write-Host "Downloading real multi-speaker test recording: $([System.IO.Path]::GetFileName($Path))"
        & curl.exe -fL --retry 3 --retry-delay 2 --progress-bar --output $Path $Url
        if ($LASTEXITCODE -ne 0) { throw "Test recording download failed: $Url" }
    }
    if ((Get-Item $Path).Length -lt 100000) { throw "Test recording is unexpectedly small: $Path" }
    if ($ExpectedHash) {
        $actual = (Get-FileHash -Path $Path -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -ne $ExpectedHash.ToLowerInvariant()) { throw "Test recording checksum mismatch for ${Path}: $actual" }
    }
    return $Path
}

# Liva AI Swahili-ASR public sample. CC BY 4.0; attribution is documented in
# docs/DIARIZATION-TEST-DATA.md. Naturally recorded conversational speech.
$swahili = Get-TestAudio "https://huggingface.co/datasets/liva-ai/swahili-asr/resolve/main/data/A_023_230.mp3?download=true" (Join-Path $downloads "A_023_230.mp3") "bc4ac8a52bc440e9583e3e6d11dac5cf1fb3646d74be25e8f44ec18ae39e5b24"

# DataHive open English conversation sample. Two consented speakers share a
# synchronized stereo recording. CC BY 4.0; attribution is documented in the
# test-data note. The diarizer receives the mixed mono signal as users' videos do.
$english = Get-TestAudio "https://huggingface.co/datasets/datahiveai/en-us-conversations-sample/resolve/main/preview/en_000001.ogg?download=true" (Join-Path $downloads "en_000001.ogg") ""

foreach ($case in @(
    @{ Name = "Kiswahili"; Audio = $swahili; Output = (Join-Path $downloads "swahili-speakers.json") },
    @{ Name = "English"; Audio = $english; Output = (Join-Path $downloads "english-speakers.json") }
)) {
    Write-Host "Running native diarization against real $($case.Name) conversation..."
    & $exe diarize $case.Audio --out $case.Output
    if ($LASTEXITCODE -ne 0) { throw "Native $($case.Name) diarization command failed" }
    if (-not (Test-Path $case.Output -PathType Leaf)) { throw "Native $($case.Name) diarization did not write JSON" }
    $document = Get-Content -Raw $case.Output | ConvertFrom-Json
    $speakers = @($document.segments | ForEach-Object { $_.speaker } | Sort-Object -Unique)
    if ($document.segments.Count -lt 2) { throw "Native $($case.Name) diarization returned too few speech segments" }
    if ($speakers.Count -lt 2) { throw "Native $($case.Name) diarization did not separate at least two speakers" }
    foreach ($segment in $document.segments) {
        if ($segment.start -lt 0 -or $segment.end -le $segment.start) {
            throw "Native $($case.Name) diarization emitted an invalid time range"
        }
    }
    Write-Host "$($case.Name) PASS: $($document.segments.Count) segments, $($speakers.Count) speakers."
}

Write-Host "Real-recording English and Kiswahili diarization tests passed."
