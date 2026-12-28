$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$root = Split-Path -Parent $PSScriptRoot
$target = Join-Path $root "target\release\rustklap.exe"
$dist = Join-Path $root "dist"
$stage = Join-Path $dist "windows-x64"
$package = Join-Path $dist "RustKlap-windows-x64-native.zip"
$downloads = Join-Path $dist "native-downloads"
if (-not (Test-Path $target -PathType Leaf)) { throw "Native RustKlap.exe was not built." }

$ffmpegArchive = "ffmpeg-n9.1-63-g97bfcd7fe3-win64-lgpl-shared-9.1.zip"
$ffmpegUrl = "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/autobuild-2026-12-26-12-40/$ffmpegArchive"
$ffmpegHash = "c87b9288b5b292f679f3da9ee9a2db9a32fada9166c6f491326b463c5e375494"
$whisperArchive = "whisper-bin-x64.zip"
$whisperUrl = "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/$whisperArchive"
$whisperHash = "ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b"
$whisperModelUrl = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.bin"
$whisperModelHash = "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21"
$segmentationArchiveHash = "24615ee884c897d9d2ba09bb4d30da6bb1b15e685065962db5b02e76e4996488"
$segmentationModelHash = "d582f4b4c6b48205de7e0643c57df0df5615a3c176189be3fc461e9d18827b5d"
$embeddingName = "3dspeaker_speech_eres2net_base_sv_zh-cn_3dspeaker_16k.onnx"
$embeddingRevision = "0743f301363dec56491a490f6d6cbc9d67f9a3bf"
$embeddingUrl = "https://huggingface.co/csukuangfj/speaker-embedding-models/resolve/$embeddingRevision/$($embeddingName)?download=true"
$embeddingHash = "1a331345f04805badbb495c775a6ddffcdd1a732567d5ec8b3d5749e3c7a5e4b"
$embeddingSize = 39593761

function Get-ReliableTextFile([string]$Url, [string]$Path) {
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $Path) | Out-Null
    if ((Test-Path $Path -PathType Leaf) -and (Get-Item $Path).Length -gt 0) {
        return $Path
    }
    Remove-Item -Force $Path -ErrorAction SilentlyContinue
    Write-Host "Fetching small release metadata/license file: $([System.IO.Path]::GetFileName($Path))"
    & curl.exe -fL --retry 8 --retry-all-errors --retry-delay 5 --connect-timeout 30 --max-time 180 --output $Path $Url
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path $Path -PathType Leaf) -or (Get-Item $Path).Length -eq 0) {
        Remove-Item -Force $Path -ErrorAction SilentlyContinue
        throw "Could not fetch required release metadata file: $Url"
    }
    return $Path
}

function Get-VerifiedDownload([string]$Url, [string]$Path, [string]$ExpectedHash) {
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $Path) | Out-Null
    if (Test-Path $Path -PathType Leaf) {
        $cachedHash = (Get-FileHash -Path $Path -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($cachedHash -eq $ExpectedHash.ToLowerInvariant()) {
            Write-Host "Reusing checksum-verified download: $([System.IO.Path]::GetFileName($Path))"
            return $Path
        }
        Write-Warning "Cached download checksum mismatch; downloading a fresh copy."
        Remove-Item -Force $Path
    }
    Write-Host "Downloading $([System.IO.Path]::GetFileName($Path)) with SHA-256 verification..."
    & curl.exe -fL --retry 3 --retry-delay 2 --progress-bar --output $Path $Url
    if ($LASTEXITCODE -ne 0) { throw "Download failed for $Url (curl exit $LASTEXITCODE)" }
    $actual = (Get-FileHash -Path $Path -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $ExpectedHash.ToLowerInvariant()) { throw "SHA-256 mismatch for $Url. Got $actual" }
    return $Path
}

