# RustKlap

RustKlap is a lightweight, local-first Rust application for turning long videos into short vertical clips.

## Implemented

- Rust CLI for local video processing.
- Loopback-only browser studio at `http://127.0.0.1:8787`.
- Sequential batch upload of multiple videos.
- Direct-to-disk video upload streaming; source video and transcript are removed from temporary input storage after each render.
- Optional SRT transcript upload or local whisper.cpp transcription. The Windows release bundles the CPU runtime and SHA-256-verified multilingual tiny model (English/Kiswahili); speech recognition works immediately after extraction with no model installer or separate download.
- Transcript-window highlight ranking and non-overlapping clip selection, with a bounded FFmpeg silence/activity signal in ranking; this is not speech recognition, emotion detection or speaker diarization.
- Optional scene-aware clip-edge snapping using a 2 fps FFmpeg scene scan; it keeps the requested duration range and falls back to transcript timing if the scan fails.
- Optional topic prompt that boosts clips containing matching transcript keywords (transparent lexical matching, not semantic AI).
- Local feedback ranker: mark clips useful or not useful; after at least two examples of each, a small keyword model adjusts future selections. Feedback stores sorted, normalized keywords only, not transcript sentences.
- FFmpeg MP4 rendering in 9:16, 1:1, 4:5 or 16:9 layouts, with lightweight and standard resolution profiles.
- Word-by-word karaoke-style subtitle emphasis in five themes: classic, punchy, clean, pop (animated scale bounce) and typewriter (stepwise word emphasis). English and Kiswahili Unicode captions are rendered from supplied or transcribed SRT cues.
- Optional opening hook/title overlay for the first 3.5 seconds, editable for each clip re-render.
- SRT and ASS caption exports.
- Manual horizontal crop focus for positioning the subject in vertical output.
- Optional local speaker-aware reframing: a bundled Haar cascade tracks visible faces at 4 fps and compares lower-face motion with upper-face motion across an approximately 0.5-second interval. It can use subtitle timing or a supplied audio diarization JSON timeline to associate timestamped speaker labels with visible face tracks; when diarization is supplied, candidate ranking also favours windows with substantive annotated speaker activity. Crop-control expressions are bounded to 48 anchors without reducing the full-rate motion scan. RustKlap prevents different speaker labels from claiming the same face track and falls back to the dominant persistent face when confidence is weak. The native Windows build can generate audio speaker timestamps with its bundled CPU diarization model; an external adapter remains available as an advanced fallback.
- CSV clip manifest with timestamps, score and transcript excerpt.
- Browser transcript editor: change SRT text/timing, set clip in/out points, edit an opening hook/title overlay, split a rendered clip into two saved parts with separate, time-adjusted SRT captions, split saved edits or split parts again, and render MP4 revisions from clean intermediates.
- Clip sequencing: drag clips into order, include or exclude edits, and export one local MP4 from compatible clips in a session; choose fast hard cuts or a 0.5-second video/audio crossfade.
- Local session history: reopen any of the 20 most recent completed jobs after refreshing or restarting the studio.
- GitHub Actions build, tests, lint, and real FFmpeg + local HTTP API + edit-route + speaker-aware framing unit tests; real multi-person footage validation remains a separate acceptance step.

All media processing is local. The Rust application uses the small pure-Rust `rs-face` dependency for optional dominant-face framing; no video is sent to a remote service. The browser server binds to `127.0.0.1` only.

## Current limitations

