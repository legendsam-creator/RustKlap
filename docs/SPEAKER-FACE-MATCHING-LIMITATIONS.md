# Speaker-to-face matching: method and limitations

RustKlap's speaker-aware framing is a **visual track-association heuristic**, not face recognition or identity verification.

## Current method

- Audio diarization supplies anonymous speaker labels and time intervals.
- The video path samples at 4 frames per second and detects/tracks frontal faces with the bundled CPU detector. It preserves up to 640 pixels of scan width, so a native 640-pixel four-camera mosaic is no longer reduced to 480 pixels before mouth analysis.
- The low-rate tracker uses a wider centroid-distance gate and tolerates up to 12 missed samples (three seconds) before closing a track. A primary face track must meet a clip-relative observation minimum (six to twenty samples) and keep at least 80% of its detections in one camera quadrant.
- After scanning, each quadrant is anchored to its most persistent face track. At each timestamp the motion sampler uses that exact track when present, or the nearest same-quadrant detection within a small normalized center-distance gate when tracker IDs change. Detections outside the anchor region are ignored, even when a false-positive rectangle is larger.
- For the anchored face, the video path compares changes in a mouth-region crop with a control region above the mouth. This attempts to discount camera motion, lighting changes and whole-head movement.
- Missing face detections and frames without a valid time-separated mouth comparison are treated as unknown observations, not zero mouth motion, and are excluded from the active/inactive sample denominators. A measured comparison with no movement remains a valid zero.
- Speaker-to-quadrant association is performed over the full clip with a one-to-one constraint. Weak associations may remain unassigned. Overlapping speaker intervals are not treated as a unique active speaker.

## Validation status

The Linux regression suite, native Windows MSVC build/package and English/Kiswahili audio-diarization recordings have passed. The single-person AMI audiovisual smoke has also passed; it demonstrates that the visual active-speaker path can produce framing evidence on one synchronized close-up, not that the identity is correct in a multi-person setting.

The four-participant ES2010a integration benchmark has **not passed**. In run 52695046699, all four participants received repeated votes, but only 22 of 70 votes matched the official camera map (31.4%). A and B were mapped correctly; C was mapped to top-left and D to bottom-left. Reviewing the detections revealed that large Haar false positives can be selected over the participant face when motion sampling simply takes the largest rectangle in a quadrant. A new persistent-face spatial anchor filter has been implemented but has not yet passed the benchmark. The system therefore does not have a defensible multi-person face-association accuracy claim. The release gate remains closed until the corrected implementation passes.

## Known failure modes

Association can be absent or wrong when a speaker is off camera, several people move while listening, speakers overlap, faces are occluded or turned away, the camera cuts or moves, lighting changes, video resolution is poor, or speech is dubbed/voice-over. Haar detectors can also return plausible-looking non-face rectangles on high-contrast background objects; these must not be allowed to replace the spatially anchored participant face. Four-frame-per-second sampling can miss short utterances and rapid turn changes. Pixel motion is not equivalent to phoneme-level lip synchronization, and a persistent face track can still be fragmented or incorrect.

## Recommended use

Treat speaker-aware framing as an optional editing aid, not an automatic identity decision. Review every suggested crop before export, especially for interviews, group conversations, panel discussions and edited footage. When evidence is weak or overlapping, prefer a neutral/wider crop rather than assuming an identity. Any future accuracy claim requires consented audiovisual recordings with manually verified speaker-to-face labels, a held-out test set, and reported metrics broken down by overlap, camera conditions and language.