# Keep verified downloads so rerunning this script does not repeat large transfers.
# Rebuild the staging tree from scratch to prevent stale files entering the release.
Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
Remove-Item -Force $package -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $stage,$downloads | Out-Null
Copy-Item $target (Join-Path $stage "RustKlap.exe")
Copy-Item (Join-Path $PSScriptRoot "run-rustklap-studio.bat") $stage
Copy-Item (Join-Path $PSScriptRoot "check-prerequisites.ps1") $stage
Copy-Item (Join-Path $root "LICENSE") $stage
$releaseDocs = Join-Path $stage "Documentation"
New-Item -ItemType Directory -Force -Path $releaseDocs | Out-Null
Copy-Item (Join-Path $root "docs\DIARIZATION-TEST-DATA.md") $releaseDocs
Copy-Item (Join-Path $root "docs\SPEAKER-FACE-MATCHING-LIMITATIONS.md") $releaseDocs

$ffmpegZip = Get-VerifiedDownload $ffmpegUrl (Join-Path $downloads $ffmpegArchive) $ffmpegHash
$ffmpegExtract = Join-Path $downloads "ffmpeg"
Expand-Archive -LiteralPath $ffmpegZip -DestinationPath $ffmpegExtract -Force
$ffmpegExe = Get-ChildItem -Path $ffmpegExtract -Filter "ffmpeg.exe" -File -Recurse | Select-Object -First 1
if (-not $ffmpegExe) { throw "Pinned FFmpeg archive did not contain ffmpeg.exe" }
$ffmpegBin = $ffmpegExe.Directory.FullName
$ffprobeExe = Join-Path $ffmpegBin "ffprobe.exe"
if (-not (Test-Path $ffprobeExe)) { throw "Pinned FFmpeg archive did not contain ffprobe.exe" }
Copy-Item $ffmpegExe.FullName (Join-Path $stage "ffmpeg.exe")
Copy-Item $ffprobeExe (Join-Path $stage "ffprobe.exe")
Get-ChildItem -Path $ffmpegBin -Filter "*.dll" -File | Copy-Item -Destination $stage
$ffmpegLicenses = Join-Path $stage "FFmpeg-Licenses"
New-Item -ItemType Directory -Force -Path $ffmpegLicenses | Out-Null
Get-ChildItem -Path (Split-Path -Parent $ffmpegBin) -Include "LICENSE*","COPYING*","README*" -File -Recurse |
    ForEach-Object { Copy-Item $_.FullName $ffmpegLicenses -ErrorAction SilentlyContinue }
Get-ReliableTextFile "https://raw.githubusercontent.com/FFmpeg/FFmpeg/n9.1/COPYING.LGPLv2.1" (Join-Path $ffmpegLicenses "COPYING.LGPLv2.1") | Out-Null

$whisperZip = Get-VerifiedDownload $whisperUrl (Join-Path $downloads $whisperArchive) $whisperHash
$whisperExtract = Join-Path $downloads "whisper"
Expand-Archive -LiteralPath $whisperZip -DestinationPath $whisperExtract -Force
$whisperExe = Get-ChildItem -Path $whisperExtract -Filter "whisper-cli.exe" -File -Recurse | Select-Object -First 1
if (-not $whisperExe) { throw "Pinned whisper.cpp archive did not contain whisper-cli.exe" }
$speechRuntime = Join-Path $stage "speech-runtime"
New-Item -ItemType Directory -Force -Path $speechRuntime | Out-Null
Copy-Item $whisperExe.FullName (Join-Path $speechRuntime "whisper-cli.exe")
Get-ChildItem -Path $whisperExe.Directory.FullName -Filter "*.dll" -File | Copy-Item -Destination $speechRuntime
$whisperLicenses = Join-Path $stage "Whisper-Licenses"
New-Item -ItemType Directory -Force -Path $whisperLicenses | Out-Null
Get-ReliableTextFile "https://raw.githubusercontent.com/ggml-org/whisper.cpp/b5907/LICENSE" (Join-Path $whisperLicenses "LICENSE") | Out-Null
$models = Join-Path $stage "models"
New-Item -ItemType Directory -Force -Path $models | Out-Null
Get-VerifiedDownload $whisperModelUrl (Join-Path $models "ggml-tiny.bin") $whisperModelHash | Out-Null

