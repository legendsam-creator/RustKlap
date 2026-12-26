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

/// A local user rating represented only by normalized transcript keywords.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedbackExample {
    pub positive: bool,
    pub terms: Vec<String>,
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
    let words: Vec<&str> = lower
        .split(|ch: char| !ch.is_alphanumeric() && ch != '\'')
        .filter(|word| !word.is_empty())
        .collect();
    if words.is_empty() || !duration.is_finite() || duration <= 0.0 {
        return 0.0;
    }

    const HOOKS: &[&str] = &[
        "how", "why", "what", "secret", "mistake", "never", "always", "important",
        "surprising", "surprise", "problem", "solution", "lesson", "learn", "tip",
        "trick", "truth", "wrong", "right", "best", "worst", "finally", "instead",
        "remember", "discover", "imagine", "actually", "danger", "reason",
        "difference", "result", "fails", "works",
    ];
    const SWAHILI_HOOKS: &[&str] = &[
        "nini", "siri", "kosa", "makosa", "kamwe", "daima", "muhimu", "ajabu",
        "tatizo", "suluhisho", "somo", "kujifunza", "ukweli", "tofauti", "matokeo",
        "hatimaye", "sababu", "gundua", "fikiria", "hatari", "bora", "mbaya",
    ];
    const CONTRAST: &[&str] = &["but", "however", "instead", "although", "yet", "except"];
    const SWAHILI_CONTRAST: &[&str] = &["lakini", "ingawa", "badala", "ila"];
    const CAUSAL: &[&str] = &["because", "therefore", "reason", "result", "means", "so"];
    const SWAHILI_CAUSAL: &[&str] = &["sababu", "hivyo", "maana", "matokeo"];
    const PAYOFF: &[&str] = &[
        "solution", "lesson", "learn", "finally", "discover", "understand", "works",
        "fails", "changed", "improved", "answer", "result",
    ];
    const SWAHILI_PAYOFF: &[&str] = &[
        "suluhisho", "somo", "kujifunza", "hatimaye", "gundua", "elewa", "jibu",
        "matokeo", "imebadilika", "imeboreshwa",
    ];
    const AUDIENCE: &[&str] = &["you", "your", "we", "our", "i", "my"];
    const SWAHILI_AUDIENCE: &[&str] = &["wewe", "yako", "yenu", "sisi", "yetu", "mimi", "yangu"];
    const FILLERS: &[&str] = &["um", "uh", "erm", "basically"];
    const SWAHILI_FILLERS: &[&str] = &["yaani", "eh", "hmm"];

    let contains_any = |terms: &[&str]| words.iter().any(|word| terms.contains(word));
    let distinct_hook_hits = HOOKS
        .iter()
        .chain(SWAHILI_HOOKS.iter())
        .filter(|term| words.iter().any(|word| *word == **term))
        .count() as f64;
    let contrast_hits = words
        .iter()
        .filter(|word| CONTRAST.contains(word) || SWAHILI_CONTRAST.contains(word))
        .count()
        .min(3) as f64;
    let causal_hits = words
        .iter()
        .filter(|word| CAUSAL.contains(word) || SWAHILI_CAUSAL.contains(word))
        .count()
        .min(3) as f64;
    let payoff_hits = words
        .iter()
        .filter(|word| PAYOFF.contains(word) || SWAHILI_PAYOFF.contains(word))
        .count()
        .min(3) as f64;
    let audience_hits = words
        .iter()
        .filter(|word| AUDIENCE.contains(word) || SWAHILI_AUDIENCE.contains(word))
        .count()
        .min(5) as f64;
    let number_hits = words
        .iter()
        .filter(|word| word.chars().any(|ch| ch.is_ascii_digit())
            || matches!(**word, "one" | "two" | "three" | "four" | "five" | "six" | "seven" | "eight" | "nine" | "ten"
                | "moja" | "mbili" | "tatu" | "nne" | "tano" | "sita" | "saba" | "nane" | "tisa" | "kumi"))
        .count()
        .min(4) as f64;
    let filler_hits = words
        .iter()
        .filter(|word| FILLERS.contains(word) || SWAHILI_FILLERS.contains(word))
        .count()
        .min(5) as f64;

    let questions = text.matches('?').count().min(2) as f64;
    let exclamations = text.matches('!').count().min(2) as f64;
    let sentences = text
        .chars()
        .filter(|ch| matches!(ch, '.' | '?' | '!'))
        .count()
        .min(5) as f64;
    let has_complete_ending = text.trim_end().ends_with(['.', '?', '!']);
    let has_opening_pattern = [
        "here's why", "here is why", "this is why", "the reason", "what happens",
        "how to", "the truth", "the problem", "kwa nini", "jinsi ya",
        "hii ndiyo sababu", "hii ndio sababu", "ukweli ni kwamba", "tatizo ni",
        "suluhisho ni",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase));

    let words_per_minute = words.len() as f64 * 60.0 / duration;
    let density_score = if (95.0..=205.0).contains(&words_per_minute) {
        5.0
    } else if words_per_minute < 95.0 {
        (words_per_minute / 95.0) * 5.0
    } else {
        (5.0 - ((words_per_minute - 205.0) / 45.0)).max(0.0)
    };

    let unique_ratio = {
        let mut unique = words.clone();
        unique.sort_unstable();
        unique.dedup();
        unique.len() as f64 / words.len() as f64
    };
    let coverage = (cue_count as f64 / (duration / 3.0).max(1.0)).min(1.0);

    // Explainable transcript-only baseline. The window-level scorer below adds
    // temporal structure, specificity, and transcript-boundary quality.
    let mut score = distinct_hook_hits * 1.8
        + contrast_hits * 1.7
        + causal_hits * 1.25
        + payoff_hits * 1.4
        + audience_hits * 0.35
        + number_hits * 0.6
        + questions * 2.0
        + exclamations * 0.6
        + sentences * 0.3
        + density_score
        + coverage * 2.0
        + unique_ratio * 2.0;

    if has_complete_ending {
        score += 1.0;
    }
    if has_opening_pattern {
        score += 2.0;
    }
    if contains_any(&["subscribe", "follow", "share", "fuata", "shiriki", "jisajili"]) {
        score += 0.35;
    }
    score -= filler_hits * 0.8;
    score.max(0.0)
}

