use std::cmp::Ordering;

#[derive(Debug, Clone, PartialEq)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub start: f64,
    pub end: f64,
    pub score: f64,
    pub excerpt: String,
}

fn parse_timestamp(input: &str) -> Option<f64> {
    let value = input.trim().replace(',', ".");
    let mut parts = value.split(':');
    let hours = parts.next()?.parse::<f64>().ok()?;
    let minutes = parts.next()?.parse::<f64>().ok()?;
    let seconds = parts.next()?.parse::<f64>().ok()?;
    if parts.next().is_some()
        || !hours.is_finite()
        || !minutes.is_finite()
        || !seconds.is_finite()
        || hours < 0.0
        || !(0.0..60.0).contains(&minutes)
        || !(0.0..60.0).contains(&seconds)
    {
        return None;
    }
    Some(hours * 3600.0 + minutes * 60.0 + seconds)
}

/// Parse an SRT subtitle document into time-aligned cues.
pub fn parse_srt(input: &str) -> Vec<Cue> {
    let normalized = input
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut cues = Vec::new();

    for block in normalized.split("\n\n") {
        let lines: Vec<&str> = block
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();

        let Some((time_index, time_line)) = lines
            .iter()
            .enumerate()
            .find(|(_, line)| line.contains("-->"))
        else {
            continue;
        };

        let mut times = time_line.split("-->");
        let Some(start) = times.next().and_then(parse_timestamp) else {
            continue;
        };
        let Some(end) = times.next().and_then(parse_timestamp) else {
            continue;
        };
        if times.next().is_some() || !start.is_finite() || !end.is_finite() || end <= start {
            continue;
        }

        let text = lines
            .iter()
            .skip(time_index + 1)
            .copied()
            .collect::<Vec<_>>()
            .join(" ");
        let text = strip_srt_tags(&text);
        if !text.is_empty() {
            cues.push(Cue { start, end, text });
        }
    }

    cues.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(Ordering::Equal));
    cues
}

fn strip_srt_tags(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut inside_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => inside_tag = true,
            '>' => inside_tag = false,
            _ if !inside_tag => output.push(ch),
            _ => {}
        }
    }
    output
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

fn text_score(text: &str, cue_count: usize, duration: f64) -> f64 {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();
    if words.is_empty() || duration <= 0.0 {
        return 0.0;
    }

    const HOOKS: &[&str] = &[
        "how",
        "why",
        "what",
        "secret",
        "mistake",
        "never",
        "always",
        "important",
        "surprising",
        "surprise",
        "because",
        "problem",
        "solution",
        "lesson",
        "learn",
        "tip",
        "trick",
        "truth",
        "wrong",
        "right",
        "best",
        "worst",
        "first",
        "finally",
        "instead",
        "remember",
        "discover",
        "imagine",
        "actually",
        "danger",
        "reason",
        "difference",
        "three",
        "five",
        "step",
        "steps",
        "result",
        "works",
        "fails",
    ];

    let hook_hits = HOOKS.iter().filter(|word| lower.contains(**word)).count() as f64;
    let questions = text.matches('?').count() as f64;
    let numbers = words
        .iter()
        .filter(|word| word.chars().any(|c| c.is_ascii_digit()))
        .count() as f64;
    let lexical = (words.len() as f64 / duration).min(3.0);
    let coverage = (cue_count as f64 / (duration / 3.0).max(1.0)).min(1.0);

    // Transparent heuristic ranking, not a learned semantic model.
    (hook_hits * 2.1) + (questions * 1.2) + (numbers * 0.25) + (lexical * 2.0) + (coverage * 3.0)
}

/// Rank transcript windows whose durations fall within the supplied bounds.
pub fn find_candidates(
    cues: &[Cue],
    media_duration: f64,
    min_seconds: f64,
    max_seconds: f64,
) -> Vec<Candidate> {
    if cues.is_empty()
        || !media_duration.is_finite()
        || !min_seconds.is_finite()
        || !max_seconds.is_finite()
        || media_duration <= 0.0
        || min_seconds <= 0.0
        || max_seconds < min_seconds
    {
        return Vec::new();
    }

    let max_len = max_seconds.min(media_duration);
    let min_len = min_seconds.min(max_len);
    if max_len < min_len || max_len < 1.0 {
        return Vec::new();
    }

    let step = (min_len / 4.0).clamp(4.0, 12.0);
    let mut starts = vec![0.0];
    for cue in cues {
        starts.push((cue.start - 4.0).max(0.0));
        starts.push((cue.start / step).floor() * step);
    }
    starts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    starts.dedup_by(|a, b| (*a - *b).abs() < 2.0);

    let lengths = if (max_len - min_len).abs() < 1.0 {
        vec![min_len]
    } else {
        vec![min_len, (min_len + max_len) / 2.0, max_len]
    };

    let mut candidates = Vec::new();
    for start in starts {
        for length in &lengths {
            if start + length > media_duration {
                continue;
            }
            let end = start + length;
            let included: Vec<&Cue> = cues
                .iter()
                .filter(|cue| cue.end > start && cue.start < end)
                .collect();
            if included.is_empty() {
                continue;
            }
            let text = included
                .iter()
                .map(|cue| cue.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let score = text_score(&text, included.len(), *length);
            let excerpt = text.chars().take(180).collect::<String>();
            candidates.push(Candidate {
                start,
                end,
                score,
                excerpt,
            });
        }
    }

    candidates.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(Ordering::Equal));
    candidates
}