$diarizationDir = Join-Path $models "diarization"
New-Item -ItemType Directory -Force -Path $diarizationDir | Out-Null
$preparedModelDir = Join-Path $dist "native-models\models\diarization"
$preparedSegModel = Join-Path $preparedModelDir "model.int8.onnx"
$preparedEmbedding = Join-Path $preparedModelDir $embeddingName
foreach ($asset in @(
    @{ Path = $preparedSegModel; Hash = $segmentationModelHash; Size = 0 },
    @{ Path = $preparedEmbedding; Hash = $embeddingHash; Size = $embeddingSize }
)) {
    if (-not (Test-Path $asset.Path -PathType Leaf)) {
        throw "Verified native diarization model is missing from the Linux workspace: $($asset.Path)"
    }
    if ($asset.Size -gt 0 -and (Get-Item $asset.Path).Length -ne $asset.Size) {
        throw "Workspace model size mismatch for $($asset.Path)"
    }
    $actual = (Get-FileHash -Path $asset.Path -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $asset.Hash.ToLowerInvariant()) {
        throw "Workspace model SHA-256 mismatch for $($asset.Path): $actual"
    }
}
Copy-Item $preparedSegModel (Join-Path $diarizationDir "model.int8.onnx")
Copy-Item $preparedEmbedding (Join-Path $diarizationDir $embeddingName)

$diarizationLicenses = Join-Path $stage "Diarization-Licenses"
New-Item -ItemType Directory -Force -Path $diarizationLicenses | Out-Null
Get-ReliableTextFile "https://raw.githubusercontent.com/k2-fsa/sherpa-onnx/master/LICENSE" (Join-Path $diarizationLicenses "SHERPA-ONNX-LICENSE") | Out-Null
@"
MIT License

Copyright (c) 2023 CNRS

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
"@ | Set-Content -Encoding UTF8 (Join-Path $diarizationLicenses "PYANNOTE-SEGMENTATION-LICENSE")
Get-ReliableTextFile "https://www.apache.org/licenses/LICENSE-2.0.txt" (Join-Path $diarizationLicenses "3D-SPEAKER-APACHE-2.0.txt") | Out-Null

@"
Native diarization runtime: sherpa-onnx 2.0.4 (statically linked in RustKlap.exe)
Segmentation model: pyannote segmentation 3.0, quantized ONNX
Segmentation archive SHA-256: $segmentationArchiveHash
Extracted model SHA-256: $segmentationModelHash
Speaker embedding model: 3D-Speaker ERes2Net
Embedding source: https://huggingface.co/csukuangfj/speaker-embedding-models
Pinned embedding revision: $embeddingRevision
Embedding file size: $embeddingSize bytes
Embedding SHA-256: $embeddingHash
Models are distributed unmodified. The ERes2Net weights are Apache-2.0; see adjacent license texts and upstream provenance.
"@ | Set-Content -Encoding UTF8 (Join-Path $diarizationLicenses "MODEL-NOTICE.txt")

@"
RustKlap Studio — Windows x64 (native diarization)
1. Extract this folder to a writable location.
2. Double-click run-rustklap-studio.bat.
3. Transcription and CPU speaker diarization are bundled and ready to use.
4. Open http://127.0.0.1:8787 in your browser.
5. Keep the minimized RustKlap Server window open while using the studio.
6. Close that server window to stop RustKlap.

FFmpeg, FFprobe, whisper.cpp, multilingual Whisper, sherpa-onnx, pyannote
segmentation and 3D-Speaker embedding files are included. No separate
installer, model download, Python environment or PATH setup is required.
All inference and media processing runs locally.
"@ | Set-Content -Encoding UTF8 (Join-Path $stage "README-WINDOWS.txt")

foreach ($required in @(
    "RustKlap.exe",
    "ffmpeg.exe",
    "ffprobe.exe",
    "speech-runtime\whisper-cli.exe",
    "models\ggml-tiny.bin",
    "models\diarization\model.int8.onnx",
    "models\diarization\$embeddingName"
)) {
    if (-not (Test-Path (Join-Path $stage $required) -PathType Leaf)) { throw "Missing release asset: $required" }
}
$exeBytes = [System.IO.File]::ReadAllBytes((Join-Path $stage "RustKlap.exe"))
if ($exeBytes[0] -ne 0x4D -or $exeBytes[1] -ne 0x5A) { throw "RustKlap.exe is not a Windows PE executable" }
Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $package -CompressionLevel Optimal -Force
if (-not (Test-Path $package -PathType Leaf)) { throw "Release ZIP was not created" }

