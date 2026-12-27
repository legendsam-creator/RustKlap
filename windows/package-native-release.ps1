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
$segmentationUrl = "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-segmentation-models/sherpa-onnx-pyannote-segmentation-3-0.tar.bz2"
$segmentationArchiveHash = "24615ee884c897d9d2ba09bb4d30da6bb1b15e685065962db5b02e76e4996488"
$segmentationModelHash = "d582f4b4c6b48205de7e0643c57df0df5615a3c176189be3fc461e9d18827b5d"
$embeddingName = "3dspeaker_speech_eres2net_base_sv_zh-cn_3dspeaker_16k.onnx"
$embeddingUrl = "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/$embeddingName"
$embeddingHash = "1a331345f04805badbb495c775a6ddffcdd1a732567d5ec8b3d5749e3c7a5e4b"

function Get-VerifiedDownload([string]$Url, [string]$Path, [string]$ExpectedHash) {
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $Path) | Out-Null
    Invoke-WebRequest -Uri $Url -OutFile $Path
    $actual = (Get-FileHash -Path $Path -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $ExpectedHash.ToLowerInvariant()) { throw "SHA-256 mismatch for $Url. Got $actual" }
    return $Path
}

Remove-Item -Recurse -Force $stage,$downloads -ErrorAction SilentlyContinue
Remove-Item -Force $package -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $stage,$downloads | Out-Null
Copy-Item $target (Join-Path $stage "RustKlap.exe")
Copy-Item (Join-Path $PSScriptRoot "run-rustklap-studio.bat") $stage
Copy-Item (Join-Path $PSScriptRoot "check-prerequisites.ps1") $stage
Copy-Item (Join-Path $root "LICENSE") $stage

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
Invoke-WebRequest -Uri "https://raw.githubusercontent.com/FFmpeg/FFmpeg/n9.1/COPYING.LGPLv2.1" -OutFile (Join-Path $ffmpegLicenses "COPYING.LGPLv2.1")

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
Invoke-WebRequest -Uri "https://raw.githubusercontent.com/ggml-org/whisper.cpp/b5907/LICENSE" -OutFile (Join-Path $whisperLicenses "LICENSE")
$models = Join-Path $stage "models"
New-Item -ItemType Directory -Force -Path $models | Out-Null
Get-VerifiedDownload $whisperModelUrl (Join-Path $models "ggml-tiny.bin") $whisperModelHash | Out-Null

$diarizationDir = Join-Path $models "diarization"
New-Item -ItemType Directory -Force -Path $diarizationDir | Out-Null
$segArchive = Get-VerifiedDownload $segmentationUrl (Join-Path $downloads "pyannote-segmentation.tar.bz2") $segmentationArchiveHash
$segExtract = Join-Path $downloads "pyannote-segmentation"
New-Item -ItemType Directory -Force -Path $segExtract | Out-Null
& tar.exe -xjf $segArchive -C $segExtract
if ($LASTEXITCODE -ne 0) { throw "Could not extract pyannote segmentation model archive" }
$segModel = Get-ChildItem -Path $segExtract -Filter "model.int8.onnx" -File -Recurse | Select-Object -First 1
if (-not $segModel) { throw "Segmentation archive did not contain model.int8.onnx" }
$segTarget = Join-Path $diarizationDir "model.int8.onnx"
Copy-Item $segModel.FullName $segTarget
$actualSegModelHash = (Get-FileHash -Path $segTarget -Algorithm SHA256).Hash.ToLowerInvariant()
if ($actualSegModelHash -ne $segmentationModelHash) { throw "Extracted segmentation model SHA-256 mismatch: $actualSegModelHash" }
Get-VerifiedDownload $embeddingUrl (Join-Path $diarizationDir $embeddingName) $embeddingHash | Out-Null

$diarizationLicenses = Join-Path $stage "Diarization-Licenses"
New-Item -ItemType Directory -Force -Path $diarizationLicenses | Out-Null
Invoke-WebRequest -Uri "https://raw.githubusercontent.com/k2-fsa/sherpa-onnx/master/LICENSE" -OutFile (Join-Path $diarizationLicenses "SHERPA-ONNX-LICENSE")
Invoke-WebRequest -Uri "https://opensource.org/license/mit" -OutFile (Join-Path $diarizationLicenses "PYANNOTE-SEGMENTATION-LICENSE")
Invoke-WebRequest -Uri "https://www.apache.org/licenses/LICENSE-2.0.txt" -OutFile (Join-Path $diarizationLicenses "3D-SPEAKER-APACHE-2.0.txt")

@"
Native diarization runtime: sherpa-onnx 2.0.4 (statically linked in RustKlap.exe)
Segmentation model: pyannote segmentation 3.0, quantized ONNX
Segmentation archive SHA-256: $segmentationArchiveHash
Extracted model SHA-256: $segmentationModelHash
Speaker embedding model: 3D-Speaker ERes2Net
Embedding SHA-256: $embeddingHash
Models are distributed unmodified. See adjacent license texts.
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
$header = [System.IO.File]::ReadAllBytes((Join-Path $stage "RustKlap.exe"))[0..1]
if ($header[0] -ne 0x4D -or $header[1] -ne 0x5A) { throw "RustKlap.exe is not a Windows PE executable" }
Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $package -CompressionLevel Optimal -Force
if (-not (Test-Path $package -PathType Leaf)) { throw "Release ZIP was not created" }
Write-Host "Created $package ($([math]::Round((Get-Item $package).Length / 1MB, 1)) MiB)"
