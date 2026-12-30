# Speaker-to-face matching: method and limitations

RustKlap's speaker-aware framing is a **visual track-association heuristic**, not face recognition or identity verification.

## Current method

- Audio diarization supplies speaker labels and reference intervals.
- The video path samples at 8 frames per second and compares mouth-region changes with an upper-face control region approximately 0.25–0.375 seconds apart.
- A persistent face track must be observed repeatedly and remain in one camera quadrant. In a fixed 2×2 camera mosaic, its mean center must also be within a normalized 0.16 distance of that quadrant's center. This rejects peripheral Haar detections before persistence ranking; among eligible tracks, repeated observations take priority, with face area and centrality used only as tie-breakers. If no plausible central track exists, the quadrant is left unanchored rather than accepting a peripheral false positive.
- After a quadrant anchor is selected, nearby same-quadrant detections are accepted within the normalized center-distance gate. Motion history is maintained per camera quadrant so tracker-ID changes do not erase the comparison baseline.
- Missing face detections and invalid time-separated comparisons remain unknown, not zero motion.
- A uniquely active speaker contributes active evidence; other speakers contribute inactive evidence. Unlabelled intervals contribute inactive evidence for the labelled speakers in that fixture. Intervals with overlapping reference speakers are ambiguous and are excluded from both active and inactive denominators.
- Speaker-to-quadrant assignment is solved globally with a one-to-one constraint. Weak assignments remain inconclusive rather than being forced into unused quadrants.

## Validation status

The latest completed workflow before this correction was run **52715757496** on commit `ee72ee3`. Linux regression validation, Windows MSVC build/package and the English/Kiswahili recording tests passed. The audiovisual release gate did not pass:

- Four-participant AMI: only 3 of 4 participants received repeated predictions; 0 of 64 votes matched the official camera map (0%). A, B and D were mapped incorrectly; C remained inconclusive.
- Single-person AMI: failed because the selected 25-second candidate was speech-heavy (93 of 100 sampled frames were marked PM-active), and the evidence collector discarded all PM-inactive intervals. The test therefore could not form its required negative baseline.

The previous correction selected an exact balanced 180-second four-participant input, preserved overlap annotations, created a balanced 60-second PM-active/PM-inactive single-person input, and changed primary-track selection to prefer repeated observations. GitHub Actions run **52710677718** confirmed that the four-participant gate still failed: only 2/4 labels received repeated predictions and none of 40 votes matched the official quadrant. Its diagnostics showed that the highest-observation bottom-left track was peripheral (center 0.351, 0.892), while another plausible track was closer to the camera's participant position (0.329, 0.814). The quadrant-relative center gate fixed the identified peripheral-track selection but did not fix speaker mapping. The media audit found zero-based camera starts aligned within one frame, 25-fps streams with continuous 40 ms PTS steps, and headset audio aligned to within 50 ms. The A-channel annotation/audio-energy check had its strongest correlation near zero offset, so a large fixed synchronization shift is not supported by the measurements. The remaining evidence points to coarse turn labels and sparse mouth-motion sampling. This correction uses AMI 1.6.2 word timings inside each speaker's segment bounds and moves the visual scan to 8 fps with 0.25–0.375 second comparisons. **The correction is pending CI validation; it is not evidence of a passing benchmark.** The 2.8 motion threshold, minimum repeated-vote requirement, one-to-one mapping rule and 70% accuracy gate remain unchanged.

## Known failure modes

Association can be absent or wrong when a speaker is off camera, several people move while listening, speakers overlap, faces are occluded or turned away, the camera cuts or moves, lighting changes, video resolution is poor, or speech is dubbed/voice-over. Haar detectors can return plausible-looking non-face rectangles on high-contrast background objects. Sparse image sampling can miss short articulations; 8-fps scanning reduces, but does not eliminate, this limitation. Word boundaries still differ slightly from visible lip motion. Pixel motion is not equivalent to phoneme-level lip synchronization, and a persistent face track can still be fragmented or incorrect.

## Recommended use

Treat speaker-aware framing as an optional editing aid, not an automatic identity decision. Review every suggested crop before export, especially for interviews, group conversations, panel discussions and edited footage. When evidence is weak or overlapping, prefer a neutral/wider crop rather than assuming an identity. Any future accuracy claim requires consented audiovisual recordings with manually verified speaker-to-face labels, a held-out test set, and reported metrics broken down by overlap, camera conditions and language.