# Re-open the exact ZIP that will be distributed and validate its payload.
$verifyDir = Join-Path $dist "native-zip-verification"
Remove-Item -Recurse -Force $verifyDir -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $verifyDir | Out-Null
Expand-Archive -LiteralPath $package -DestinationPath $verifyDir -Force
$requiredInZip = @(
    "RustKlap.exe",
    "run-rustklap-studio.bat",
    "check-prerequisites.ps1",
    "ffmpeg.exe",
    "ffprobe.exe",
    "speech-runtime\\whisper-cli.exe",
    "models\\ggml-tiny.bin",
    "models\\diarization\\model.int8.onnx",
    "models\\diarization\\$embeddingName",
    "FFmpeg-Licenses\\COPYING.LGPLv2.1",
    "Whisper-Licenses\\LICENSE",
    "Diarization-Licenses\\SHERPA-ONNX-LICENSE",
    "Diarization-Licenses\\PYANNOTE-SEGMENTATION-LICENSE",
    "Diarization-Licenses\\3D-SPEAKER-APACHE-2.0.txt",
    "Documentation\\DIARIZATION-TEST-DATA.md",
    "Documentation\\SPEAKER-FACE-MATCHING-LIMITATIONS.md"
)
foreach ($required in $requiredInZip) {
    if (-not (Test-Path (Join-Path $verifyDir $required) -PathType Leaf)) { throw "ZIP verification failed; missing $required" }
}
foreach ($asset in @(
    @{ Path = "models\\ggml-tiny.bin"; Hash = $whisperModelHash },
    @{ Path = "models\\diarization\\model.int8.onnx"; Hash = $segmentationModelHash },
    @{ Path = "models\\diarization\\$embeddingName"; Hash = $embeddingHash }
)) {
    $actual = (Get-FileHash -Path (Join-Path $verifyDir $asset.Path) -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $asset.Hash.ToLowerInvariant()) { throw "ZIP model checksum mismatch for $($asset.Path): $actual" }
}
$zipExe = Join-Path $verifyDir "RustKlap.exe"
$exeBytes = [System.IO.File]::ReadAllBytes($zipExe)
if ($exeBytes[0] -ne 0x4D -or $exeBytes[1] -ne 0x5A) { throw "ZIP RustKlap.exe is not a Windows PE executable" }
$ffmpegDlls = @(Get-ChildItem -Path $verifyDir -Filter "*.dll" -File)
$speechDlls = @(Get-ChildItem -Path (Join-Path $verifyDir "speech-runtime") -Filter "*.dll" -File)
if ($ffmpegDlls.Count -eq 0) { throw "ZIP is missing FFmpeg runtime DLLs" }
if ($speechDlls.Count -eq 0) { throw "ZIP is missing whisper.cpp runtime DLLs" }
$firstLicenseLine = Get-Content -Path (Join-Path $verifyDir "Diarization-Licenses\\PYANNOTE-SEGMENTATION-LICENSE") -TotalCount 1
if ($firstLicenseLine -notmatch "^MIT License") { throw "pyannote license file is not plain-text MIT license content" }
$help = & $zipExe --help 2>&1
if ($LASTEXITCODE -ne 0 -or ($help -join "`n") -notmatch "diarization-auto") { throw "Packaged RustKlap executable failed CLI self-test" }
Write-Host "ZIP verification passed: runtimes, DLLs, all model hashes, license files, and packaged CLI."
Remove-Item -Recurse -Force $verifyDir
$zipHash = (Get-FileHash -Path $package -Algorithm SHA256).Hash.ToLowerInvariant()
"$zipHash  RustKlap-windows-x64-native.zip" | Set-Content -Encoding ASCII "$package.sha256"
Write-Host "ZIP SHA-256: $zipHash"
Write-Host "Created $package ($([math]::Round((Get-Item $package).Length / 1MB, 1)) MiB)"
