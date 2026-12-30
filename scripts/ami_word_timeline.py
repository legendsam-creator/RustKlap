"""Build AMI 1.6.2 speaker activity from word-level NXT annotations."""

from __future__ import annotations
import math
import xml.etree.ElementTree as ET
from pathlib import Path

def _local_name(tag: str) -> str:
    return tag.rsplit("}", 1)[-1]

def _time_pair(node: ET.Element, start_key: str, end_key: str):
    try:
        start = float(node.attrib[start_key])
        end = float(node.attrib[end_key])
    except (KeyError, TypeError, ValueError):
        return None
    if not math.isfinite(start) or not math.isfinite(end) or start < 0 or end <= start:
        return None
    return start, end

def _read_segment_bounds(path: Path):
    root = ET.parse(path).getroot()
    bounds = []
    for node in root.iter():
        if _local_name(node.tag) != "segment":
            continue
        interval = _time_pair(node, "transcriber_start", "transcriber_end")
        if interval is None:
            interval = _time_pair(node, "starttime", "endtime")
        if interval is not None:
            bounds.append(interval)
    if not bounds:
        raise ValueError(f"No valid speaker segment bounds in {path}")
    return bounds

def build_speech_intervals(segment_path, word_path, speaker, media_duration,
                           pad_before=0.08, pad_after=0.08, merge_gap=0.16):
    """Return padded/merged word intervals and accepted source word count.

    Words outside the corresponding speaker-turn bounds are excluded. Small
    edge padding covers articulation timing; longer pauses remain inactive.
    """
    segment_path = Path(segment_path)
    word_path = Path(word_path)
    if not math.isfinite(media_duration) or media_duration <= 0:
        raise ValueError("media_duration must be a positive finite number")
    if min(pad_before, pad_after, merge_gap) < 0:
        raise ValueError("padding and merge_gap must be non-negative")
    segment_bounds = _read_segment_bounds(segment_path)
    root = ET.parse(word_path).getroot()
    words = []
    for node in root.iter():
        if _local_name(node.tag) != "w":
            continue
        interval = _time_pair(node, "starttime", "endtime")
        if interval is None:
            continue
        start, end = interval
        if end > media_duration or not "".join(node.itertext()).strip():
            continue
        contained = any(
            start >= seg_start - 0.05 and end <= seg_end + 0.05
            for seg_start, seg_end in segment_bounds
        )
        if contained:
            words.append((max(0.0, start - pad_before), min(media_duration, end + pad_after)))
    words.sort()
    if not words:
        raise ValueError(f"No timed words matched the speaker segments for {speaker}")
    merged = []
    for start, end in words:
        if merged and start - merged[-1][1] <= merge_gap:
            merged[-1][1] = max(merged[-1][1], end)
        else:
            merged.append([start, end])
    intervals = [
        {"start": round(start, 3), "end": round(end, 3), "speaker": speaker}
        for start, end in merged
    ]
    return intervals, len(words)