fn tokenize_highlight_text(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|ch: char| !ch.is_alphanumeric() && ch != '\'')
        .filter(|word| !word.is_empty())
        .map(str::to_string)
        .collect()
}

fn has_any_token(words: &[String], terms: &[&str]) -> bool {
    words.iter().any(|word| terms.contains(&word.as_str()))
}

fn phase_text(cues: &[&Cue], start: f64, end: f64) -> String {
    cues.iter()
        .filter(|cue| {
            let midpoint = (cue.start + cue.end) / 2.0;
            midpoint >= start && midpoint < end
        })
        .map(|cue| cue.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A structured, explainable transcript score. It rewards a clear opening,
/// a development/pivot, and a closing payoff instead of simply counting
/// attention words anywhere in a window.
fn score_highlight_window(
    cues: &[&Cue],
    start: f64,
    end: f64,
    document_frequency: &std::collections::HashMap<String, usize>,
    corpus_cues: usize,
) -> f64 {
    if cues.is_empty() || end <= start {
        return 0.0;
    }

    const HOOK_TERMS: &[&str] = &[
        "why", "how", "what", "secret", "mistake", "truth", "problem", "surprising",
        "imagine", "remember", "nini", "siri", "kosa", "ukweli", "tatizo", "ajabu",
        "kwa", "jinsi", "fikiria", "gundua",
    ];
    const PIVOT_TERMS: &[&str] = &[
        "but", "however", "although", "yet", "instead", "because", "therefore",
        "lakini", "ingawa", "badala", "sababu", "hivyo", "maana",
    ];
    const PAYOFF_TERMS: &[&str] = &[
        "therefore", "solution", "answer", "result", "finally", "learned", "works",
        "changed", "improved", "understand", "matokeo", "suluhisho", "jibu",
        "hatimaye", "imebadilika", "imeboreshwa", "elewa", "funzo",
    ];
    const LOW_INFORMATION: &[&str] = &[
        "the", "and", "that", "this", "with", "from", "have", "has", "was", "were",
        "are", "you", "your", "for", "but", "not", "they", "them", "then", "when",
        "what", "how", "kwa", "na", "ya", "wa", "ni", "za", "zao", "hiyo", "hii",
        "sana", "pia", "kama", "kwamba", "katika", "hivyo", "ndiyo", "ndio", "sisi",
        "wewe", "mimi", "yeye", "wao", "kila", "kuwa",
    ];

    let duration = end - start;
    let full_text = cues.iter().map(|cue| cue.text.as_str()).collect::<Vec<_>>().join(" ");
    let words = tokenize_highlight_text(&full_text);
    if words.is_empty() {
        return 0.0;
    }

    let opening = phase_text(cues, start, start + duration * 0.30);
    let middle = phase_text(cues, start + duration * 0.25, start + duration * 0.78);
    let closing = phase_text(cues, start + duration * 0.70, end);
    let opening_words = tokenize_highlight_text(&opening);
    let middle_words = tokenize_highlight_text(&middle);
    let closing_words = tokenize_highlight_text(&closing);

    let opening_hook = has_any_token(&opening_words, HOOK_TERMS)
        || opening.contains('?')
        || [
            "here's why", "here is why", "this is why", "the truth", "the problem",
            "kwa nini", "jinsi ya", "ukweli ni kwamba", "tatizo ni",
        ]
        .iter()
        .any(|phrase| opening.to_lowercase().contains(phrase));
    let development = has_any_token(&middle_words, PIVOT_TERMS)
        || middle.contains('?')
        || middle.to_lowercase().contains("on the other hand")
        || middle.to_lowercase().contains("kwa upande mwingine");
    let payoff = has_any_token(&closing_words, PAYOFF_TERMS)
        || closing.to_lowercase().contains("in the end")
        || closing.to_lowercase().contains("mwishowe");

    let arc_parts = [opening_hook, development, payoff].iter().filter(|part| **part).count();
    let mut structure_score = (opening_hook as u8 as f64) * 3.0
        + (development as u8 as f64) * 2.5
        + (payoff as u8 as f64) * 3.5;
    if arc_parts >= 2 {
        structure_score += 3.0;
    }
    if arc_parts == 3 {
        structure_score += 3.5;
    }

    // Reward words that distinguish this window from the rest of the source.
    // This is document-frequency weighting, not embedding-based semantics.
    let mut unique_words = words.clone();
    unique_words.sort_unstable();
    unique_words.dedup();
    let rare_terms = unique_words
        .iter()
        .filter(|word| word.chars().count() >= 4 && !LOW_INFORMATION.contains(&word.as_str()))
        .map(|word| {
            let seen = *document_frequency.get(word).unwrap_or(&1);
            ((corpus_cues as f64 + 1.0) / (seen as f64 + 1.0)).ln()
        })
        .collect::<Vec<_>>();
    let specificity = if rare_terms.is_empty() {
        0.0
    } else {
        (rare_terms.iter().sum::<f64>() / rare_terms.len() as f64 * 2.4).clamp(0.0, 4.5)
    };

    let total_cue_seconds = cues
        .iter()
        .map(|cue| (cue.end.min(end) - cue.start.max(start)).max(0.0))
        .sum::<f64>();
    let speech_coverage = (total_cue_seconds / duration).clamp(0.0, 1.0);
    let mut gaps = Vec::new();
    let mut ordered = cues.to_vec();
    ordered.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(Ordering::Equal));
    for pair in ordered.windows(2) {
        let gap = (pair[1].start - pair[0].end).max(0.0);
        gaps.push(gap);
    }
    let largest_gap = gaps.iter().copied().fold(0.0_f64, f64::max);
    let continuity_score = speech_coverage * 3.5 - (largest_gap - 1.4).max(0.0).min(4.0) * 0.75;

    let first = ordered.first().expect("non-empty cue window");
    let last = ordered.last().expect("non-empty cue window");
    let opening_gap = (first.start - start).max(0.0);
    let closing_gap = (end - last.end).max(0.0);
    let clipped_start = first.start < start - 0.25;
    let clipped_end = last.end > end + 0.25;
    let boundary_penalty = (opening_gap - 1.5).max(0.0).min(3.0) * 0.8
        + (closing_gap - 1.8).max(0.0).min(3.0) * 0.7
        + (clipped_start as u8 as f64) * 1.5
        + (clipped_end as u8 as f64) * 1.5;

    let legacy = text_score(&full_text, cues.len(), duration) * 0.55;
    let completion_bonus = if full_text.trim_end().ends_with(['.', '?', '!']) { 0.8 } else { 0.0 };
    (legacy + structure_score + specificity + continuity_score + completion_bonus - boundary_penalty)
        .max(0.0)
}

/// Rank transcript windows, optionally preferring transcript language matching a topic prompt.
pub fn find_candidates_with_preferences(
    cues: &[Cue],
    media_duration: f64,
    min_seconds: f64,
    max_seconds: f64,
    prompt: &str,
    feedback: &[FeedbackExample],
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

    let mut document_frequency = std::collections::HashMap::<String, usize>::new();
    for cue in cues {
        let mut terms = tokenize_highlight_text(&cue.text);
        terms.sort_unstable();
        terms.dedup();
        for term in terms {
            *document_frequency.entry(term).or_insert(0) += 1;
        }
    }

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
            let score = score_highlight_window(
                &included,
                start,
                end,
                &document_frequency,
                cues.len(),
            ) + prompt_relevance_score(&text, prompt)
                + feedback_relevance_score(&text, feedback);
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

/// Rank transcript windows using an optional topic prompt but no learned preferences.
pub fn find_candidates_with_prompt(
    cues: &[Cue],
    media_duration: f64,
    min_seconds: f64,
    max_seconds: f64,
    prompt: &str,
) -> Vec<Candidate> {
    find_candidates_with_preferences(cues, media_duration, min_seconds, max_seconds, prompt, &[])
}

/// Rank transcript windows without applying topic focus.
pub fn find_candidates(
    cues: &[Cue],
    media_duration: f64,
    min_seconds: f64,
    max_seconds: f64,
) -> Vec<Candidate> {
    find_candidates_with_preferences(cues, media_duration, min_seconds, max_seconds, "", &[])
}

/// Score lexical overlap between a prompt and a candidate transcript excerpt.
/// This is keyword matching only; it does not infer synonyms or meaning.
fn prompt_relevance_score(text: &str, prompt: &str) -> f64 {
    const STOP_WORDS: &[&str] = &[
        "a", "an", "and", "are", "as", "at", "be", "best", "by", "clip", "clips",
        "find", "for", "from", "how", "i", "in", "is", "it", "me", "moments",
        "of", "on", "or", "part", "show", "that", "the", "this", "to", "video",
        "was", "were", "what", "when", "where", "which", "who", "with", "you",
        "na", "wa", "ya", "za", "kwa", "ni", "katika", "hii", "hiyo", "ile", "hizo",
        "yake", "zao", "wako", "sana", "pia", "au", "si", "tu", "bila", "kama",
        "kwamba", "ambapo", "hivyo", "ndiyo", "ndio", "hapo", "huku", "huko",
        "kila", "kuwa", "mimi", "wewe", "sisi", "yeye", "wao",
    ];
    fn terms(value: &str) -> Vec<String> {
        value
            .to_lowercase()
            .split(|ch: char| !ch.is_alphanumeric())
            .filter(|word| word.chars().count() > 2 && !STOP_WORDS.contains(word))
            .map(str::to_string)
            .collect()
    }

    let requested = terms(prompt);
    if requested.is_empty() {
        return 0.0;
    }
    let candidate = terms(text);
    let mut unique_requested: Vec<&str> = Vec::new();
    for term in &requested {
        if !unique_requested.contains(&term.as_str()) {
            unique_requested.push(term.as_str());
        }
    }
    let matches = unique_requested
        .iter()
        .filter(|term| candidate.iter().any(|word| word == **term))
        .count();
    if matches == 0 {
        return 0.0;
    }

    let coverage = matches as f64 / unique_requested.len() as f64;
    let phrase_bonus = if prompt.trim().len() >= 4
        && text.to_lowercase().contains(&prompt.to_lowercase())
    {
        3.0
    } else {
        0.0
    };
    coverage * 18.0 + matches as f64 * 1.25 + phrase_bonus
}

/// Convert a rating and excerpt into a privacy-minimised feedback record.
/// Only normalized keywords are stored; original transcript sentences are not.
pub fn encode_feedback_record(id: &str, positive: bool, text: &str) -> String {
    let safe_id: String = id
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
        .take(80)
        .collect();
    format!(
        "{}\t{}\t{}",
        safe_id,
        if positive { "good" } else { "bad" },
        unique_terms(text).join(" ")
    )
}

/// Parse the local tab-separated feedback file.
pub fn parse_feedback_records(input: &str) -> Vec<FeedbackExample> {
    input
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\t');
            let id = fields.next()?;
            let rating = fields.next()?;
            let terms = fields.next()?;
            if id.is_empty() || !matches!(rating, "good" | "bad") {
                return None;
            }
            let terms = unique_terms(terms);
            if terms.is_empty() {
                return None;
            }
            Some(FeedbackExample {
                positive: rating == "good",
                terms,
            })
        })
        .collect()
}