This is a functional local-first editing prototype, not yet a feature-complete Klap replacement. Highlight ranking now evaluates the timing of a hook, development/pivot and payoff, transcript continuity, cut boundaries, source-specific vocabulary, English/Kiswahili signals and local feedback. A low-cost FFmpeg silence scan adds a bounded audio-activity signal; background music and sound effects can still influence it, so it is not semantic audio understanding. The ranker remains an explainable heuristic, not a trained semantic model, and cannot guarantee viral performance. Optional scene-aware snapping is a low-rate cut detector, not full scene understanding. Speaker-aware reframing is an experimental visual estimate based on subtitle timing and mouth-region motion. The native-diarization build can infer timestamped speaker labels using bundled pyannote segmentation and 3D-Speaker embeddings; real multi-person footage is still required to validate accuracy. It does not recognize a person across unrelated recordings, and real multi-person footage is still required to validate accuracy. Sequence export requires matching dimensions and audio layout; crossfades re-encode and require an FFmpeg build with libx264. Social publishing/scheduling and post-performance analytics are not included.

## Language support

- First-release interface languages: English and Kiswahili (Swahili).
- The explainable highlight scorer evaluates temporal story structure and source-specific vocabulary, and includes English and common Kiswahili patterns; it remains heuristic, not semantic AI.
- Local Whisper transcription accepts `--language en` or `--language sw`; English is the default. The Windows ZIP bundles a pinned CPU-only whisper.cpp runtime. The ZIP includes the multilingual tiny model at `models/ggml-tiny.bin`; its SHA-256 is verified during release packaging. The studio pre-fills this bundled path.
- Kiswahili transcription requires a multilingual Whisper model. English-only models such as `ggml-base.en.bin` cannot transcribe Kiswahili. The bundled Windows model is multilingual and supports both English and Kiswahili.
- Uploaded SRT files are used as provided. RustKlap does not translate speech or captions between languages.
- Other interface and transcription languages are deliberately deferred until the English/Kiswahili experience is complete and validated.

## Windows portable setup

Extract the release ZIP and double-click `run-rustklap-studio.bat`. FFmpeg, FFprobe, the CPU whisper.cpp runtime, and the multilingual tiny speech model are already included. No first-run model download, separate installer, Python environment, or PATH configuration is required. The packaged RustKlap.exe discovers `speech-runtime/whisper-cli.exe` and `models/ggml-tiny.bin` automatically.

The runtime is built from the pinned upstream `whisper.cpp` b5907 CPU release. The model is fetched and SHA-256 verified during CI packaging. Third-party license and model notices are included in `Whisper-Licenses`.


RustKlap can consume timestamped speaker segments from a local diarization tool and align them with visible face tracks. Provide `--diarization speakers.json` together with `--speaker-aware`. The JSON format is:

```json
{
  "segments": [
    { "start": 0.25, "end": 2.80, "speaker": "speaker_0" },
    { "start": 3.10, "end": 5.40, "speaker": "speaker_1" }
  ]
}
```

Times are seconds from the beginning of the source video. Segments must have finite, non-negative start times, end after start, and non-empty speaker labels. RustKlap clips a segment that overlaps the video but ends beyond its duration, and discards segments that begin at or after the video end; malformed intervals remain errors. Overlapping speaker segments are allowed but are treated as ambiguous for single-person crop selection. Native builds can generate the same format with `--diarization-auto` using the bundled model files; an external engine remains an advanced fallback.

## Native audio-only diarization

Native Windows builds also expose a direct audio-only command for evaluation and batch workflows:

```powershell
rustklap diarize "meeting.mp3" --out "speakers.json"
```

It uses the same bundled CPU models as the studio and writes the standard speaker-timestamp JSON format. Set RUSTKLAP_DIARIZATION_MODEL_DIR only when the model folder is outside the packaged executable directory.

## Optional external diarization engine

For builds without the native diarization feature, an optional external engine can still be supplied with --diarization-engine (or RUSTKLAP_DIARIZATION_ENGINE). RustKlap invokes it without a shell:

```sh
ENGINE --input video.mp4 --output diarization.generated.json --format rustklap-json
```

