# RustKlap

RustKlap is a lightweight, local-first Rust alternative for turning long videos into short, captioned vertical clips.

## MVP status

The first milestone is a **working command-line pipeline**:

- Read video duration with FFprobe.
- Accept an existing SubRip (.srt) transcript, or transcribe locally with whisper.cpp.
- Rank candidate clip windows with transparent transcript heuristics.
- Select clips with limited overlap.
- Render 9:16 MP4s with burned-in captions using FFmpeg.
- Write a CSV manifest containing clip timings, scores, and transcript excerpts.

All media processing runs on the user's machine. The core Rust application has no third-party Cargo dependencies and does not upload video to a service.

This is an early MVP, not a feature-complete Klap replacement. It does not yet provide a browser UI, face-aware reframing, speaker diarization, animated captions, cloud processing, or social publishing. Ranking is heuristic rather than a trained AI model. Review outputs before publishing.

## Requirements

- Rust stable
- FFmpeg with `ffmpeg`, `ffprobe`, and the subtitles/libass filter available on PATH
- Optional: `whisper-cli` from whisper.cpp and a compatible local GGML model

You can skip local transcription by supplying an SRT file generated elsewhere.

## Build

```sh
cargo fmt --all -- --check
cargo test --all-targets
cargo build --release
```

The executable is `target/release/rustklap` (Windows: `target\\release\\rustklap.exe`).

## Usage with an existing transcript

```sh
rustklap "interview.mp4" \
  --transcript "interview.srt" \
  --count 5 \
  --min-seconds 25 \
  --max-seconds 55 \
  --out "rustklap-output"
```

## Usage with local Whisper

```sh
rustklap "interview.mp4" \
  --whisper-model "models/ggml-base.en.bin" \
  --count 5 \
  --out "rustklap-output"
```

You may also set `CLIPFORGE_WHISPER_MODEL` to the model path and omit `--whisper-model`.

## Output

- `clip_01.mp4`, `clip_02.mp4`, ... — selected vertical clips.
- `captions_01.srt`, ... — caption timelines for each clip.
- `manifest.csv` — selected time ranges and ranking context.
- `rustklap-transcript.srt` and temporary audio — created only when local Whisper is used.

## CI

CircleCI is the supported CI provider. The workflow lives in `.circleci/config.yml` and runs formatting, tests, linting, a release build, and a CLI smoke check. No GitHub Actions workflow is used.

## Roadmap

1. Core clip-generation CLI and CI baseline.
2. Lightweight local browser interface for upload, progress, preview, and export.
3. Better clip ranking and configurable caption styling.
4. Optional face-aware reframing and locally accelerated transcription.
5. Packaging for Windows and Linux.

## License

MIT. See [LICENSE](LICENSE).