fn unique_terms(value: &str) -> Vec<String> {
    const STOP_WORDS: &[&str] = &[
        "a", "an", "and", "are", "as", "at", "be", "best", "by", "clip", "clips",
        "find", "for", "from", "how", "i", "in", "is", "it", "me", "moments",
        "of", "on", "or", "part", "show", "that", "the", "this", "to", "video",
        "was", "were", "what", "when", "where", "which", "who", "with", "you",
        "na", "wa", "ya", "za", "kwa", "ni", "katika", "hii", "hiyo", "ile", "hizo",
        "yake", "zao", "wako", "sana", "pia", "au", "si", "tu", "bila", "kama",
        "kwamba", "ambapo", "hivyo", "ndiyo", "ndio", "hapo", "huku", "huko",
        "kila", "kuwa", "mimi", "wewe", "sisi", "yeye", "wao",
    ];
    let mut unique = Vec::new();
    let normalized = value.to_lowercase();
    for word in normalized
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| word.chars().count() > 2 && !STOP_WORDS.contains(word))
    {
        if !unique.iter().any(|seen| seen == word) {
            unique.push(word.to_string());
        }
    }
    // Store a bag of keywords, not reconstructable transcript word order.
    unique.sort_unstable();
    unique.truncate(24);
    unique
}