The engine must write UTF-8 JSON using the segments schema shown above. RustKlap validates timestamps and speaker labels before use. The process has a 30-minute default timeout, configurable with RUSTKLAP_DIARIZATION_TIMEOUT_SECONDS (bounded to 30 seconds–2 hours); stderr is saved to diarization-engine.log. Supply either --diarization or --diarization-engine, not both. The native Windows release job builds the sherpa-onnx runtime into RustKlap and packages its diarization model weights; no Python environment or separate engine installation is required. The browser studio exposes the built-in diarization option and retains the executable-path field for advanced adapters.

## Requirements

- Rust stable (for source builds).
- FFmpeg and FFprobe on PATH for source builds and non-Windows systems. The Windows portable package includes its own FFmpeg runtime.
- FFmpeg's subtitles/libass filter and xfade filter enabled. RustKlap prefers H.264 encoders when available and falls back to MPEG-4 Part 2 for LGPL-only FFmpeg builds.
- Optional: `whisper-cli` from whisper.cpp and a compatible local GGML model. Use a multilingual model for Kiswahili.

Providing an SRT transcript avoids the need for local transcription.

## Build

```sh
cargo fmt --all -- --check
cargo test --all-targets
cargo build --release
```

Linux/macOS executable: `target/release/rustklap`.

Windows source-build executable: `target/release/rustklap.exe`.

## Start the browser studio

```sh
cargo run --release -- serve
```

Open `http://127.0.0.1:8787`.

Optional server settings:

```sh
rustklap serve --port 8787 --data rustklap-data
```

The studio indexes the 20 most recent completed sessions from its local jobs directory and retains each clip's duration, caption file and edit/split state so reopened clips remain reusable. Reopening a session restores original clips, saved edit revisions and previous sequence exports, including per-clip output aspect ratios, so they can be previewed or downloaded again. Sessions and exports remain on this computer. The session list shows approximate disk usage per job and provides an explicit delete action to remove a selected job's videos, edits and exports. Rate each clip as useful or not useful to personalize later rankings. The feedback file at `rustklap-data/preferences/feedback.tsv` stores only normalized, sorted keywords and one rating per clip. Ranking adaptation activates after at least two positive and two negative examples. Delete that file to reset the local feedback model.

On Windows, the packaged FFmpeg LGPL shared runtime supplies the local encoder, decoder, subtitle filter and probe tools; on other systems RustKlap uses FFmpeg from PATH. Encoder selection prefers libx264, then Windows Media Foundation H.264 or OpenH264, and falls back to native MPEG-4 Part 2 when a GPL H.264 encoder is not available. The studio supports multiple videos in a sequential batch, an optional shared SRT transcript, optional local Whisper model path, English/Kiswahili transcription selection, optional topic prompt (keyword overlap against the transcript), optional speaker-aware face reframing, optional scene-aware clip-edge snapping, clip count, minimum/maximum duration, caption theme, optional opening hook/title overlay (first 3.5 seconds), manual horizontal crop focus, four output aspect ratios (9:16, 1:1, 4:5 and 16:9), and a 720p/1080p render profile. Lightweight 720p is the default. Each browser job also keeps a clean, caption-free source-aspect intermediate for every selected clip. The per-clip editor can change cue text/timing, trim in/out points, opening hook/title overlay, aspect ratio, render profile and horizontal crop focus without reusing an already-captioned MP4. The sequence tool combines compatible clips in their displayed order; it rejects mixed dimensions or audio layouts instead of silently producing a broken file. Choose hard cuts for fast stream-copy export or a 0.5-second crossfade that fades video and audio together and re-encodes the sequence. These intermediates use additional disk space; delete the corresponding folder under `rustklap-data/jobs/` when finished.

## CLI with an existing transcript

```sh
rustklap "interview.mp4" \
  --transcript "interview.srt" \
  --count 5 \
  --min-seconds 25 \
  --max-seconds 55 \
  --caption-style punchy \
  --focus-x 58 \
  --quality light \
  --aspect-ratio 9:16 \
  --prompt "the most surprising result" \
  --out "rustklap-output"
```

Caption styles: `classic`, `punchy`, `clean`.