/// Choose the highest-scoring windows while limiting overlap between clips.
pub fn choose_non_overlapping(mut candidates: Vec<Candidate>, count: usize) -> Vec<Candidate> {
    candidates.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(Ordering::Equal));
    let mut chosen: Vec<Candidate> = Vec::new();

    for candidate in candidates {
        let overlaps = chosen.iter().any(|existing| {
            let intersection =
                (candidate.end.min(existing.end) - candidate.start.max(existing.start)).max(0.0);
            let shortest = (candidate.end - candidate.start)
                .min(existing.end - existing.start)
                .max(1.0);
            intersection / shortest > 0.35
        });

        if !overlaps {
            chosen.push(candidate);
            if chosen.len() >= count {
                break;
            }
        }
    }

    chosen.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(Ordering::Equal));
    chosen
}

pub fn format_srt_time(seconds: f64) -> String {
    let millis = (seconds.max(0.0) * 1000.0).round() as u64;
    let hours = millis / 3_600_000;
    let minutes = (millis / 60_000) % 60;
    let secs = (millis / 1000) % 60;
    let ms = millis % 1000;
    format!("{:02}:{:02}:{:02},{:03}", hours, minutes, secs, ms)
}

/// Rebase source SRT cues onto a selected clip's zero-based timeline.
pub fn slice_srt(cues: &[Cue], start: f64, end: f64) -> String {
    let mut output = String::new();
    for (index, cue) in cues
        .iter()
        .filter(|cue| cue.end > start && cue.start < end)
        .enumerate()
    {
        let local_start = (cue.start.max(start) - start).max(0.0);
        let local_end = (cue.end.min(end) - start).max(local_start + 0.05);
        output.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            index + 1,
            format_srt_time(local_start),
            format_srt_time(local_end),
            cue.text
        ));
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRT: &str = "1\n00:00:01,000 --> 00:00:04,000\nWhy does this work?\n\n2\n00:00:05,000 --> 00:00:08,000\nHere is the surprising reason.\n";

    #[test]
    fn parses_srt_cues_and_html_tags() {
        let cues =
            parse_srt("1\n00:00:01,000 --> 00:00:04,000\n<i>Hello</i> world &amp; friends\n");
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].text, "Hello world & friends");
        assert!((cues[0].start - 1.0).abs() < 0.001);
    }

    #[test]
    fn finds_and_selects_candidates() {
        let cues = parse_srt(SRT);
        let candidates = find_candidates(&cues, 60.0, 10.0, 20.0);
        assert!(!candidates.is_empty());
        let selected = choose_non_overlapping(candidates, 1);
        assert_eq!(selected.len(), 1);
    }

    #[test]
    fn slices_captions_to_clip_timeline() {
        let cues = parse_srt(SRT);
        let sliced = slice_srt(&cues, 2.0, 7.0);
        assert!(sliced.contains("00:00:00,000 --> 00:00:02,000"));
        assert!(sliced.contains("surprising reason"));
    }

    #[test]
    fn rejects_invalid_timecodes() {
        assert!(parse_srt("1\n00:99:00,000 --> 00:99:02,000\nnope\n").is_empty());
        assert!(parse_srt("1\nNaN:00:00,000 --> 00:00:02,000\nnope\n").is_empty());
    }

    #[test]
    fn preserves_multiline_captions_as_single_cue() {
        let cues = parse_srt("1\n00:00:00,000 --> 00:00:02,000\nFirst line\nSecond line\n");
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].text, "First line Second line");
    }

    #[test]
    fn rejects_invalid_candidate_ranges() {
        let cues = parse_srt(SRT);
        assert!(find_candidates(&cues, 60.0, f64::NAN, 20.0).is_empty());
        assert!(find_candidates(&cues, 60.0, 20.0, 10.0).is_empty());
    }
}