/// Lightweight Bernoulli Naive Bayes adjustment from local clip ratings.
/// It remains inactive until at least two positive and two negative examples exist.
pub fn feedback_relevance_score(text: &str, examples: &[FeedbackExample]) -> f64 {
    let positive: Vec<&FeedbackExample> = examples.iter().filter(|item| item.positive).collect();
    let negative: Vec<&FeedbackExample> = examples.iter().filter(|item| !item.positive).collect();
    if positive.len() < 2 || negative.len() < 2 {
        return 0.0;
    }
    let terms = unique_terms(text);
    if terms.is_empty() {
        return 0.0;
    }

    let mut total = 0.0;
    for term in &terms {
        let positive_hits = positive
            .iter()
            .filter(|item| item.terms.iter().any(|word| word == term))
            .count();
        let negative_hits = negative
            .iter()
            .filter(|item| item.terms.iter().any(|word| word == term))
            .count();
        let positive_odds = ((positive_hits + 1) as f64
            / (positive.len() - positive_hits + 1) as f64)
            .ln();
        let negative_odds = ((negative_hits + 1) as f64
            / (negative.len() - negative_hits + 1) as f64)
            .ln();
        total += positive_odds - negative_odds;
    }
    ((total / terms.len() as f64) * 2.0).clamp(-4.0, 4.0)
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
    fn ranks_complete_hook_contrast_and_payoff_above_generic_speech() {
        let strong = "Here is why this works. You may think it is simple, but the surprising result is a better solution because the first step changes everything!";
        let weak = "Today we are talking about something and then we will continue with a few other things.";
        assert!(text_score(strong, 6, 30.0) > text_score(weak, 6, 30.0));
    }

    #[test]
    fn ranks_kiswahili_hooks_contrast_and_payoff_above_generic_speech() {
        let strong = "Kwa nini watu hufanya makosa? Lakini hii ndiyo sababu suluhisho hili hatimaye linafanya kazi!";
        let weak = "Leo tunazungumza kuhusu mambo ya kawaida katika maisha yetu. Watu wanaendelea kufanya shughuli mbalimbali kila siku.";
        assert!(text_score(strong, 4, 24.0) > text_score(weak, 4, 24.0));
    }

    #[test]
    fn kiswahili_prompt_and_feedback_stopwords_keep_topic_terms() {
        assert!(prompt_relevance_score("Betri ya jua huhifadhi nishati", "betri ya jua") > 20.0);
        assert_eq!(prompt_relevance_score("video ya kawaida", "kwa na ya"), 0.0);
        let terms = unique_terms("betri ya jua na nishati kwa watu");
        assert!(terms.contains(&"betri".to_string()));
        assert!(!terms.iter().any(|term| ["ya", "na", "kwa"].contains(&term.as_str())));
    }

    #[test]
    fn penalizes_unusually_sparse_speech_and_filler_words() {
        let sparse = "Um, uh, this is basically the thing.";
        let clear = "This is the reason the method works because it gives you a clear result.";
        assert!(text_score(clear, 3, 20.0) > text_score(sparse, 1, 20.0));
    }

    #[test]
    fn prompt_focus_prefers_matching_transcript_windows() {
        let text = "The solar battery stores energy from sunlight.";
        let score = prompt_relevance_score(text, "solar battery");
        assert!(score > 20.0);
        assert_eq!(prompt_relevance_score(text, ""), 0.0);
        assert_eq!(prompt_relevance_score(text, "find the best clips"), 0.0);
    }

    #[test]
    fn local_feedback_ranker_learns_positive_and_negative_keywords() {
        let examples = parse_feedback_records(
            "one\tgood\tsolar battery storage\n             two\tgood\tsolar power design\n             three\tbad\tcelebrity gossip updates\n             four\tbad\tfootball gossip scores\n",
        );
        assert_eq!(examples.len(), 4);
        let favoured = feedback_relevance_score("solar battery design", &examples);
        let rejected = feedback_relevance_score("celebrity gossip", &examples);
        assert!(favoured > rejected);
        assert_eq!(feedback_relevance_score("solar battery", &examples[..3]), 0.0);
    }

    #[test]
    fn feedback_records_store_keywords_not_full_sentences() {
        let line = encode_feedback_record(
            "job-1-clip-02",
            true,
            "The surprising solar battery result!",
        );
        assert!(line.starts_with("job-1-clip-02\tgood\t"));
        assert!(!line.contains("surprising solar battery result"));
        let parsed = parse_feedback_records(&line);
        assert_eq!(parsed.len(), 1);
        assert!(parsed[0].terms.contains(&"battery".to_string()));
    }

    #[test]
    fn structured_ranker_rewards_a_temporal_hook_development_payoff_arc() {
        let strong = vec![
            Cue { start: 1.0, end: 4.0, text: "Why do most solar batteries fail?".to_string() },
            Cue { start: 11.0, end: 15.0, text: "But the real reason is heat, because the cells degrade under high temperatures.".to_string() },
            Cue { start: 24.0, end: 28.0, text: "The answer is insulation; this solution can improve battery life.".to_string() },
        ];
        let weak = vec![
            Cue { start: 1.0, end: 4.0, text: "Today we are discussing a topic.".to_string() },
            Cue { start: 11.0, end: 15.0, text: "We will continue with some more information.".to_string() },
            Cue { start: 24.0, end: 28.0, text: "That is what we wanted to talk about today.".to_string() },
        ];
        let strong_refs = strong.iter().collect::<Vec<_>>();
        let weak_refs = weak.iter().collect::<Vec<_>>();
        let frequencies = std::collections::HashMap::new();
        let strong_score = score_highlight_window(&strong_refs, 0.0, 30.0, &frequencies, 20);
        let weak_score = score_highlight_window(&weak_refs, 0.0, 30.0, &frequencies, 20);
        assert!(strong_score > weak_score, "strong={strong_score}, weak={weak_score}");
    }

    #[test]
    fn structured_ranker_recognizes_kiswahili_story_phases() {
        let cues = vec![
            Cue { start: 1.0, end: 4.0, text: "Kwa nini betri nyingi hushindwa?".to_string() },
            Cue { start: 11.0, end: 15.0, text: "Lakini sababu kuu ni joto, kwa sababu seli huharibika.".to_string() },
            Cue { start: 24.0, end: 28.0, text: "Suluhisho ni kuhifadhi betri vizuri; hatimaye maisha yake yanaongezeka.".to_string() },
        ];
        let refs = cues.iter().collect::<Vec<_>>();
        let score = score_highlight_window(&refs, 0.0, 30.0, &std::collections::HashMap::new(), 20);
        assert!(score > 15.0, "score={score}");
    }

    #[test]
    fn rejects_invalid_candidate_ranges() {
        let cues = parse_srt(SRT);
        assert!(find_candidates(&cues, 60.0, f64::NAN, 20.0).is_empty());
        assert!(find_candidates(&cues, 60.0, 20.0, 10.0).is_empty());
    }
}
