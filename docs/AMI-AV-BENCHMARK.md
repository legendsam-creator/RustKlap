# Real audiovisual speaker-to-face smoke benchmark

This is a real-media integration smoke for RustKlap's diarization-guided face-framing path. It is deliberately not described as an accuracy benchmark.

## Dataset and pairing

The workflow uses the public AMI Meeting Corpus meeting **ES2010a**. A dedicated preparation job downloads the four camera feeds, the PM headset channel, the mixed headset audio, and the manual participant-turn XML once and serially. It validates each media stream with FFprobe, checks the annotation XML, writes a SHA-256 manifest, caches the staged fixture between workflow runs, and uploads one short-lived artifact consumed by both benchmark jobs. The consumer jobs verify the manifest before processing. This avoids the previous design in which both jobs independently hit the public corpus host at the same time.

- Video: `ES2010a.Closeup4.avi`
- Audio: `ES2010a.Headset-0.wav`
- The AMI channel map identifies participant PM with camera Closeup4 and channel 0. The matching headset stream is therefore used for this single-participant close-up test.
- The single-person face-association reference is AMI's manually transcribed `ES2010a.A.segments.xml` file (A = PM). The app's automatic diarizer is still executed and saved as a separate diagnostic, but its output is not used as reference truth for this camera-specific test.
- AMI describes the corpus media as synchronized to a common timeline. The workflow independently checks that the selected audio and video durations differ by no more than two seconds.

