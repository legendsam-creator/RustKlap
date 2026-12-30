import tempfile
import unittest
from pathlib import Path
from ami_word_timeline import build_speech_intervals

class WordTimelineTests(unittest.TestCase):
    def test_words_are_bounded_by_speaker_turns_and_small_gaps_merge(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            segments = root / "segments.xml"
            words = root / "words.xml"
            segments.write_text(
                '<root><segment transcriber_start="1" transcriber_end="3"/>'
                '<segment transcriber_start="4" transcriber_end="5"/></root>',
                encoding="utf-8")
            words.write_text(
                '<root><w starttime="0.70" endtime="0.90">outside</w>'
                '<w starttime="1.10" endtime="1.20">hello</w>'
                '<w starttime="1.24" endtime="1.40">there</w>'
                '<w starttime="2.00" endtime="2.30">pause</w>'
                '<w starttime="4.10" endtime="4.25">again</w>'
                '<w starttime="4.30" endtime="4.20">invalid</w>'
                '<w starttime="5.20" endtime="5.40">beyond</w></root>',
                encoding="utf-8")
            intervals, count = build_speech_intervals(
                segments, words, "A", 6.0, pad_before=0.08, pad_after=0.08, merge_gap=0.16)
        self.assertEqual(count, 4)
        self.assertEqual(len(intervals), 3)
        self.assertEqual(intervals[0], {"start": 1.02, "end": 1.48, "speaker": "A"})
        self.assertEqual(intervals[1], {"start": 1.92, "end": 2.38, "speaker": "A"})
        self.assertEqual(intervals[2], {"start": 4.02, "end": 4.33, "speaker": "A"})

    def test_word_activity_retains_real_pauses(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            segments = root / "segments.xml"
            words = root / "words.xml"
            segments.write_text('<root><segment transcriber_start="0" transcriber_end="5"/></root>', encoding="utf-8")
            words.write_text(
                '<root><w starttime="1" endtime="1.1">one</w><w starttime="2" endtime="2.1">two</w></root>',
                encoding="utf-8")
            intervals, count = build_speech_intervals(segments, words, "B", 5.0)
        self.assertEqual(count, 2)
        self.assertEqual(len(intervals), 2)
        self.assertLess(intervals[0]["end"], intervals[1]["start"])

    def test_mismatched_word_annotation_is_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            segments = root / "segments.xml"
            words = root / "words.xml"
            segments.write_text('<root><segment transcriber_start="10" transcriber_end="12"/></root>', encoding="utf-8")
            words.write_text('<root><w starttime="1" endtime="1.2">wrong turn</w></root>', encoding="utf-8")
            with self.assertRaises(ValueError):
                build_speech_intervals(segments, words, "C", 20.0)

if __name__ == "__main__":
    unittest.main()
