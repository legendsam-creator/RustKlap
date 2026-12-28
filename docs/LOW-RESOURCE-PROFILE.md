# Low-resource runtime profile

RustKlap is designed to remain usable on entry-level Windows laptops, including systems with 4 GB RAM and a mechanical hard drive.

## Runtime defaults

- CPU-only media processing; no CUDA or GPU runtime is required.
- One FFmpeg decode/encode thread and one filter thread by default.
- Whisper transcription is limited to one CPU thread.
- Sherpa-ONNX speaker embedding inference uses one CPU thread.
- The studio handles one request at a time rather than running multiple renders concurrently.
- 720p output is the default. 1080p is opt-in.
- Face tracking is optional. When enabled, it samples at 2 frames per second, downsizes to 480 pixels, and uses CPU Haar detection.
- Automatic audio diarization is optional and is never launched just because a file is opened.
- Models and executables are prepared in CI and bundled in the release. The end-user does not install Python, PyTorch, CUDA, or a separate model runtime.

## Resource expectations

CPU and memory use rise while a video is actively transcribed, analyzed, or rendered. RustKlap has no background model server or continuous inference loop. The local studio stays idle between user actions.

Before native diarization extracts and loads a waveform, it estimates peak working memory from the input duration and checks currently available physical RAM. The estimate includes a conservative multiplier and the allowed budget is capped at 512 MiB and one-third of currently available physical memory. If the job exceeds that budget, RustKlap declines automatic diarization before allocating the full waveform; ordinary transcript-based clipping remains available.

## Verification

CI checks functionality and packaging on cloud runners, not the performance of every laptop. Before calling a release laptop-optimized, benchmark on a clean 4 GB RAM Windows machine with an HDD, recording peak working set, CPU usage during transcription/render, idle CPU, startup time, and time to produce a 720p clip.