The optional `--prompt` boosts clip candidates containing the requested keywords. Generic words such as “find”, “best” and “clips” are ignored. It does not understand synonyms or natural-language intent; inspect selected clips before publishing.

Use `--feedback-file "rustklap-data/preferences/feedback.tsv"` to apply local clip ratings from the browser studio. The feedback model is inactive until it has at least two positive and two negative examples; it then adds a bounded keyword-based score to future candidate rankings.

Crop focus is a percentage from 0 (left) to 100 (right). Enable **Speaker-aware face framing** for experimental local reframing. It samples at two frames per second, tracks face boxes, and compares mouth-region motion with nearby upper-face motion during timed SRT/Whisper cues. When the signal is strong, the crop follows the likely visible speaker and can switch between speakers. If the signal is weak, it falls back to the largest persistent face; if no persistent face is found, manual focus is used. This is not audio diarization or voice identity recognition and may still choose the wrong person. The CLI accepts `--speaker-aware`; `--face-tracking` remains as a compatibility alias. The default `light` profile renders 720×1280 to reduce the pixel workload; use `--quality standard` for 1080×1920.

## Local Whisper

Local Whisper transcription supports English (`--language en`, the default) and Kiswahili (`--language sw`). Kiswahili requires a multilingual model, for example `ggml-base.bin`; an English-only model such as `ggml-base.en.bin` cannot transcribe Kiswahili. Uploaded SRT files are used as provided and are not translated.


```sh
rustklap "interview.mp4" \
  --whisper-model "models/ggml-base.en.bin" \
  --count 5 \
  --out "rustklap-output"
```

Alternatively set `RUSTKLAP_WHISPER_MODEL` in the environment.

## Windows package

GitHub Actions builds the self-contained native MSVC Windows x64 package at `dist/RustKlap-windows-x64-native.zip`. It contains RustKlap, the double-click launcher, FFmpeg and FFprobe, the CPU Whisper runtime and multilingual model, native speaker diarization, and the verified segmentation and embedding models with license notices. The models are prepared and checksum-verified on Linux, then transferred to the Windows packaging job; no user-side installer, Python environment, GPU runtime, or first-run model download is required.

## Output files

- `clip_01.mp4`, `clip_02.mp4`, ... — clips in the selected output aspect ratio.
- `clip_01_edit_01.mp4`, ... — additional per-clip revisions.
- `clip_01_split_001_part_01.mp4`, ... — saved segments created with the clip splitter.
- `sequence_01.mp4`, ... — combined ordered clip sequences.
- `captions_01.srt`, ... — conventional subtitles.
- `captions_01.ass`, ... — styled karaoke subtitles.
- `manifest.csv` — clip time ranges, scores and transcript excerpts.

## CI

GitHub Actions is the CI provider. Configuration lives in `.github/workflows/ci.yml`. The workflow runs Rust formatting, native-diarization compilation, unit tests, Clippy, Linux release and media/API smoke tests, verified model staging on Linux, and a native MSVC Windows build/package. The Windows job downloads the SHA-256-verified model artifact produced by the Linux job, so segmentation extraction happens once and no separate MinGW cross-toolchain is needed.

## Roadmap

1. Replace heuristic scoring with a better local semantic highlight ranker.
2. Add optional model-backed face detection and subject tracking.
3. Add native audio diarization and speaker identity inference to the bundled Rust pipeline.
4. Validate speaker-aware framing against representative real multi-person footage; then improve multi-person layouts.
5. Expand project editing with timeline-based trimming and ordering, more caption templates and title presets.
6. Complete native Windows runtime acceptance tests, sign the release, and verify the installer/package on a clean Windows machine.
7. Add optional social publishing/scheduling with explicit account authorization and privacy controls.
8. Add post-publication performance analytics and automation integrations.
9. Add more languages only after English and Kiswahili transcription, captions and UI are validated.

## License

MIT. See [LICENSE](LICENSE).
