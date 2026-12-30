# Speaker-to-face matching: method and limitations

RustKlap's speaker-aware framing is a **visual track-association heuristic**, not face recognition or identity verification.

## Current method

- Audio diarization supplies speaker labels and reference intervals.
- The video path samples at 4 frames per second and compares mouth-region changes with an upper-face control region approximately half a second apart.
- A persistent face track must be observed repeatedly and remain in one camera quadrant. Track selection prioritizes observation count; rectangle area is only a tie-break, reducing the chance that a larger, intermittent detector rectangle displaces the consistently observed participant face.
- After a quadrant anchor is selected, nearby same-quadrant detections are accepted within the normalized center-distance gate. Motion history is maintained per camera quadrant so tracker-ID changes do not erase the comparison baseline.
- Missing face detections and invalid time-separated comparisons remain unknown, not zero motion.
- A uniquely active speaker contributes active evidence; other speakers contribute inactive evidence. Unlabelled intervals contribute inactive evidence for the labelled speakers in that fixture. Intervals with overlapping reference speakers are ambiguous and are excluded from both active and inactive denominators.
- Speaker-to-quadrant assignment is solved globally with a one-to-one constraint. Weak assignments remain inconclusive rather than being forced into unused quadrants.

## Validation status

The latest fully completed workflow before the current correction was run **52705733967** on commit `0718a21`. Linux regression validation, Windows MSVC build/package and the English/Kiswahili recording tests passed. The audiovisual release gate did not pass:

- Four-participant AMI: only 3 of 4 participants received repeated predictions; 30 of 68 votes matched the official camera map (44.12%). A was correct; B and D were mapped incorrectly; C remained inconclusive.
- Single-person AMI: failed because the selected 25-second candidate was speech-heavy (93 of 100 sampled frames were marked PM-active), and the evidence collector discarded all PM-inactive intervals. The test therefore could not form its required negative baseline.

The current correction selects an exact balanced 180-second four-participant input instead of allowing RustKlap to choose a second, biased 180-second sub-window; it preserves overlap annotations so overlaps are not mistaken for silence; and it creates a balanced 60-second PM-active/PM-inactive input for the single-person smoke. It also changes primary-track selection to prefer repeated observations over accumulated rectangle area. **These changes are pending CI validation; they are not yet evidence of a passing benchmark.** The 2.8 motion threshold, minimum repeated-vote requirement, one-to-one mapping rule and 70% accuracy gate remain unchanged.

## Known failure modes

Association can be absent or wrong when a speaker is off camera, several people move while listening, speakers overlap, faces are occluded or turned away, the camera cuts or moves, lighting changes, video resolution is poor, or speech is dubbed/voice-over. Haar detectors can return plausible-looking non-face rectangles on high-contrast background objects. Four-frame-per-second sampling can miss short utterances and rapid turn changes. Pixel motion is not equivalent to phoneme-level lip synchronization, and a persistent face track can still be fragmented or incorrect.

## Recommended use

Treat speaker-aware framing as an optional editing aid, not an automatic identity decision. Review every suggested crop before export, especially for interviews, group conversations, panel discussions and edited footage. When evidence is weak or overlapping, prefer a neutral/wider crop rather than assuming an identity. Any future accuracy claim requires consented audiovisual recordings with manually verified speaker-to-face labels, a held-out test set, and reported metrics broken down by overlap, camera conditions and language.
