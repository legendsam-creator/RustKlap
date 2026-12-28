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
4. Runs RustKlap's existing `--speaker-aware` video path with the diarization JSON.
5. Verifies that a rendered clip was produced and records whether the mouth-motion association path reached its confidence threshold or fell back to dominant-face framing.

The CI artifact contains the diagnostic log, diarization JSON, result marker and rendered output when available. Original source media is not uploaded as a workflow artifact.

## Interpretation and limitations

A successful run proves that the real-media audiovisual processing path executes end-to-end. If the log reports that the diarization-guided mouth-motion path was used, it proves that the path reached its internal confidence threshold on this sample.

It does **not** establish speaker-to-face accuracy, precision, recall, identity error rate, or diarization error rate. This fixture is a single-person close-up with a known camera/microphone pairing. It does not test choosing between multiple visible faces. A genuine multi-face accuracy benchmark still needs independently labeled face tracks and speaker turns on held-out wide-view footage, followed by frame/turn-level metric calculation.

The run is separate from the English/Kiswahili audio-only smoke tests and does not alter the Windows release package.