Dataset source: [AMI Corpus](https://groups.inf.ed.ac.uk/ami/corpus/) and [AMI signal/channel mapping](https://groups.inf.ed.ac.uk/ami/corpus/signals.shtml). The corpus is released under CC BY 4.0. Attribution: Carletta et al., *The AMI Meeting Corpus*. The workflow downloads media into the ephemeral GitHub Actions workspace and does not commit the media or include the original media in release packages.

## What the run exercises

1. Retrieves the already-prepared synchronized close-up video, channel-matched headset WAV and manual PM speaker turns.
2. Runs RustKlap's native diarizer on the actual headset audio as an independent audio diagnostic; its labels are not treated as ground truth.
3. Clips AMI's manually transcribed PM turns to the shared audio/video interval and writes those turns to the input diarization JSON and SRT.
4. Muxes the channel-matched headset WAV into a temporary MP4 and verifies that both audio and video streams are present.
5. Runs RustKlap's `--speaker-aware` path with the paired audiovisual file and manual PM turn timeline. This ensures RustKlap's own FFmpeg audio scan sees the headset audio instead of a video-only AVI.
6. Records detailed evidence counters: extracted frames, dialogue-active frames, face observations, mouth-motion samples above threshold, maximum mouth-motion score, and confident speaker samples.

The CI artifact contains the diagnostic log, diarization JSON, result marker and rendered output when available. The log's nine sampled positions in the earlier run referred to fallback face-track observations, not nine successful active-speaker matches. The active-speaker path requires at least three confident samples; a sample must pass the 2.8 mouth-motion threshold and the dominance/repeated-assignment checks. The new counters distinguish insufficient visible detections, inactive diarization windows, weak pixel motion, overlapping speech, ambiguous candidates, speaker-label changes, and assignments still awaiting repeated evidence. The original source media is staged in a short-lived internal artifact for job-to-job handoff; it is not included in the diagnostic artifact, committed to the repository, or bundled in releases.

## Interpretation and limitations

The single-person job is successful only when the log reports that the diarization-guided mouth-motion face path was used. If it falls back to dominant-face framing, emits no active-speaker diagnostic, or fails to produce the clip, the job fails. Rendering a clip alone is not acceptance. A successful run proves that the real-media path reached its internal evidence threshold on this sample; it does not establish that the selected face was correct.

It does **not** establish speaker-to-face accuracy, precision, recall, identity error rate, or diarization error rate. This fixture is a single-person close-up with a known camera/microphone pairing. It does not test choosing between multiple visible faces. A genuine multi-face accuracy benchmark still needs independently labeled face tracks and speaker turns on held-out wide-view footage, followed by frame/turn-level metric calculation.

The run is separate from the English/Kiswahili audio-only smoke tests and does not alter the Windows release package.


## Multi-person fixture

The single-person and multi-person fixtures now both pair media only over the common video/audio interval. The multi-person reference generator clips partially overlapping manual turns to that interval and omits turns that start at or beyond its end before writing both the JSON diarization file and SRT cues. The application applies the same defensive normalization when reading any user-supplied diarization JSON: partially overlapping turns are clipped, fully out-of-range turns are discarded, and malformed timestamps/labels still fail validation. Its face scan samples at 4 fps to reduce temporal aliasing but compares face-region signatures roughly 0.5 seconds apart, retaining the established 2.8 motion threshold. When diarization is supplied, candidate-window ranking also considers the proportion of each window covered by a single speaker's annotated turns, so a short isolated utterance does not outrank a window with substantially more evidence for that speaker. For multi-person framing, the application first identifies a persistent primary face track for each camera quadrant. A candidate track must be observed repeatedly (at least six observations, increasing with clip duration up to twenty) and remain in the same quadrant for at least 80% of its detections; short-lived false positives and tracks that jump between camera regions are excluded. It then pools each primary track's mouth-motion evidence across the full clip, compares active-speaker motion with motion during other participants' turns, and solves a global one-to-one speaker-to-camera assignment after the scan. The solver includes an explicit unassigned outcome, so a weak or conflicting speaker cannot take a camera quadrant away from a participant with stronger evidence. Crop-control points are uniformly reduced to at most 48 anchors before constructing FFmpeg's nested crop expression; the 4-fps motion analysis itself is not downsampled.


The same workflow also runs `scripts/ami-multiperson-benchmark.sh`. It uses the four ES2010a close-up cameras in a 2×2 mosaic, the synchronized headset mix, and AMI's manually transcribed NXT segment annotations. It does **not** use RustKlap's own diarizer to create its reference labels. It parses the manually transcribed per-speaker segment XML and uses the session-specific camera/participant map as independent identity ground truth.

For ES2010a the published mapping is A=PM=Closeup4, B=ID=Closeup2, C=UI=Closeup3, and D=ME=Closeup1. In the mosaic, Closeup1/2 are top-left/top-right and Closeup3/4 are bottom-left/bottom-right. The expected identity quadrants are therefore D=top-left, B=top-right, C=bottom-left, and A=bottom-right. Before testing, the benchmark splits the manual timeline into intervals with exactly one active speaker and excludes overlaps. It selects one synchronized 180-second interval with at least 10 seconds of exclusive speech from each participant, then supplies all four labels together to a single RustKlap invocation. The reference timestamps are rebased to the interval's local timeline. This is essential: all speaker labels must contribute to the same clip-wide assignment state so the global one-to-one mapping is exercised with substantially more turn evidence than the previous 45-second sample. The application maps detected faces to the 2×2 camera quadrants, selects one persistent face track per quadrant, and computes active-versus-inactive mouth-motion evidence using only those primary tracks. It then selects the highest-scoring positive one-to-one assignment across speakers, with an explicit option to leave a speaker unassigned. A camera quadrant can map to at most one speaker. A speaker without a sufficiently positive assigned score remains inconclusive rather than being forced into the remaining camera. Each participant must produce at least three confident votes; the majority predicted quadrant must match the official mapping for all four labels, predictions must be one-to-one, and aggregate vote accuracy must be at least 70%. Otherwise the artifact records an inconclusive outcome; the motion threshold is not relaxed.

The speaker turns are sourced from AMI's manually transcribed `segments/*.segments.xml` files, not model-generated diarization. The camera-to-participant mapping is the official ES2010a signal map. This is a genuine four-person AV integration test with independent turn and camera identity labels, but the reference identities are camera-level mappings rather than hand-labelled face boxes for every frame. It must not be presented as a full frame-level face-identification accuracy study. AMI documents its manual annotations as NXT XML under CC BY 4.0 and publishes the ES2010a participant/camera/channel map ([annotation download](https://groups.inf.ed.ac.uk/ami/download/), [signal map](https://groups.inf.ed.ac.uk/ami/corpus/signals.shtml)).


## Release gating and fixture reliability

The AMI workflow is reusable by the main RustKlap CI workflow. Linux regression validation, native Windows packaging/recording tests, and both AMI speaker-face jobs must all succeed before the main-branch release publisher can run. Pull requests run the same required acceptance gate but never publish a release.

The AMI fixture is staged once per workflow invocation, shared between the single-person and four-person jobs, and retained in the GitHub Actions cache for subsequent runs. A transient 503 from the public corpus mirror can still fail the preparation job; it is not treated as a successful benchmark or bypassed. The annotation/media files remain in the ephemeral workflow artifact/cache and are not added to the repository or release ZIP.
