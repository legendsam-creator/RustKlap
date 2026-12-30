# Speaker-to-face matching: method and limitations

RustKlap's speaker-aware framing is a **visual track association heuristic**, not face recognition or identity verification.

## Current method

- Audio diarization supplies anonymous speaker labels and time intervals.
- The video path detects and tracks visible frontal faces using the bundled CPU face detector.
- At a low sampling rate (4 frames per second), it compares pixel changes in a mouth-region crop with changes in a control region above the mouth. This attempts to discount camera motion, lighting changes and whole-head movement. Because the scan rate is much lower than a normal video frame rate, its tracker uses a wider centroid-distance gate and tolerates up to 12 missed samples (three seconds) before closing a face track; the later quadrant-purity filter still rejects tracks that migrate between camera regions.
- A face track is considered only when its mouth-motion score clears a minimum threshold and is clearly stronger than competing tracks.
- An association requires repeated evidence; a new face assignment is not accepted on a single frame. Ambiguous overlapping speaker intervals are not treated as a unique active speaker for a single-face crop.

## What has and has not been validated

The Windows regression suite contains synthetic tests for localized mouth motion, rejection of uniform movement, overlapping-speaker ambiguity, independent per-speaker assignments, repeated dominant evidence and resistance to one-frame track switches. These tests passed in CI.

The release smoke recordings are **audio-only**. They validate diarization output structure and speaker separation, not speaker-to-face matching. No labeled audiovisual benchmark has yet been run, so RustKlap has no measured face-association accuracy, precision/recall, or identity error rate. Do not interpret a selected face as proof of who spoke.

## Known failure modes

Association can be absent or wrong when a speaker is off camera, multiple people move their mouths, speakers overlap, faces are occluded or turned away, the camera cuts or moves, lighting changes, video resolution is poor, or speech is dubbed/voice-over. The 2-fps sampling can miss short utterances and rapid turn changes. Pixel motion is not equivalent to phoneme-level lip synchronization.

## Recommended use

Treat speaker-aware framing as an optional editing aid. Review every suggested crop before export, especially for interviews, group conversations, panel discussions and edited footage. When evidence is weak or overlapping, prefer a neutral/wider crop rather than assuming an identity. A future accuracy claim requires consented audiovisual recordings with manually verified speaker-to-face labels, a held-out test set, and reported metrics broken down by overlap, camera conditions and language.
