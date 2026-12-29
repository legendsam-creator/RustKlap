# Real audiovisual speaker-to-face smoke benchmark

This is a real-media integration smoke for RustKlap's diarization-guided face-framing path. It is deliberately not described as an accuracy benchmark.

## Dataset and pairing

The workflow uses the public AMI Meeting Corpus meeting **ES2010a**:

- Video: `ES2010a.Closeup4.avi`
- Audio: `ES2010a.Headset-0.wav`
- The AMI channel map identifies participant PM with camera Closeup4 and channel 0. The matching headset stream is therefore used for this single-participant close-up test.
- AMI describes the corpus media as synchronized to a common timeline. The workflow independently checks that the selected audio and video durations differ by no more than two seconds.

Dataset source: [AMI Corpus](https://groups.inf.ed.ac.uk/ami/corpus/) and [AMI signal/channel mapping](https://groups.inf.ed.ac.uk/ami/corpus/signals.shtml). The corpus is released under CC BY 4.0. Attribution: Carletta et al., *The AMI Meeting Corpus*. The workflow downloads media into the ephemeral GitHub Actions workspace and does not commit the media or include the original media in release packages.

## What the run exercises

1. Downloads one real synchronized close-up video and its mapped headset recording.
2. Runs RustKlap's native diarizer on the actual headset audio.
3. Converts diarization intervals into timed clip-window cues.
4. Muxes the channel-matched headset WAV into a temporary MP4 and verifies that both audio and video streams are present.
5. Runs RustKlap's `--speaker-aware` path with the paired audiovisual file and diarization JSON. This ensures RustKlap's own FFmpeg audio scan sees the headset audio instead of a video-only AVI.
6. Records detailed evidence counters: extracted frames, dialogue-active frames, face observations, mouth-motion samples above threshold, maximum mouth-motion score, and confident speaker samples.

The CI artifact contains the diagnostic log, diarization JSON, result marker and rendered output when available. The log's nine sampled positions in the earlier run referred to fallback face-track observations, not nine successful active-speaker matches. The active-speaker path requires at least three confident samples; a sample must pass the 2.8 mouth-motion threshold and the dominance/repeated-assignment checks. The new counters distinguish insufficient visible detections, inactive diarization windows, weak pixel motion, overlapping speech, ambiguous candidates, speaker-label changes, and assignments still awaiting repeated evidence. Original source media is not uploaded as a workflow artifact.

## Interpretation and limitations

A successful run proves that the real-media audiovisual processing path executes end-to-end. If the log reports that the diarization-guided mouth-motion path was used, it proves that the path reached its internal confidence threshold on this sample.

It does **not** establish speaker-to-face accuracy, precision, recall, identity error rate, or diarization error rate. This fixture is a single-person close-up with a known camera/microphone pairing. It does not test choosing between multiple visible faces. A genuine multi-face accuracy benchmark still needs independently labeled face tracks and speaker turns on held-out wide-view footage, followed by frame/turn-level metric calculation.

The run is separate from the English/Kiswahili audio-only smoke tests and does not alter the Windows release package.


## Multi-person fixture

The single-person and multi-person fixtures now both pair media only over the common video/audio interval. The multi-person reference generator clips partially overlapping manual turns to that interval and omits turns that start at or beyond its end before writing both the JSON diarization file and SRT cues. The application applies the same defensive normalization when reading any user-supplied diarization JSON: partially overlapping turns are clipped, fully out-of-range turns are discarded, and malformed timestamps/labels still fail validation.


The same workflow also runs `scripts/ami-multiperson-benchmark.sh`. It uses the four ES2010a close-up cameras in a 2×2 mosaic, the synchronized headset mix, and AMI's manually transcribed NXT segment annotations. It does **not** use RustKlap's own diarizer to create its reference labels. It parses the manually transcribed per-speaker segment XML and uses the session-specific camera/participant map as independent identity ground truth.

For ES2010a the published mapping is A=PM=Closeup4, B=ID=Closeup2, C=UI=Closeup3, and D=ME=Closeup1. In the mosaic, Closeup1/2 are top-left/top-right and Closeup3/4 are bottom-left/bottom-right. The expected identity quadrants are therefore D=top-left, B=top-right, C=bottom-left, and A=bottom-right. RustKlap's confident speaker-to-quadrant votes are compared with those reference identities. A result is only a pass when at least three participant labels receive votes and at least 70% of confident votes point to the expected quadrant. Otherwise the artifact records an inconclusive/no-association outcome; the mouth-motion threshold is not relaxed.

The speaker turns are sourced from AMI's manually transcribed `segments/*.segments.xml` files, not model-generated diarization. The camera-to-participant mapping is the official ES2010a signal map. This is a genuine four-person AV integration test with independent turn and camera identity labels, but the reference identities are camera-level mappings rather than hand-labelled face boxes for every frame. It must not be presented as a full frame-level face-identification accuracy study. AMI documents its manual annotations as NXT XML under CC BY 4.0 and publishes the ES2010a participant/camera/channel map ([annotation download](https://groups.inf.ed.ac.uk/ami/download/), [signal map](https://groups.inf.ed.ac.uk/ami/corpus/signals.shtml)).
