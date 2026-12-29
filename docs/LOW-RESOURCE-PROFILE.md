# Low-resource runtime profile

RustKlap targets entry-level Windows laptops, including systems with 4 GB RAM and a mechanical hard drive. That is a design target, not a formally measured minimum: a clean 4 GB Windows/HDD device still needs a dedicated release benchmark before the project can claim a verified minimum.

## Runtime defaults

- CPU-only media processing; no CUDA or GPU runtime is required.
- One FFmpeg decode/encode thread and one filter thread by default.
- Whisper transcription is limited to one CPU thread.
- Sherpa-ONNX speaker embedding inference uses one CPU thread.
- The studio handles one request at a time rather than running multiple renders concurrently.
- 720p output is the default. 1080p is opt-in.
- Face tracking is optional. When enabled, it samples at 4 frames per second, downsizes to 480 pixels, and uses CPU Haar detection. Motion comparisons use a roughly 0.5-second reference interval so the established speaker-confidence threshold is preserved. FFmpeg crop-path interpolation is compressed to at most 48 evenly spaced control points; this does not reduce the full-rate face/motion analysis.
- Automatic audio diarization is optional and is never launched just because a file is opened.
- Models and executables are prepared in CI and bundled in the release. The end-user does not install Python, PyTorch, CUDA, or a separate model runtime.

## Resource expectations

CPU and memory use rise while a video is actively transcribed, analyzed, or rendered. RustKlap has no background model server or continuous inference loop. The local studio stays idle between user actions. FFmpeg is configured for one thread by default, Whisper uses one CPU thread, speaker embeddings use one CPU thread, and the studio processes one request at a time.

**Practical guidance (planning estimate, not a measured hardware guarantee):**
- **4 GB RAM:** intended as the low-end target for short, sequential 720p editing/clipping. Close other memory-heavy applications. Long automatic diarization may be declined by the memory guard.
- **8 GB RAM:** recommended for regular use with transcription or native speaker diarization.
- **16 GB RAM:** provides better headroom for long source videos, 1080p work, and other applications running alongside RustKlap.
- A dedicated GPU is not required; the bundled inference and media pipeline is CPU-based.

Before native diarization extracts and loads a waveform, it estimates working memory as approximately 0.245 MiB per second of audio (about 14.65 MiB per minute). It then limits the estimate to the smaller of 512 MiB or one-third of currently available physical RAM. For example, with 1.4 GiB currently available, the guard budget is about 477 MiB, corresponding to roughly 32 minutes under this estimate. This is a guard on the waveform-processing estimate, not a complete measured peak-RSS figure: model runtime, Windows, FFmpeg, browser tabs, and other applications also consume memory. A declined diarization job can still use transcript-based clipping without automatic diarization.

The Windows package from the current CI build was about 185.5 MiB on disk. Package size is not the same as runtime RAM consumption.

## Verification

CI checks functionality and packaging on cloud runners, not the performance of every laptop. Before calling a release laptop-optimized, benchmark on a clean 4 GB RAM Windows machine with an HDD, recording peak working set, CPU usage during transcription/render, idle CPU, startup time, and time to produce a 720p clip.
