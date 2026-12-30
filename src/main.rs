use rustklap::{
    choose_non_overlapping, find_candidates_with_preferences, parse_feedback_records, parse_srt,
    slice_srt, Candidate, Cue,
};
use std::env;
use std::error::Error;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use serde::Deserialize;

mod media;
mod server;
#[cfg(feature = "native-diarization")]
mod native_diarization;

struct Options {
    input: PathBuf,
    output: PathBuf,
    transcript: Option<PathBuf>,
    whisper_model: Option<PathBuf>,
    language: String,
    count: usize,
    min_seconds: f64,
    max_seconds: f64,
    caption_style: String,
    focus_x: f64,
    quality: String,
    aspect_ratio: String,
    prompt: String,
    hook_title: String,
    feedback_file: Option<PathBuf>,
    keep_editable: bool,
    face_tracking: bool,
    scene_aware: bool,
    diarization: Option<PathBuf>,
    diarization_engine: Option<PathBuf>,
    diarization_auto: bool,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
struct SpeakerSegment {
    start: f64,
    end: f64,
    speaker: String,
}

#[derive(Deserialize)]
struct DiarizationDocument {
    segments: Vec<SpeakerSegment>,
}

#[derive(Clone, Copy)]
struct RenderSettings<'a> {
    caption_style: &'a str,
    focus_x: f64,
    quality: &'a str,
    aspect_ratio: &'a str,
    hook_title: &'a str,
    face_tracking: bool,
    speaker_segments: &'a [SpeakerSegment],
}

fn main() {
    if let Err(error) = run() {
        eprintln!("\nRustKlap error: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("diarize") {
        return run_diarize_command(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("serve") {
        return server::serve(&args[1..]);
    }
    if args.is_empty() || args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print_help();
        return Ok(());
    }
    if args[0] == "check" {
        return check_dependencies();
    }

    let options = parse_args(&args)?;
    check_binary("ffmpeg")?;
    check_binary("ffprobe")?;
    if !options.input.is_file() {
        return Err(format!("Input video does not exist: {}", options.input.display()).into());
    }

    // FFmpeg changes its working directory to the output folder to resolve SRT
    // paths. Canonical paths keep relative input/output arguments working.
    let input = options.input.canonicalize()?;
    let output = if options.output.is_absolute() {
        options.output.clone()
    } else {
        env::current_dir()?.join(&options.output)
    };
    fs::create_dir_all(&output)?;

    let duration = probe_duration(&input)?;
    println!("Video duration: {:.1}s", duration);
    if duration < options.min_seconds {
        return Err(format!(
            "Video is shorter than the requested minimum clip length ({:.0}s)",
            options.min_seconds
        )
        .into());
    }

    let transcript_path = match options.transcript {
        Some(path) => path,
        None => {
            let model = options
                .whisper_model
                .or_else(|| env::var_os("RUSTKLAP_WHISPER_MODEL").map(PathBuf::from))
                .or_else(default_whisper_model);
            let Some(model_path) = model else {
                return Err("No transcript or bundled speech model found. Re-extract the complete Windows release package, or provide --whisper-model / RUSTKLAP_WHISPER_MODEL.".into());
            };
            transcribe(&input, &output, &model_path, &options.language)?
        }
    };

    let transcript_text = fs::read_to_string(&transcript_path)?;
    let cues = parse_srt(&transcript_text);
    if cues.is_empty() {
        return Err(format!(
            "No valid subtitle cues were found in {}",
            transcript_path.display()
        )
        .into());
    }

    let feedback_text = options
        .feedback_file
        .as_deref()
        .map(fs::read_to_string)
        .transpose()?
        .unwrap_or_default();
    let feedback = parse_feedback_records(&feedback_text);
    let mut ranked = find_candidates_with_preferences(
        &cues,
        duration,
        options.min_seconds,
        options.max_seconds,
        &options.prompt,
        &feedback,
    );
    match detect_silence_ranges(&input, duration) {
        Ok(silences) if !silences.is_empty() => {
            ranked = apply_audio_activity_scores(ranked, &silences);
            println!("Audio activity analysis applied to highlight ranking.");
        }
        Ok(_) => println!("Audio activity analysis found no sustained silence."),
        Err(error) => eprintln!("Audio activity analysis unavailable ({error}); retaining transcript ranking."),
    }
    if options.scene_aware {
        match detect_scene_boundaries(&input) {
            Ok(boundaries) => {
                println!("Scene-aware scan detected {} potential scene boundaries.", boundaries.len());
                ranked = snap_candidates_to_scene_boundaries(
                    ranked,
                    &boundaries,
                    options.min_seconds,
                    options.max_seconds,
                    duration,
                );
            }
            Err(error) => {
                eprintln!("Scene-aware scan unavailable ({error}); keeping transcript-based clip timing.");
            }
        }
    }
    let engine = options.diarization_engine.clone().or_else(|| {
        if options.diarization_auto {
            None
        } else {
            env::var_os("RUSTKLAP_DIARIZATION_ENGINE").map(PathBuf::from)
        }
    });
    let speaker_segments = if let Some(path) = options.diarization.as_deref() {
        load_diarization(path, duration)?
    } else if options.diarization_auto {
        #[cfg(feature = "native-diarization")]
        {
            let generated = output.join("diarization.generated.json");
            let model_dir = default_diarization_model_dir().ok_or(
                "Bundled diarization models are missing. Re-extract the complete Windows release package.",
            )?;
            native_diarization::run(&input, &output.join("diarization-audio.wav"), &generated, &model_dir)?;
            load_diarization(&generated, duration)?
        }
        #[cfg(not(feature = "native-diarization"))]
        {
            return Err("--diarization-auto is unavailable in this build; use the native-diarization feature.".into());
        }
    } else if let Some(engine_path) = engine.as_deref() {
        let generated = output.join("diarization.generated.json");
        run_diarization_engine(engine_path, &input, &generated, &output)?;
        load_diarization(&generated, duration)?
    } else {
        Vec::new()
    };
    if !speaker_segments.is_empty() {
        let speakers = speaker_segments.iter().map(|segment| segment.speaker.as_str())
            .collect::<std::collections::HashSet<_>>().len();
        println!("Loaded {} diarization segments across {} speaker labels.", speaker_segments.len(), speakers);
    }

    ranked = apply_speaker_activity_scores(ranked, &speaker_segments);
    if !speaker_segments.is_empty() {
        println!("Speaker activity weighting applied to clip-window ranking.");
    }
    let selected = choose_non_overlapping(ranked, options.count);
    if selected.is_empty() {
        return Err("No clip candidates could be made from the transcript. Check the SRT timing and clip-length settings.".into());
    }

    println!(
        "Selected {} candidate clips. Rendering vertical 9:16 videos...",
        selected.len()
    );
    write_manifest(&output, &selected)?;
    let render_settings = RenderSettings {
        caption_style: &options.caption_style,
        focus_x: options.focus_x,
        quality: &options.quality,
        aspect_ratio: &options.aspect_ratio,
        hook_title: &options.hook_title,
        // Supplied/generated speaker labels are only useful when speaker-aware face matching is active.
        face_tracking: options.face_tracking || !speaker_segments.is_empty(),
        speaker_segments: &speaker_segments,
    };
    for (index, candidate) in selected.iter().enumerate() {
        render_clip(
            index + 1,
            candidate,
            &cues,
            &input,
            &output,
            render_settings,
            options.keep_editable,
        )?;
    }

    println!(
        "\nDone. Files saved in: {}",
        output.canonicalize()?.display()
    );
    println!("Review the clips before publishing. RustKlap ranks transcript windows with transparent heuristics; it does not judge factual accuracy or guarantee virality.");
    Ok(())
}

fn detect_scene_boundaries(input: &Path) -> Result<Vec<f64>, Box<dyn Error>> {
    // Sample at 2 fps before evaluating FFmpeg's scene score to limit the
    // extra decode workload. This is a boundary hint, not frame-perfect editing.
    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-nostats", "-loglevel", "info", "-threads", crate::media::FFMPEG_THREADS, "-filter_threads", crate::media::FFMPEG_FILTER_THREADS, "-i"])
        .arg(input)
        .args([
            "-an",
            "-vf",
            "fps=2,select='gt(scene,0.30)',showinfo",
            "-f",
            "null",
            "-",
        ])
        .output()?;
    if !output.status.success() {
        return Err(format!(
            "FFmpeg scene scan failed: {}",
            String::from_utf8_lossy(&output.stderr).chars().take(800).collect::<String>()
        )
        .into());
    }
    Ok(parse_scene_times(&String::from_utf8_lossy(&output.stderr)))
}

fn parse_scene_times(log: &str) -> Vec<f64> {
    let mut times = Vec::new();
    for line in log.lines() {
        for token in line.split_whitespace() {
            if let Some(value) = token.strip_prefix("pts_time:") {
                if let Ok(seconds) = value.parse::<f64>() {
                    if seconds.is_finite() && seconds >= 0.0 {
                        times.push(seconds);
                    }
                }
            }
        }
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    times.dedup_by(|a, b| (*a - *b).abs() < 0.1);
    times
}

/// Return silence intervals from FFmpeg's low-cost audio energy scan.
/// This measures activity only; it does not identify speech, emotion, or speaker identity.
fn detect_silence_ranges(input: &Path, media_duration: f64) -> Result<Vec<(f64, f64)>, Box<dyn Error>> {
    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-nostats", "-loglevel", "info", "-threads", crate::media::FFMPEG_THREADS, "-filter_threads", crate::media::FFMPEG_FILTER_THREADS, "-i"])
        .arg(input)
        .args(["-vn", "-af", "silencedetect=noise=-42dB:d=0.35", "-f", "null", "-"])
        .output()?;
    if !output.status.success() {
        return Err(format!(
            "FFmpeg audio scan failed: {}",
            String::from_utf8_lossy(&output.stderr).chars().take(500).collect::<String>()
        ).into());
    }
    Ok(parse_silence_ranges(&String::from_utf8_lossy(&output.stderr), media_duration))
}

fn parse_silence_ranges(log: &str, media_duration: f64) -> Vec<(f64, f64)> {
    let mut ranges = Vec::new();
    let mut open_start = None;
    for line in log.lines() {
        if let Some(value) = line.split("silence_start:").nth(1) {
            let token = value.split_whitespace().next().unwrap_or("");
            if let Ok(start) = token.parse::<f64>() {
                if start.is_finite() && start >= 0.0 {
                    open_start = Some(start);
                }
            }
        }
        if let Some(value) = line.split("silence_end:").nth(1) {
            let token = value.split_whitespace().next().unwrap_or("");
            if let (Some(start), Ok(end)) = (open_start.take(), token.parse::<f64>()) {
                if end.is_finite() && end > start {
                    ranges.push((start, end.min(media_duration)));
                }
            }
        }
    }
    if let Some(start) = open_start {
        if media_duration.is_finite() && media_duration > start {
            ranges.push((start, media_duration));
        }
    }
    ranges.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    ranges
}

fn audio_activity_ratio(start: f64, end: f64, silences: &[(f64, f64)]) -> f64 {
    let duration = end - start;
    if !duration.is_finite() || duration <= 0.0 {
        return 0.0;
    }
    let silent_seconds = silences.iter().map(|(silence_start, silence_end)| {
        (silence_end.min(end) - silence_start.max(start)).max(0.0)
    }).sum::<f64>().min(duration);
    (1.0 - silent_seconds / duration).clamp(0.0, 1.0)
}

fn apply_audio_activity_scores(
    mut candidates: Vec<Candidate>,
    silences: &[(f64, f64)],
) -> Vec<Candidate> {
    for candidate in &mut candidates {
        let activity = audio_activity_ratio(candidate.start, candidate.end, silences);
        candidate.score += ((activity - 0.55) * 6.0).clamp(-3.0, 3.0);
    }
    candidates.sort_by(|a, b| {
        b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal)
    });
    candidates
}

fn speaker_activity_ratio(
    start: f64,
    end: f64,
    segments: &[SpeakerSegment],
) -> f64 {
    let duration = end - start;
    if !duration.is_finite() || duration <= 0.0 {
        return 0.0;
    }

    let mut by_speaker: std::collections::HashMap<&str, Vec<(f64, f64)>> =
        std::collections::HashMap::new();
    for segment in segments {
        let clipped_start = segment.start.max(start);
        let clipped_end = segment.end.min(end);
        if clipped_end > clipped_start {
            by_speaker
                .entry(segment.speaker.as_str())
                .or_default()
                .push((clipped_start, clipped_end));
        }
    }

    let max_covered = by_speaker
        .values_mut()
        .map(|intervals| {
            intervals.sort_by(|left, right| {
                left.0.partial_cmp(&right.0).unwrap_or(std::cmp::Ordering::Equal)
            });
            let mut covered = 0.0;
            let mut current: Option<(f64, f64)> = None;
            for &(left, right) in intervals.iter() {
                match current {
                    Some((range_start, range_end)) if left <= range_end => {
                        current = Some((range_start, range_end.max(right)));
                    }
                    Some((range_start, range_end)) => {
                        covered += range_end - range_start;
                        current = Some((left, right));
                    }
                    None => current = Some((left, right)),
                }
            }
            if let Some((range_start, range_end)) = current {
                covered += range_end - range_start;
            }
            covered
        })
        .fold(0.0f64, f64::max);

    (max_covered / duration).clamp(0.0, 1.0)
}

fn apply_speaker_activity_scores(
    mut candidates: Vec<Candidate>,
    segments: &[SpeakerSegment],
) -> Vec<Candidate> {
    if segments.is_empty() {
        return candidates;
    }
    for candidate in &mut candidates {
        let activity = speaker_activity_ratio(candidate.start, candidate.end, segments);
        // In speaker-aware mode, prefer windows with real annotated turns for
        // at least one speaker instead of ranking solely by transcript text.
        candidate.score += ((activity - 0.25) * 8.0).clamp(-2.0, 4.0);
    }
    candidates.sort_by(|left, right| {
        right.score.partial_cmp(&left.score).unwrap_or(std::cmp::Ordering::Equal)
    });
    candidates
}

fn snap_candidates_to_scene_boundaries(
    mut candidates: Vec<Candidate>,
    boundaries: &[f64],
    min_seconds: f64,
    max_seconds: f64,
    media_duration: f64,
) -> Vec<Candidate> {
    if boundaries.is_empty() {
        return candidates;
    }

    for candidate in &mut candidates {
        let original_start = candidate.start;
        let original_end = candidate.end;
        let nearest = |time: f64| {
            boundaries
                .iter()
                .copied()
                .filter(|boundary| (*boundary - time).abs() <= 1.0)
                .min_by(|a, b| {
                    (*a - time)
                        .abs()
                        .partial_cmp(&(*b - time).abs())
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        };
        let snapped_start = nearest(original_start).unwrap_or(original_start);
        let snapped_end = nearest(original_end).unwrap_or(original_end);
        let snapped_duration = snapped_end - snapped_start;
        if snapped_start >= 0.0
            && snapped_end <= media_duration
            && snapped_duration >= min_seconds
            && snapped_duration <= max_seconds
            && snapped_end > snapped_start
        {
            let moved_edges = usize::from((snapped_start - original_start).abs() > 0.01)
                + usize::from((snapped_end - original_end).abs() > 0.01);
            candidate.start = snapped_start;
            candidate.end = snapped_end;
            candidate.score += moved_edges as f64 * 0.25;
        }
    }

    candidates.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    candidates
}

fn parse_diarization_json(input: &str, media_duration: f64) -> Result<Vec<SpeakerSegment>, Box<dyn Error>> {
    if !media_duration.is_finite() || media_duration <= 0.0 {
        return Err("Diarization validation requires a valid media duration.".into());
    }
    let document: DiarizationDocument = serde_json::from_str(input)
        .map_err(|error| format!("Invalid diarization JSON: {error}"))?;
    if document.segments.is_empty() {
        return Err("Diarization JSON must contain at least one speaker segment.".into());
    }

    // External diarizers and corpus annotations can include turns that end
    // beyond the available video interval. Preserve the overlapping portion
    // and discard turns that begin after the video ends. Malformed intervals
    // and labels remain hard errors.
    let mut normalized = Vec::with_capacity(document.segments.len());
    for (index, mut segment) in document.segments.into_iter().enumerate() {
        if !segment.start.is_finite()
            || !segment.end.is_finite()
            || segment.start < 0.0
            || segment.end <= segment.start
        {
            return Err(format!("Diarization segment {} has invalid timestamps.", index + 1).into());
        }
        let label = segment.speaker.trim();
        if label.is_empty() || label.len() > 64 || label.chars().any(char::is_control) {
            return Err(format!("Diarization segment {} has an invalid speaker label.", index + 1).into());
        }

        if segment.start >= media_duration {
            continue;
        }
        if segment.end > media_duration {
            segment.end = media_duration;
        }
        if segment.end > segment.start {
            normalized.push(segment);
        }
    }

    if normalized.is_empty() {
        return Err("Diarization JSON contains no speaker segments overlapping the media duration.".into());
    }
    normalized.sort_by(|left, right| {
        left.start.partial_cmp(&right.start).unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(normalized)
}
fn load_diarization(path: &Path, media_duration: f64) -> Result<Vec<SpeakerSegment>, Box<dyn Error>> {
    let input = fs::read_to_string(path)?;
    parse_diarization_json(&input, media_duration)
}

/// Optional user-installed adapter; no ML runtime or model weights are linked into RustKlap.
/// Contract: ENGINE --input VIDEO --output JSON --format rustklap-json
fn run_diarization_engine(engine: &Path, input: &Path, output_json: &Path, log_dir: &Path) -> Result<(), Box<dyn Error>> {
    if !engine.is_file() { return Err(format!("Diarization engine executable was not found: {}", engine.display()).into()); }
    let timeout_seconds = env::var("RUSTKLAP_DIARIZATION_TIMEOUT_SECONDS").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(1800).clamp(30, 7200);
    let log_path = log_dir.join("diarization-engine.log");
    let log = File::create(&log_path)?;
    let mut child = Command::new(engine).arg("--input").arg(input).arg("--output").arg(output_json).arg("--format").arg("rustklap-json").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::from(log)).spawn()?;
    let started = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() { return Err(format!("Diarization engine exited with {status}; see {}", log_path.display()).into()); }
            if !output_json.is_file() || fs::metadata(output_json)?.len() == 0 { return Err(format!("Diarization engine produced no JSON output; see {}", log_path.display()).into()); }
            return Ok(());
        }
        if started.elapsed() >= std::time::Duration::from_secs(timeout_seconds) { let _ = child.kill(); let _ = child.wait(); return Err(format!("Diarization engine exceeded {timeout_seconds}s timeout; see {}", log_path.display()).into()); }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}
#[cfg(feature = "native-diarization")]
fn run_diarize_command(args: &[String]) -> Result<(), Box<dyn Error>> {
    let input = args.first().ok_or("Usage: rustklap diarize INPUT_AUDIO [--out OUTPUT.json]")?;
    let mut output = PathBuf::from("diarization.generated.json");
    let mut index = 1;
    while index < args.len() {
        if args[index] != "--out" {
            return Err(format!("Unknown diarize option: {}", args[index]).into());
        }
        let value = args.get(index + 1).ok_or("--out requires a path")?;
        output = PathBuf::from(value);
        index += 2;
    }
    if !Path::new(input).is_file() {
        return Err(format!("Input audio does not exist: {input}").into());
    }
    if let Some(parent) = output.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let model_dir = default_diarization_model_dir()
        .ok_or("Bundled diarization models were not found. Set RUSTKLAP_DIARIZATION_MODEL_DIR.")?;
    let temporary_wav = output.with_extension("audio.wav");
    native_diarization::run(Path::new(input), &temporary_wav, &output, &model_dir)?;
    let document: DiarizationDocument = serde_json::from_slice(&fs::read(&output)?)?;
    let speaker_count = document.segments.iter()
        .map(|segment| segment.speaker.as_str())
        .collect::<std::collections::HashSet<_>>()
        .len();
    println!(
        "Diarization complete: {} segments, {} speakers. Output: {}",
        document.segments.len(),
        speaker_count,
        output.display()
    );
    Ok(())
}

#[cfg(not(feature = "native-diarization"))]
fn run_diarize_command(_args: &[String]) -> Result<(), Box<dyn Error>> {
    Err("The diarize subcommand requires a build with --features native-diarization.".into())
}

fn speaker_at_time(segments: &[SpeakerSegment], timestamp: f64) -> Option<&str> {
    let mut active = segments.iter()
        .filter(|segment| segment.start <= timestamp && timestamp < segment.end)
        .map(|segment| segment.speaker.as_str());
    let first = active.next()?;
    if active.any(|speaker| speaker != first) {
        return None;
    }
    Some(first)
}

const CAMERA_QUADRANTS: [&str; 4] = ["top-left", "top-right", "bottom-left", "bottom-right"];

fn camera_quadrant(center_x: f64, center_y: f64) -> &'static str {
    match (center_x < 0.5, center_y < 0.5) {
        (true, true) => "top-left",
        (false, true) => "top-right",
        (true, false) => "bottom-left",
        (false, false) => "bottom-right",
    }
}

const MIN_MOUTH_MOTION: f64 = 2.8;
const MIN_ACTIVE_MOTION_RATE_ADVANTAGE: f64 = 0.05;
const MOUTH_DARK_PIXEL_THRESHOLD: u8 = 70;
const MIN_MOUTH_DARK_CHANGE: f64 = 0.015;
const MIN_APERTURE_RATE_ADVANTAGE: f64 = 0.10;

#[derive(Clone, Copy, Default)]
struct SpeakerQuadrantEvidence {
    active_motion_sum: f64,
    active_motion_hits: usize,
    active_frames: usize,
    inactive_motion_sum: f64,
    inactive_motion_hits: usize,
    inactive_frames: usize,
    active_aperture_hits: usize,
    active_aperture_frames: usize,
    inactive_aperture_hits: usize,
    inactive_aperture_frames: usize,
}

fn speaker_quadrant_activity_score(evidence: &SpeakerQuadrantEvidence) -> Option<f64> {
    if evidence.active_frames < 3 || evidence.inactive_frames < 3 {
        return None;
    }
    let active_rate = evidence.active_motion_hits as f64 / evidence.active_frames as f64;
    let inactive_rate = evidence.inactive_motion_hits as f64 / evidence.inactive_frames as f64;
    let score = active_rate - inactive_rate;
    score.is_finite().then_some(score)
}

fn speaker_quadrant_aperture_score(evidence: &SpeakerQuadrantEvidence) -> Option<f64> {
    if evidence.active_aperture_frames < 3 || evidence.inactive_aperture_frames < 3 {
        return None;
    }
    let active_rate = evidence.active_aperture_hits as f64 / evidence.active_aperture_frames as f64;
    let inactive_rate = evidence.inactive_aperture_hits as f64 / evidence.inactive_aperture_frames as f64;
    let score = active_rate - inactive_rate;
    score.is_finite().then_some(score)
}

fn speaker_quadrant_candidate_scores(
    quadrants: &std::collections::HashMap<&'static str, SpeakerQuadrantEvidence>,
) -> ([f64; 4], f64, bool) {
    let mut lip = [f64::NEG_INFINITY; 4];
    let mut aperture = [f64::NEG_INFINITY; 4];
    for (i, quadrant) in CAMERA_QUADRANTS.iter().enumerate() {
        if let Some(stats) = quadrants.get(quadrant) {
            lip[i] = speaker_quadrant_activity_score(stats).unwrap_or(f64::NEG_INFINITY);
            aperture[i] = speaker_quadrant_aperture_score(stats).unwrap_or(f64::NEG_INFINITY);
        }
    }
    if lip.iter().any(|score| *score > MIN_ACTIVE_MOTION_RATE_ADVANTAGE) {
        (lip, MIN_ACTIVE_MOTION_RATE_ADVANTAGE, false)
    } else {
        (aperture, MIN_APERTURE_RATE_ADVANTAGE, true)
    }
}

// Infer all speaker-to-camera assignments together. A greedy lock can let an
// early noisy face-motion sample claim a quadrant and permanently block the
// participant whose camera actually occupies it. Global one-to-one matching
// uses the full clip's active-versus-inactive mouth-motion evidence instead.
fn assign_speaker_camera_quadrants(
    evidence: &std::collections::HashMap<
        String,
        std::collections::HashMap<&'static str, SpeakerQuadrantEvidence>,
    >,
) -> std::collections::HashMap<String, &'static str> {
    let mut speakers = evidence
        .iter()
        .filter(|(_, quadrants)| {
            quadrants.values().any(|stats| {
                stats.active_frames >= 3 || stats.active_aperture_frames >= 3
            })
        })
        .map(|(speaker, _)| speaker.clone())
        .collect::<Vec<_>>();
    speakers.sort_by(|left, right| {
        let active_count = |speaker: &str| {
            evidence
                .get(speaker)
                .map(|quadrants| {
                    quadrants
                        .values()
                        .map(|stats| stats.active_frames)
                        .max()
                        .unwrap_or(0)
                })
                .unwrap_or(0)
        };
        active_count(right).cmp(&active_count(left)).then_with(|| left.cmp(right))
    });
    speakers.truncate(CAMERA_QUADRANTS.len());
    speakers.sort();

    let mut scores = vec![[f64::NEG_INFINITY; 4]; speakers.len()];
    let mut minimum_scores = vec![MIN_ACTIVE_MOTION_RATE_ADVANTAGE; speakers.len()];
    for (speaker_index, speaker) in speakers.iter().enumerate() {
        if let Some(quadrants) = evidence.get(speaker) {
            let (values, threshold, _) = speaker_quadrant_candidate_scores(quadrants);
            scores[speaker_index] = values;
            minimum_scores[speaker_index] = threshold;
        }
    }

    fn search(
        scores: &[[f64; 4]],
        minimum_scores: &[f64],
        speaker_index: usize,
        used: u8,
        total: f64,
        current: &mut Vec<Option<usize>>,
        best: &mut Option<(f64, Vec<Option<usize>>)>,
    ) {
        if speaker_index == scores.len() {
            if best.as_ref().is_none_or(|(best_score, _)| total > *best_score) {
                *best = Some((total, current.clone()));
            }
            return;
        }

        // Only a positive, sufficiently separated motion signal is allowed to
        // claim a camera. Weak speakers remain unassigned instead of stealing
        // a quadrant from another participant through a forced permutation.
        for quadrant_index in 0..4 {
            let bit = 1_u8 << quadrant_index;
            let score = scores[speaker_index][quadrant_index];
            if used & bit != 0 || !score.is_finite() || score <= minimum_scores[speaker_index] {
                continue;
            }
            current.push(Some(quadrant_index));
            search(scores, minimum_scores, speaker_index + 1, used | bit, total + score, current, best);
            current.pop();
        }

        // Explicitly consider "no confident camera assignment" for this label.
        current.push(None);
        search(scores, minimum_scores, speaker_index + 1, used, total, current, best);
        current.pop();
    }

    let mut best = None;
    search(&scores, &minimum_scores, 0, 0, 0.0, &mut Vec::new(), &mut best);
    let Some((_, assignment)) = best else {
        return std::collections::HashMap::new();
    };

    speakers
        .into_iter()
        .zip(assignment)
        .filter_map(|(speaker, quadrant_index)| {
            quadrant_index.map(|index| (speaker, CAMERA_QUADRANTS[index]))
        })
        .collect()
}

fn accumulate_speaker_quadrant_evidence(
    evidence: &mut std::collections::HashMap<
        String,
        std::collections::HashMap<&'static str, SpeakerQuadrantEvidence>,
    >,
    speakers: &[String],
    active_speaker: Option<&str>,
    reference_inactive: bool,
    quadrant_motion: [Option<f64>; 4],
) {
    // A missing unique speaker with active overlapping annotations is
    // ambiguous, not negative evidence. A genuinely unlabeled interval is a
    // valid inactive reference for every speaker in this clip.
    if active_speaker.is_none() && !reference_inactive {
        return;
    }
    for speaker in speakers {
        let per_quadrant = evidence.entry(speaker.clone()).or_default();
        for (index, quadrant) in CAMERA_QUADRANTS.iter().enumerate() {
            // Missing face detections and invalid comparisons are unknown.
            let Some(motion) = quadrant_motion[index] else {
                continue;
            };
            let stats = per_quadrant.entry(quadrant).or_default();
            if active_speaker == Some(speaker.as_str()) {
                stats.active_motion_sum += motion;
                stats.active_frames += 1;
                if motion >= MIN_MOUTH_MOTION {
                    stats.active_motion_hits += 1;
                }
            } else {
                stats.inactive_motion_sum += motion;
                stats.inactive_frames += 1;
                if motion >= MIN_MOUTH_MOTION {
                    stats.inactive_motion_hits += 1;
                }
            }
        }
    }
}

fn accumulate_speaker_quadrant_aperture_evidence(
    evidence: &mut std::collections::HashMap<
        String,
        std::collections::HashMap<&'static str, SpeakerQuadrantEvidence>,
    >,
    speakers: &[String],
    active_speaker: Option<&str>,
    reference_inactive: bool,
    changes: [Option<f64>; 4],
) {
    if active_speaker.is_none() && !reference_inactive { return; }
    for speaker in speakers {
        let per_quadrant = evidence.entry(speaker.clone()).or_default();
        for (index, quadrant) in CAMERA_QUADRANTS.iter().enumerate() {
            let Some(change) = changes[index] else { continue; };
            let stats = per_quadrant.entry(quadrant).or_default();
            if active_speaker == Some(speaker.as_str()) {
                stats.active_aperture_frames += 1;
                if change >= MIN_MOUTH_DARK_CHANGE { stats.active_aperture_hits += 1; }
            } else {
                stats.inactive_aperture_frames += 1;
                if change >= MIN_MOUTH_DARK_CHANGE { stats.inactive_aperture_hits += 1; }
            }
        }
    }
}

fn parse_args(args: &[String]) -> Result<Options, Box<dyn Error>> {
    let input = args.first().ok_or("Missing input video path")?;
    if input.starts_with('-') {
        return Err("The first argument must be the input video path.".into());
    }

    let mut options = Options {
        input: PathBuf::from(input),
        output: PathBuf::from("rustklap-output"),
        transcript: None,
        whisper_model: None,
        language: "en".to_string(),
        count: 5,
        min_seconds: 25.0,
        max_seconds: 55.0,
        caption_style: "classic".to_string(),
        focus_x: 50.0,
        quality: "light".to_string(),
        aspect_ratio: "9:16".to_string(),
        prompt: String::new(),
        hook_title: String::new(),
        feedback_file: None,
        keep_editable: false,
        face_tracking: false,
        scene_aware: false,
        diarization: None,
        diarization_engine: None,
        diarization_auto: false,
    };

    let mut index = 1;
    while index < args.len() {
        let flag = &args[index];
        if flag == "--editable" {
            options.keep_editable = true;
            index += 1;
            continue;
        }
        if flag == "--face-tracking" || flag == "--speaker-aware" {
            options.face_tracking = true;
            index += 1;
            continue;
        }
        if flag == "--scene-aware" {
            options.scene_aware = true;
            index += 1;
            continue;
        }
        if flag == "--diarization-auto" {
            options.diarization_auto = true;
            index += 1;
            continue;
        }
        let value = args
            .get(index + 1)
            .ok_or_else(|| format!("Missing value after {flag}"))?;
        match flag.as_str() {
            "--out" => options.output = PathBuf::from(value),
            "--transcript" => options.transcript = Some(PathBuf::from(value)),
            "--whisper-model" => options.whisper_model = Some(PathBuf::from(value)),
            "--language" => options.language = value.to_ascii_lowercase(),
            "--count" => options.count = value.parse()?,
            "--min-seconds" => options.min_seconds = value.parse()?,
            "--max-seconds" => options.max_seconds = value.parse()?,
            "--caption-style" => options.caption_style = value.to_ascii_lowercase(),
            "--focus-x" => options.focus_x = value.parse()?,
            "--quality" => options.quality = value.to_ascii_lowercase(),
            "--aspect-ratio" => options.aspect_ratio = value.to_string(),
            "--prompt" => options.prompt = value.to_string(),
            "--hook-title" => options.hook_title = value.split_whitespace().collect::<Vec<_>>().join(" "),
            "--feedback-file" => options.feedback_file = Some(PathBuf::from(value)),
            "--diarization" => options.diarization = Some(PathBuf::from(value)),
            "--diarization-engine" => options.diarization_engine = Some(PathBuf::from(value)),
            _ => return Err(format!("Unknown option: {flag}").into()),
        }
        index += 2;
    }

    let diarization_modes = usize::from(options.diarization.is_some())
        + usize::from(options.diarization_engine.is_some())
        + usize::from(options.diarization_auto);
    if diarization_modes > 1 {
        return Err("Use only one of --diarization, --diarization-engine, or --diarization-auto.".into());
    }
    if options.count == 0 || options.count > 30 {
        return Err("--count must be between 1 and 30".into());
    }
    if !options.min_seconds.is_finite()
        || !options.max_seconds.is_finite()
        || options.min_seconds < 5.0
        || options.max_seconds < options.min_seconds
        || options.max_seconds > 180.0
    {
        return Err("Use --min-seconds >= 5 and --max-seconds between min-seconds and 180".into());
    }
    if !matches!(options.caption_style.as_str(), "classic" | "punchy" | "clean" | "pop" | "typewriter") {
        return Err("--caption-style must be classic, punchy, or clean".into());
    }
    if !options.focus_x.is_finite() || !(0.0..=100.0).contains(&options.focus_x) {
        return Err("--focus-x must be between 0 and 100".into());
    }
    if !matches!(options.quality.as_str(), "light" | "standard") {
        return Err("--quality must be light (720p) or standard (1080p)".into());
    }
    if !matches!(options.aspect_ratio.as_str(), "9:16" | "1:1" | "4:5" | "16:9") {
        return Err("--aspect-ratio must be 9:16, 1:1, 4:5 or 16:9".into());
    }
    if !matches!(options.language.as_str(), "en" | "sw") {
        return Err("--language must be en (English) or sw (Kiswahili)".into());
    }
    if options.hook_title.chars().count() > 100 {
        return Err("--hook-title must be 100 characters or fewer".into());
    }
    if options.prompt.chars().count() > 200 {
        return Err("--prompt must be 200 characters or fewer".into());
    }
    Ok(options)
}

fn check_binary(binary: &str) -> Result<(), Box<dyn Error>> {
    let result = Command::new(binary)
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match result {
        Ok(status) if status.success() => Ok(()),
        _ => Err(format!(
            "'{binary}' was not found or could not run. Install FFmpeg and make sure {binary}.exe is on PATH."
        )
        .into()),
    }
}

fn packaged_whisper_cli_for(executable: &Path, executable_name: &str) -> Option<PathBuf> {
    let candidate = executable.parent()?.join("speech-runtime").join(executable_name);
    candidate.is_file().then_some(candidate)
}

fn packaged_whisper_model_for(executable: &Path) -> Option<PathBuf> {
    let candidate = executable.parent()?.join("models").join("ggml-tiny.bin");
    candidate.is_file().then_some(candidate)
}

fn bundled_whisper_cli() -> PathBuf {
    let executable_name = if cfg!(windows) { "whisper-cli.exe" } else { "whisper-cli" };
    env::current_exe()
        .ok()
        .and_then(|path| packaged_whisper_cli_for(&path, executable_name))
        .unwrap_or_else(|| PathBuf::from("whisper-cli"))
}

#[cfg(feature = "native-diarization")]
fn packaged_diarization_model_dir_for(executable: &Path) -> Option<PathBuf> {
    let directory = executable.parent()?.join("models").join("diarization");
    let segmentation = directory.join("model.int8.onnx");
    let embedding = directory.join("3dspeaker_speech_eres2net_base_sv_zh-cn_3dspeaker_16k.onnx");
    (segmentation.is_file() && embedding.is_file()).then_some(directory)
}

#[cfg(feature = "native-diarization")]
fn default_diarization_model_dir() -> Option<PathBuf> {
    if let Some(directory) = env::var_os("RUSTKLAP_DIARIZATION_MODEL_DIR").map(PathBuf::from) {
        return Some(directory);
    }
    let executable = env::current_exe().ok()?;
    packaged_diarization_model_dir_for(&executable).or_else(|| {
        let directory = PathBuf::from("models").join("diarization");
        let segmentation = directory.join("model.int8.onnx");
        let embedding = directory.join("3dspeaker_speech_eres2net_base_sv_zh-cn_3dspeaker_16k.onnx");
        (segmentation.is_file() && embedding.is_file()).then_some(directory)
    })
}

fn default_whisper_model() -> Option<PathBuf> {
    let executable = env::current_exe().ok()?;
    packaged_whisper_model_for(&executable)
}

fn check_dependencies() -> Result<(), Box<dyn Error>> {
    for binary in ["ffmpeg", "ffprobe"] {
        match Command::new(binary).arg("-version").output() {
            Ok(output) if output.status.success() => println!("[OK] {binary}"),
            _ => println!("[MISSING] {binary} — install FFmpeg and add it to PATH"),
        }
    }
    let whisper_cli = bundled_whisper_cli();
    match Command::new(&whisper_cli)
        .arg("--help")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        Ok(_) => println!("[OK] whisper-cli (optional; requires a compatible model file)"),
        Err(_) => {
            println!("[OPTIONAL] {} not found; use an existing SRT transcript instead", whisper_cli.display())
        }
    }
    Ok(())
}

fn probe_duration(input: &Path) -> Result<f64, Box<dyn Error>> {
    let output = Command::new("ffprobe")
        .args([
            OsStr::new("-v"),
            OsStr::new("error"),
            OsStr::new("-show_entries"),
            OsStr::new("format=duration"),
            OsStr::new("-of"),
            OsStr::new("default=noprint_wrappers=1:nokey=1"),
        ])
        .arg(input)
        .output()?;

    if !output.status.success() {
        return Err(format!(
            "ffprobe failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }

    let value = String::from_utf8(output.stdout)?.trim().parse::<f64>()?;
    if !value.is_finite() || value <= 0.0 {
        return Err("ffprobe returned an invalid duration".into());
    }
    Ok(value)
}

fn transcribe(input: &Path, output: &Path, model: &Path, language: &str) -> Result<PathBuf, Box<dyn Error>> {
    if !model.is_file() {
        return Err(format!("Whisper model file does not exist: {}", model.display()).into());
    }
    let whisper_cli = bundled_whisper_cli();
    let runtime_check = Command::new(&whisper_cli)
        .arg("--help")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if !matches!(runtime_check, Ok(status) if status.success()) {
        return Err(format!("Whisper runtime was not found or could not run at {} or on PATH.", whisper_cli.display()).into());
    }

    let wav_path = output.join("rustklap-audio-16k.wav");
    let audio = Command::new("ffmpeg")
        .args(["-y", "-threads", crate::media::FFMPEG_THREADS, "-i"])
        .arg(input)
        .args(["-vn", "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le"])
        .arg(&wav_path)
        .output()?;
    if !audio.status.success() {
        return Err(format!(
            "Audio extraction failed: {}",
            String::from_utf8_lossy(&audio.stderr)
        )
        .into());
    }

    let base = output.join("rustklap-transcript");
    let result = Command::new(&whisper_cli)
        .arg("-t")
        .arg("1")
        .arg("-m")
        .arg(model)
        .arg("-l")
        .arg(language)
        .arg("-f")
        .arg(&wav_path)
        .arg("-osrt")
        .arg("-of")
        .arg(&base)
        .output()?;
    if !result.status.success() {
        return Err(format!(
            "Whisper transcription failed: {}",
            String::from_utf8_lossy(&result.stderr)
        )
        .into());
    }

    let srt = output.join("rustklap-transcript.srt");
    if !srt.is_file() {
        return Err("whisper-cli completed but did not create the expected SRT file. Check the whisper.cpp version and CLI options.".into());
    }
    Ok(srt)
}

fn crop_x_for_center(normalized_center: f64) -> String {
    format!(
        "max(0,min(iw-ow,iw*{:.5}-ow/2))",
        normalized_center.clamp(0.0, 1.0)
    )
}

fn build_crop_x_expression(samples: &[(f64, f64)]) -> String {
    // FFmpeg parses crop coordinates as a nested expression. Sampling the
    // mouth at 4 fps improves speaker evidence, but every sample must not be
    // emitted as a nested condition because that can exceed parser limits.
    const MAX_CROP_EXPRESSION_POINTS: usize = 48;
    let reduced = if samples.len() > MAX_CROP_EXPRESSION_POINTS {
        let last = samples.len() - 1;
        (0..MAX_CROP_EXPRESSION_POINTS)
            .map(|index| samples[index * last / (MAX_CROP_EXPRESSION_POINTS - 1)])
            .collect::<Vec<_>>()
    } else {
        samples.to_vec()
    };

    let Some((_, last_center)) = reduced.last() else {
        return "(iw-ow)/2".to_string();
    };
    let mut expression = crop_x_for_center(*last_center);
    for index in (0..reduced.len().saturating_sub(1)).rev() {
        let (start_time, start_center) = reduced[index];
        let (end_time, end_center) = reduced[index + 1];
        let duration = end_time - start_time;
        if !duration.is_finite() || duration <= 0.0 {
            continue;
        }
        let start_x = crop_x_for_center(start_center);
        let end_x = crop_x_for_center(end_center);
        let interpolation = format!(
            "({start_x}+({end_x}-{start_x})*(t-{start_time:.3})/{duration:.3})"
        );
        expression = format!("if(lt(t,{end_time:.3}),{interpolation},{expression})");
    }
    expression
}

#[cfg(feature = "face-tracking")]
fn face_region_signature(
    frame: &rsface::image::GrayImage,
    face: &rsface::face::Detection,
    x_range: (f64, f64),
    y_range: (f64, f64),
    grid: (usize, usize),
) -> Vec<u8> {
    let (x_start, x_end) = x_range;
    let (y_start, y_end) = y_range;
    let (columns, rows) = grid;
    let x_left = face.x as f64 + face.w as f64 * x_start;
    let x_right = face.x as f64 + face.w as f64 * x_end;
    let y_top = face.y as f64 + face.h as f64 * y_start;
    let y_bottom = face.y as f64 + face.h as f64 * y_end;
    let mut samples = Vec::with_capacity(columns * rows);
    for row in 0..rows {
        for column in 0..columns {
            let x = (x_left + (column as f64 + 0.5) / columns as f64 * (x_right - x_left))
                .round() as usize;
            let y = (y_top + (row as f64 + 0.5) / rows as f64 * (y_bottom - y_top))
                .round() as usize;
            if x < frame.width() && y < frame.height() {
                samples.push(frame[(x, y)]);
            } else {
                samples.push(0);
            }
        }
    }
    samples
}

#[cfg(feature = "face-tracking")]
fn face_region_dark_fraction(
    frame: &rsface::image::GrayImage,
    face: &rsface::face::Detection,
) -> f64 {
    let x0 = (face.x as f64 + face.w as f64 * 0.26).floor().max(0.0) as usize;
    let x1 = (face.x as f64 + face.w as f64 * 0.74).ceil().min(frame.width() as f64) as usize;
    let y0 = (face.y as f64 + face.h as f64 * 0.64).floor().max(0.0) as usize;
    let y1 = (face.y as f64 + face.h as f64 * 0.90).ceil().min(frame.height() as f64) as usize;
    if x1 <= x0 || y1 <= y0 { return 0.0; }
    let mut dark = 0usize;
    let mut total = 0usize;
    for y in y0..y1 {
        for x in x0..x1 {
            total += 1;
            if frame[(x, y)] < MOUTH_DARK_PIXEL_THRESHOLD { dark += 1; }
        }
    }
    if total == 0 { 0.0 } else { dark as f64 / total as f64 }
}

#[cfg(feature = "face-tracking")]
fn average_pixel_difference(previous: &[u8], current: &[u8]) -> f64 {
    if previous.is_empty() || previous.len() != current.len() {
        return 0.0;
    }
    previous
        .iter()
        .zip(current)
        .map(|(left, right)| (*left as f64 - *right as f64).abs())
        .sum::<f64>()
        / previous.len() as f64
}

#[cfg(feature = "face-tracking")]
fn lip_motion_score(
    previous_mouth: &[u8],
    current_mouth: &[u8],
    previous_control: &[u8],
    current_control: &[u8],
) -> f64 {
    // Subtract upper-face/background movement to reduce false positives
    // caused by head turns, lighting shifts, and camera movement.
    let mouth_delta = average_pixel_difference(previous_mouth, current_mouth);
    let control_delta = average_pixel_difference(previous_control, current_control);
    (mouth_delta - control_delta).max(0.0)
}

#[cfg(feature = "face-tracking")]
#[derive(Clone)]
struct TimedFaceRegions {
    timestamp: f64,
    mouth: Vec<u8>,
    control: Vec<u8>,
    mouth_dark_fraction: f64,
}

#[cfg(feature = "face-tracking")]
#[derive(Clone)]
struct FrameFace {
    id: u32,
    center: f64,
    center_y: f64,
    quadrant: &'static str,
    area: f64,
    mouth: Vec<u8>,
    control: Vec<u8>,
}

#[cfg(feature = "face-tracking")]
fn select_fallback_quadrant_face<'a>(
    faces: &'a [FrameFace],
    quadrant: &'static str,
) -> Option<&'a FrameFace> {
    faces
        .iter()
        .filter(|face| face.quadrant == quadrant)
        .max_by(|left, right| {
            left.area
                .partial_cmp(&right.area)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| right.id.cmp(&left.id))
        })
}

#[cfg(feature = "face-tracking")]
fn select_primary_quadrant_face<'a>(
    faces: &'a [FrameFace],
    quadrant: &'static str,
    primary_track_id: u32,
    anchor: (f64, f64),
    max_center_drift: f64,
) -> Option<&'a FrameFace> {
    if let Some(primary) = faces
        .iter()
        .find(|face| face.id == primary_track_id && face.quadrant == quadrant)
    {
        return Some(primary);
    }

    faces
        .iter()
        .filter(|face| face.quadrant == quadrant)
        .filter_map(|face| {
            let dx = face.center - anchor.0;
            let dy = face.center_y - anchor.1;
            let distance = (dx * dx + dy * dy).sqrt();
            (distance <= max_center_drift).then_some((distance, face))
        })
        .min_by(|(left_distance, left_face), (right_distance, right_face)| {
            left_distance
                .partial_cmp(right_distance)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| {
                    right_face
                        .area
                        .partial_cmp(&left_face.area)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        })
        .map(|(_, face)| face)
}

// Maintain one history per camera quadrant, not per tracker ID. The detector
// can assign a new ID to the same visible person after a missed frame or pose
// change; camera-local history preserves the time-separated comparison.
#[cfg(feature = "face-tracking")]
fn timed_region_motion(
    history: &mut std::collections::VecDeque<TimedFaceRegions>,
    timestamp: f64,
    mouth: Vec<u8>,
    control: Vec<u8>,
    mouth_dark_fraction: f64,
) -> Option<(f64, f64)> {
    const MIN_REFERENCE_GAP: f64 = 0.25;
    const MAX_REFERENCE_GAP: f64 = 0.375;
    let motion = history
        .iter()
        .rev()
        .find(|previous| {
            let gap = timestamp - previous.timestamp;
            (MIN_REFERENCE_GAP..=MAX_REFERENCE_GAP).contains(&gap)
        })
        .map(|previous| (
            lip_motion_score(&previous.mouth, &mouth, &previous.control, &control),
            (previous.mouth_dark_fraction - mouth_dark_fraction).abs(),
        ));
    history.push_back(TimedFaceRegions {
        timestamp,
        mouth,
        control,
        mouth_dark_fraction,
    });
    while history
        .front()
        .is_some_and(|sample| timestamp - sample.timestamp > 1.5)
    {
        history.pop_front();
    }
    motion
}

#[cfg(feature = "face-tracking")]
#[derive(Default)]
struct FaceTrackSummary {
    total_area: f64,
    observations: Vec<(f64, f64)>,
    quadrant_observations: std::collections::HashMap<&'static str, usize>,
    quadrant_area: std::collections::HashMap<&'static str, f64>,
    quadrant_centers: std::collections::HashMap<&'static str, Vec<(f64, f64)>>,
}

#[cfg(feature = "face-tracking")]
const MAX_PRIMARY_FACE_QUADRANT_CENTER_OFFSET: f64 = 0.16;

#[cfg(feature = "face-tracking")]
fn select_primary_face_tracks(
    tracks: &std::collections::HashMap<u32, FaceTrackSummary>,
    min_observations: usize,
    min_quadrant_purity: f64,
) -> std::collections::HashMap<&'static str, u32> {
    let mut best_by_quadrant: std::collections::HashMap<
        &'static str,
        (u32, usize, f64, f64),
    > = std::collections::HashMap::new();

    for (&track_id, summary) in tracks {
        let total_observations = summary.observations.len();
        if total_observations < min_observations {
            continue;
        }

        for (&quadrant, &count) in &summary.quadrant_observations {
            if count < min_observations {
                continue;
            }
            let purity = count as f64 / total_observations as f64;
            if !purity.is_finite() || purity < min_quadrant_purity {
                continue;
            }
            let mean_area = summary
                .quadrant_area
                .get(quadrant)
                .copied()
                .unwrap_or(0.0)
                / count as f64;
            if !mean_area.is_finite() || mean_area <= 0.0 {
                continue;
            }

            // In a fixed 2x2 close-up mosaic, a persistent peripheral Haar
            // rectangle can outlive the actual participant face. Require the
            // track's mean center to remain plausibly close to the quadrant
            // center before it can anchor mouth-motion evidence.
            let Some(centers) = summary.quadrant_centers.get(quadrant) else {
                continue;
            };
            if centers.is_empty() {
                continue;
            }
            let center_x =
                centers.iter().map(|point| point.0).sum::<f64>() / centers.len() as f64;
            let center_y =
                centers.iter().map(|point| point.1).sum::<f64>() / centers.len() as f64;
            let (quadrant_center_x, quadrant_center_y) = match quadrant {
                "top-left" => (0.25, 0.25),
                "top-right" => (0.75, 0.25),
                "bottom-left" => (0.25, 0.75),
                "bottom-right" => (0.75, 0.75),
                _ => continue,
            };
            let center_offset =
                (center_x - quadrant_center_x).hypot(center_y - quadrant_center_y);
            if !center_offset.is_finite()
                || center_offset > MAX_PRIMARY_FACE_QUADRANT_CENTER_OFFSET
            {
                continue;
            }

            // Among plausible face locations, prefer repeated observations.
            // Face area and centrality are tie-breakers, not ways to promote
            // a peripheral detector rectangle into the primary anchor.
            let replace = best_by_quadrant
                .get(quadrant)
                .map(|(best_id, best_count, best_mean_area, best_offset)| {
                    count > *best_count
                        || (count == *best_count && center_offset < *best_offset)
                        || (count == *best_count
                            && (center_offset - *best_offset).abs() <= f64::EPSILON
                            && mean_area > *best_mean_area)
                        || (count == *best_count
                            && (center_offset - *best_offset).abs() <= f64::EPSILON
                            && (mean_area - *best_mean_area).abs() <= f64::EPSILON
                            && track_id < *best_id)
                })
                .unwrap_or(true);
            if replace {
                best_by_quadrant.insert(
                    quadrant,
                    (track_id, count, mean_area, center_offset),
                );
            }
        }
    }

    best_by_quadrant
        .into_iter()
        .map(|(quadrant, (track_id, _, _, _))| (quadrant, track_id))
        .collect()
}

#[cfg(feature = "face-tracking")]
fn face_tracking_crop_expression(
    input: &Path,
    candidate: &Candidate,
    cues: &[Cue],
    speaker_segments: &[SpeakerSegment],
    output: &Path,
    index: usize,
) -> Result<Option<String>, Box<dyn Error>> {
    use rsface::detector::{Detector, DetectorConfig};
    use rsface::haar::bundled::bundled_frontalface_cascade;
    use rsface::image::codec::read_pgm;
    use rsface::tracker::{FaceTracker, TrackerConfig};
    use std::collections::HashMap;

    #[derive(Clone)]
    struct FaceFrameObservation {
        timestamp: f64,
        diarized_speaker: Option<String>,
        dialogue_active: bool,
        // No reference speaker is annotated in this interval. For a one-speaker
        // close-up this supplies the target-inactive baseline; overlaps are
        // separately marked as non-inactive and are ignored.
        reference_inactive: bool,
        faces: Vec<FrameFace>,
        face_mouth_dark_fractions: HashMap<u32, f64>,
        // Mouth-motion evidence is tied to the persistent face selected for
        // each camera quadrant, not to whichever detector rectangle is largest.
        quadrant_motion: [Option<f64>; 4],
        quadrant_aperture_change: [Option<f64>; 4],
        fallback_center: f64,
    }

    // Sample at 8 fps to reduce temporal aliasing of short speech movements.
    // Compare signatures roughly 0.25-0.375 seconds apart; this retains a
    // useful movement baseline without skipping brief mouth articulations.
    const SAMPLE_INTERVAL: f64 = 0.125;
    let frame_dir = output.join(format!(".rustklap-face-scan-{index:02}"));
    if frame_dir.exists() {
        fs::remove_dir_all(&frame_dir)?;
    }
    fs::create_dir_all(&frame_dir)?;
    let frame_pattern = frame_dir.join("frame_%05d.pgm");
    let duration = candidate.end - candidate.start;
    let extraction = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-threads", crate::media::FFMPEG_THREADS, "-filter_threads", crate::media::FFMPEG_FILTER_THREADS, "-ss"])
        .arg(format!("{:.3}", candidate.start))
        .arg("-i")
        .arg(input)
        .arg("-t")
        .arg(format!("{duration:.3}"))
        .args([
            "-vf",
            "fps=8,scale='min(640,iw)':-2:flags=area,format=gray",
            "-start_number",
            "0",
            "-c:v",
            "pgm",
            "-f",
            "image2",
        ])
        .arg(&frame_pattern)
        .output()?;
    if !extraction.status.success() {
        let _ = fs::remove_dir_all(&frame_dir);
        return Err(format!(
            "FFmpeg could not extract speaker-aware framing frames: {}",
            String::from_utf8_lossy(&extraction.stderr)
        )
        .into());
    }

    let mut frames = fs::read_dir(&frame_dir)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("pgm"))
        .collect::<Vec<_>>();
    frames.sort();
    if frames.is_empty() {
        let _ = fs::remove_dir_all(&frame_dir);
        return Ok(None);
    }

    // This is an offline scan, not a live preview. Use the accurate
    // pyramid/stride preset because multi-camera composites make each face
    // smaller than a close-up frame. Keep the relaxed grouping threshold;
    // temporal tracking and speaker-assignment confidence checks reject
    // transient false positives downstream.
    let detector = Detector::new(
        bundled_frontalface_cascade(),
        DetectorConfig::accurate()
            .with_min_size(20)
            .with_min_neighbors(2)
            .with_equalize_hist(true),
    );
    let mut tracker = FaceTracker::new(TrackerConfig {
        // This scan samples at 8 fps rather than the 24-30 fps expected by
        // the tracker's defaults. Allow a wider centroid displacement between
        // samples and bridge up to three seconds of temporary missed detections.
        // Camera-quadrant purity and the persistent-track filter below still
        // reject detections that migrate between regions.
        centroid_gate: 0.60,
        max_age: 24,
        ..TrackerConfig::default()
    });
    let mut track_summaries: HashMap<u32, FaceTrackSummary> = HashMap::new();
    let mut crop_path: Vec<(f64, f64)> = Vec::new();
    let mut confident_speaker_samples = 0usize;
    let mut speaker_switches = 0usize;
    let mut dialogue_active_frames = 0usize;
    let mut face_observations_total = 0usize;
    let mut usable_face_observations = 0usize;
    let mut size_rejected_observations = 0usize;
    let mut frames_with_faces = 0usize;
    let mut frames_without_faces = 0usize;
    let mut frames_with_motion_candidates = 0usize;
    let mut overlapping_speech_frames = 0usize;
    let mut speaker_label_changes = 0usize;
    let mut distinct_speaker_labels = std::collections::HashSet::new();
    let mut previous_diarized_label: Option<String> = None;
    let mut eligible_motion_samples = 0usize;
    let mut max_mouth_motion = 0.0f64;
    let mut quadrant_face_observations: HashMap<&'static str, usize> = HashMap::new();
    let mut frame_observations: Vec<FaceFrameObservation> = Vec::new();
    let mut speaker_labels = speaker_segments
        .iter()
        .map(|segment| segment.speaker.clone())
        .collect::<Vec<_>>();
    speaker_labels.sort();
    speaker_labels.dedup();
    for (frame_index, frame_path) in frames.iter().enumerate() {
        let mut frame_file = File::open(frame_path)?;
        let frame = read_pgm(&mut frame_file)?;
        if frame.width() == 0 || frame.height() == 0 {
            continue;
        }
        let timestamp = frame_index as f64 * SAMPLE_INTERVAL;
        let media_timestamp = candidate.start + timestamp;
        // Transcript timing acts as a lightweight speech-activity window.
        // It does not prove that the visible person is speaking.
        let diarized_speaker = speaker_at_time(speaker_segments, media_timestamp);
        let active_speakers = speaker_segments
            .iter()
            .filter(|segment| segment.start <= media_timestamp && media_timestamp < segment.end)
            .map(|segment| segment.speaker.as_str())
            .collect::<std::collections::HashSet<_>>();
        let reference_inactive = active_speakers.is_empty();
        if active_speakers.len() > 1 {
            overlapping_speech_frames += 1;
        }
        if let Some(label) = diarized_speaker {
            if previous_diarized_label.as_deref().is_some_and(|previous| previous != label) {
                speaker_label_changes += 1;
            }
            previous_diarized_label = Some(label.to_string());
            distinct_speaker_labels.insert(label.to_string());
        }
        let dialogue_active = if speaker_segments.is_empty() {
            cues.iter().any(|cue| {
                cue.start <= media_timestamp + 0.18 && cue.end >= media_timestamp - 0.18
            })
        } else {
            diarized_speaker.is_some()
        };

        if dialogue_active {
            dialogue_active_frames += 1;
        }
        let detections = detector.detect(&frame);
        let tracked = tracker.update(&detections);
        let mut frame_faces = Vec::new();
        let mut face_mouth_dark_fractions = HashMap::new();
        // Retain each valid face candidate and its mouth/control signatures.
        // The persistent participant face is selected after the full scan so
        // larger non-face Haar detections cannot take over a camera quadrant.
        for face in tracked {
            face_observations_total += 1;
            let area = face.rect.area();
            if area < 400 || face.rect.w < 24 || face.rect.h < 24 {
                size_rejected_observations += 1;
                continue;
            }
            usable_face_observations += 1;
            let center = face.rect.center().0 as f64 / frame.width() as f64;
            let center_y = face.rect.center().1 as f64 / frame.height() as f64;
            let quadrant = camera_quadrant(center, center_y);
            *quadrant_face_observations.entry(quadrant).or_default() += 1;
            // The central lower-face patch concentrates samples around the
            // lips. The upper-face patch remains a control for head/camera motion.
            let mouth = face_region_signature(&frame, &face.rect, (0.30, 0.70), (0.56, 0.88), (10, 6));
            let control = face_region_signature(&frame, &face.rect, (0.20, 0.80), (0.22, 0.48), (8, 3));
            face_mouth_dark_fractions.insert(face.id, face_region_dark_fraction(&frame, &face.rect));
            let summary = track_summaries.entry(face.id).or_default();
            summary.total_area += area as f64;
            summary.observations.push((timestamp, center.clamp(0.0, 1.0)));
            *summary.quadrant_observations.entry(quadrant).or_default() += 1;
            *summary.quadrant_area.entry(quadrant).or_default() += area as f64;
            summary
                .quadrant_centers
                .entry(quadrant)
                .or_default()
                .push((center.clamp(0.0, 1.0), center_y.clamp(0.0, 1.0)));
            frame_faces.push(FrameFace {
                id: face.id,
                center: center.clamp(0.0, 1.0),
                center_y: center_y.clamp(0.0, 1.0),
                quadrant,
                area: area as f64,
                mouth,
                control,
            });
        }

        let quadrant_motion = [None; 4];

        if frame_faces.is_empty() {
            frames_without_faces += 1;
            frame_observations.push(FaceFrameObservation {
                timestamp,
                diarized_speaker: diarized_speaker.map(str::to_string),
                dialogue_active,
                reference_inactive,
                faces: Vec::new(),
                face_mouth_dark_fractions,
                quadrant_motion,
                quadrant_aperture_change: [None; 4],
                fallback_center: 0.5,
            });
            continue;
        }
        frames_with_faces += 1;

        let largest_face_center = frame_faces
            .iter()
            .max_by(|left, right| {
                left.area
                    .partial_cmp(&right.area)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|face| face.center)
            .expect("non-empty frame face list");
        frame_observations.push(FaceFrameObservation {
            timestamp,
            diarized_speaker: diarized_speaker.map(str::to_string),
            dialogue_active,
            reference_inactive,
            faces: frame_faces,
            face_mouth_dark_fractions,
            quadrant_motion,
            quadrant_aperture_change: [None; 4],
            fallback_center: largest_face_center,
        });
    }
    // First select the persistent face track in each camera quadrant. Short-lived
    // Haar false positives and tracks that jump between quadrants must not vote
    // for a speaker identity merely because they show a large pixel difference.
    // Require a face track to persist for at least 5% of the sampled clip,
    // with a floor of twelve observations (1.5 seconds at 8 fps) and a cap of
    // forty (five seconds). The time-based persistence requirement therefore
    // stays comparable to the previous 4-fps scan.
    let min_primary_track_observations = (frames.len() / 20).clamp(12, 40);
    const MIN_PRIMARY_TRACK_PURITY: f64 = 0.80;
    eprintln!(
        "[speaker-framing] primary-face scan frames={} tracks={} min_observations={} min_purity={:.2}",
        frames.len(),
        track_summaries.len(),
        min_primary_track_observations,
        MIN_PRIMARY_TRACK_PURITY
    );
    let primary_face_tracks = select_primary_face_tracks(
        &track_summaries,
        min_primary_track_observations,
        MIN_PRIMARY_TRACK_PURITY,
    );

    // Anchor each quadrant's mouth analysis to the most persistent face track.
    // A large Haar false positive (for example, a whiteboard edge) must not
    // replace the participant face merely because its rectangle has more area.
    const MAX_PRIMARY_FACE_CENTER_DRIFT: f64 = 0.065;
    let primary_face_anchors = CAMERA_QUADRANTS
        .iter()
        .filter_map(|quadrant| {
            let track_id = *primary_face_tracks.get(quadrant)?;
            let summary = track_summaries.get(&track_id)?;
            let centers = summary.quadrant_centers.get(quadrant)?;
            if centers.is_empty() {
                return None;
            }
            let center_x = centers.iter().map(|point| point.0).sum::<f64>() / centers.len() as f64;
            let center_y = centers.iter().map(|point| point.1).sum::<f64>() / centers.len() as f64;
            Some((*quadrant, (track_id, (center_x, center_y))))
        })
        .collect::<HashMap<_, _>>();

    let mut quadrant_motion_histories: HashMap<
        &'static str,
        std::collections::VecDeque<TimedFaceRegions>,
    > = HashMap::new();
    let mut primary_face_region_matches = [0usize; 4];
    let mut fallback_face_region_matches = [0usize; 4];
    for observation in &mut frame_observations {
        observation.quadrant_aperture_change = [None; 4];
        for (quadrant_index, quadrant) in CAMERA_QUADRANTS.iter().enumerate() {
            let face = if let Some((primary_track_id, anchor)) =
                primary_face_anchors.get(quadrant).copied()
            {
                // Once a quadrant has a stable face anchor, detections outside
                // that anchor are rejected rather than allowed to steal motion.
                let Some(face) = select_primary_quadrant_face(
                    &observation.faces,
                    quadrant,
                    primary_track_id,
                    anchor,
                    MAX_PRIMARY_FACE_CENTER_DRIFT,
                ) else {
                    continue;
                };
                primary_face_region_matches[quadrant_index] += 1;
                face
            } else {
                // Sparse/single-camera clips can fragment one person's track
                // IDs so no individual track clears the persistence gate.
                // Retain per-quadrant motion from available detections only in
                // those unanchored regions; anchored multi-person regions stay
                // protected from off-center Haar false positives.
                let Some(face) = select_fallback_quadrant_face(&observation.faces, quadrant) else {
                    continue;
                };
                fallback_face_region_matches[quadrant_index] += 1;
                face
            };
            let history = quadrant_motion_histories.entry(*quadrant).or_default();
            let dark_fraction = observation.face_mouth_dark_fractions.get(&face.id).copied().unwrap_or(0.0);
            let motion = timed_region_motion(
                history, observation.timestamp, face.mouth.clone(), face.control.clone(), dark_fraction,
            );
            if let Some((lip_motion, aperture_change)) = motion {
                max_mouth_motion = max_mouth_motion.max(lip_motion);
                if observation.dialogue_active && lip_motion >= MIN_MOUTH_MOTION {
                    eligible_motion_samples += 1;
                }
                observation.quadrant_motion[quadrant_index] = Some(lip_motion);
                observation.quadrant_aperture_change[quadrant_index] = Some(aperture_change);
            }
        }
        if observation.dialogue_active
            && observation
                .quadrant_motion
                .iter()
                .flatten()
                .any(|motion| *motion >= MIN_MOUTH_MOTION)
        {
            frames_with_motion_candidates += 1;
        }
    }
    for (quadrant_index, quadrant) in CAMERA_QUADRANTS.iter().enumerate() {
        if let Some((track_id, (center_x, center_y))) = primary_face_anchors.get(quadrant) {
            eprintln!(
                "[speaker-framing] primary-face-anchor quadrant={} track_id={} center=({:.3},{:.3}) matched_frames={}",
                quadrant,
                track_id,
                center_x,
                center_y,
                primary_face_region_matches[quadrant_index]
            );
        } else {
            eprintln!(
                "[speaker-framing] primary-face-anchor quadrant=inconclusive quadrant_name={} fallback_matched_frames={}",
                quadrant,
                fallback_face_region_matches[quadrant_index]
            );
        }
    }
    // Show whether camera-specific detections are fragmented across several
    // short-lived IDs. This is diagnostic only; it does not change which
    // tracks are selected or the speaker assignment.
    let mut track_speaker_observations: HashMap<u32, HashMap<String, usize>> = HashMap::new();
    for observation in &frame_observations {
        if let Some(label) = observation.diarized_speaker.as_deref() {
            for face in &observation.faces {
                *track_speaker_observations
                    .entry(face.id)
                    .or_default()
                    .entry(label.to_string())
                    .or_default() += 1;
            }
        }
    }
    for quadrant in CAMERA_QUADRANTS {
        let mut candidates = track_summaries
            .iter()
            .filter_map(|(&track_id, summary)| {
                let count = summary.quadrant_observations.get(quadrant).copied()?;
                if count < 3 {
                    return None;
                }
                let purity = count as f64 / summary.observations.len().max(1) as f64;
                if purity < MIN_PRIMARY_TRACK_PURITY {
                    return None;
                }
                let labels = track_speaker_observations
                    .get(&track_id)
                    .map(|counts| {
                        let mut entries = counts
                            .iter()
                            .map(|(speaker, count)| (speaker.as_str(), *count))
                            .collect::<Vec<_>>();
                        entries.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(right.0)));
                        entries
                            .into_iter()
                            .map(|(speaker, count)| format!("{}:{}", speaker, count))
                            .collect::<Vec<_>>()
                            .join(",")
                    })
                    .unwrap_or_default();
                let centers = summary.quadrant_centers.get(quadrant)?;
                if centers.is_empty() {
                    return None;
                }
                let mean_x = centers.iter().map(|point| point.0).sum::<f64>() / centers.len() as f64;
                let mean_y = centers.iter().map(|point| point.1).sum::<f64>() / centers.len() as f64;
                let mean_area = summary.quadrant_area
                    .get(quadrant)
                    .copied()
                    .unwrap_or(0.0) / count.max(1) as f64;
                Some((track_id, count, purity, labels, mean_x, mean_y, mean_area))
            })
            .collect::<Vec<_>>();
        candidates.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
        for (track_id, count, purity, labels, mean_x, mean_y, mean_area) in candidates.into_iter().take(8) {
            eprintln!(
                "[speaker-framing] track-candidate quadrant={} track_id={} observations={} purity={:.3} center=({:.3},{:.3}) mean_area={:.1} speaker_samples=[{}]",
                quadrant, track_id, count, purity, mean_x, mean_y, mean_area, labels
            );
        }
    }

    for quadrant in CAMERA_QUADRANTS {
        if let Some(track_id) = primary_face_tracks.get(quadrant) {
            let summary = track_summaries
                .get(track_id)
                .expect("selected face track must have a summary");
            let count = summary.quadrant_observations.get(quadrant).copied().unwrap_or(0);
            let purity = count as f64 / summary.observations.len().max(1) as f64;
            let mean_area = summary.quadrant_area.get(quadrant).copied().unwrap_or(0.0)
                / count.max(1) as f64;
            eprintln!(
                "[speaker-framing] primary-face quadrant={} track_id={} observations={} purity={:.3} mean_area={:.1}",
                quadrant, track_id, count, purity, mean_area
            );
        } else {
            eprintln!(
                "[speaker-framing] primary-face quadrant={} track=inconclusive min_observations={} min_purity={:.2}",
                quadrant, min_primary_track_observations, MIN_PRIMARY_TRACK_PURITY
            );
        }
    }

    let mut speaker_quadrant_evidence: HashMap<
        String,
        HashMap<&'static str, SpeakerQuadrantEvidence>,
    > = HashMap::new();
    for speaker in &speaker_labels {
        let per_quadrant = speaker_quadrant_evidence.entry(speaker.clone()).or_default();
        for quadrant in CAMERA_QUADRANTS {
            per_quadrant.entry(quadrant).or_default();
        }
    }

    // Speaker-to-camera evidence follows the dominant face in each fixed
    // camera quadrant over time. It intentionally does not require the face
    // tracker to preserve one ID across missed detections or pose changes.
    for observation in &frame_observations {
        accumulate_speaker_quadrant_evidence(
            &mut speaker_quadrant_evidence,
            &speaker_labels,
            observation.diarized_speaker.as_deref(),
            observation.reference_inactive,
            observation.quadrant_motion,
        );
        accumulate_speaker_quadrant_aperture_evidence(
            &mut speaker_quadrant_evidence, &speaker_labels,
            observation.diarized_speaker.as_deref(), observation.reference_inactive,
            observation.quadrant_aperture_change,
        );
    }

    let speaker_quadrants = assign_speaker_camera_quadrants(&speaker_quadrant_evidence);
    for speaker in &speaker_labels {
        let per_quadrant = speaker_quadrant_evidence.get(speaker);
        let diagnostic_scores = CAMERA_QUADRANTS
            .iter()
            .map(|quadrant| {
                let Some(stats) = per_quadrant.and_then(|values| values.get(quadrant)) else {
                    return format!("{}=unobserved", quadrant);
                };
                let score = speaker_quadrant_activity_score(stats)
                    .unwrap_or(f64::NEG_INFINITY);
                let active_rate = if stats.active_frames > 0 {
                    stats.active_motion_hits as f64 / stats.active_frames as f64
                } else {
                    0.0
                };
                let inactive_rate = if stats.inactive_frames > 0 {
                    stats.inactive_motion_hits as f64 / stats.inactive_frames as f64
                } else {
                    0.0
                };
                format!(
                    "{}={:.3}(active_hits={}/{},inactive_hits={}/{},active_rate={:.3},inactive_rate={:.3})",
                    quadrant,
                    score,
                    stats.active_motion_hits,
                    stats.active_frames,
                    stats.inactive_motion_hits,
                    stats.inactive_frames,
                    active_rate,
                    inactive_rate
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let (candidate_scores, _, uses_aperture) = per_quadrant
            .map(speaker_quadrant_candidate_scores)
            .unwrap_or(([f64::NEG_INFINITY; 4], MIN_ACTIVE_MOTION_RATE_ADVANTAGE, false));
        let aperture_diagnostic_scores = CAMERA_QUADRANTS.iter().map(|quadrant| {
            let Some(stats) = per_quadrant.and_then(|values| values.get(quadrant)) else {
                return format!("{}=unobserved", quadrant);
            };
            let score = speaker_quadrant_aperture_score(stats).unwrap_or(f64::NEG_INFINITY);
            let active = if stats.active_aperture_frames > 0 {
                stats.active_aperture_hits as f64 / stats.active_aperture_frames as f64
            } else { 0.0 };
            let inactive = if stats.inactive_aperture_frames > 0 {
                stats.inactive_aperture_hits as f64 / stats.inactive_aperture_frames as f64
            } else { 0.0 };
            format!("{}={:.3}(active={:.3},inactive={:.3})", quadrant, score, active, inactive)
        }).collect::<Vec<_>>().join(",");
        let feature = if uses_aperture { "mouth-aperture-fallback" } else { "lip-motion" };
        if let Some(quadrant) = speaker_quadrants.get(speaker) {
            let index = CAMERA_QUADRANTS.iter().position(|candidate| candidate == quadrant)
                .expect("assigned quadrant must be registered");
            eprintln!(
                "[speaker-framing] camera-assignment speaker={} quadrant={} score={:.3} feature={} candidates={} aperture_candidates={}",
                speaker, quadrant, candidate_scores[index], feature, diagnostic_scores, aperture_diagnostic_scores
            );
        } else {
            eprintln!(
                "[speaker-framing] camera-assignment speaker={} quadrant=inconclusive feature={} candidates={} aperture_candidates={}",
                speaker, feature, diagnostic_scores, aperture_diagnostic_scores
            );
        }
    }

    let mut identity_votes: HashMap<String, HashMap<&'static str, usize>> = HashMap::new();
    let mut previous_label: Option<String> = None;
    let mut last_center_by_speaker: HashMap<String, f64> = HashMap::new();
    for observation in frame_observations {
        let mut chosen_center = None;
        if let Some(label) = observation.diarized_speaker.as_deref() {
            if previous_label.as_deref().is_some_and(|previous| previous != label) {
                speaker_switches += 1;
            }
            previous_label = Some(label.to_string());
            if let Some(quadrant) = speaker_quadrants.get(label) {
                let selected_face = primary_face_tracks
                    .get(quadrant)
                    .and_then(|track_id| {
                        observation
                            .faces
                            .iter()
                            .find(|face| face.id == *track_id && face.quadrant == *quadrant)
                    });
                let quadrant_index = CAMERA_QUADRANTS
                    .iter()
                    .position(|candidate| *candidate == *quadrant)
                    .expect("assigned quadrant must be registered");
                if observation.quadrant_motion[quadrant_index]
                    .is_some_and(|motion| motion >= MIN_MOUTH_MOTION)
                {
                    *identity_votes
                        .entry(label.to_string())
                        .or_default()
                        .entry(*quadrant)
                        .or_default() += 1;
                    confident_speaker_samples += 1;
                }
                if let Some(face) = selected_face {
                    chosen_center = Some(face.center);
                    last_center_by_speaker.insert(label.to_string(), face.center);
                } else {
                    chosen_center = last_center_by_speaker.get(label).copied();
                }
            }
        } else {
            previous_label = None;
        }

        if chosen_center.is_none() {
            chosen_center = observation
                .faces
                .iter()
                .max_by(|left, right| {
                    left.area
                        .partial_cmp(&right.area)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|face| face.center);
        }
        let center = chosen_center.unwrap_or(observation.fallback_center).clamp(0.0, 1.0);
        crop_path.push((observation.timestamp, center));
    }

    for (speaker, votes) in &identity_votes {
        for (quadrant, count) in votes {
            eprintln!(
                "[speaker-framing] identity-vote speaker={} quadrant={} votes={}",
                speaker, quadrant, count
            );
        }
    }
    eprintln!(
        "[speaker-framing] camera-position observations clip {index:02}: top-left={}, top-right={}, bottom-left={}, bottom-right={}.",
        quadrant_face_observations.get("top-left").copied().unwrap_or(0),
        quadrant_face_observations.get("top-right").copied().unwrap_or(0),
        quadrant_face_observations.get("bottom-left").copied().unwrap_or(0),
        quadrant_face_observations.get("bottom-right").copied().unwrap_or(0)
    );
    let _ = fs::remove_dir_all(&frame_dir);

    // Reject short-lived detections. They are not reliable framing targets.
    let Some((_, dominant_summary)) = track_summaries
        .into_iter()
        .filter(|(_, track)| track.observations.len() >= 2)
        .max_by(|left, right| {
            left.1
                .total_area
                .partial_cmp(&right.1.total_area)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    else {
        eprintln!(
            "[speaker-framing] Diagnostics clip {index:02}: frames={}, dialogue_active_frames={}, face_observations={}, usable_face_observations={}, size_rejected={}, frames_with_faces={}, frames_without_faces={}, motion_samples_over_threshold={}, frames_with_motion_candidates={}, max_mouth_motion={:.3}, confident_speaker_samples={}.",
            frames.len(),
            dialogue_active_frames,
            face_observations_total,
            usable_face_observations,
            size_rejected_observations,
            frames_with_faces,
            frames_without_faces,
            eligible_motion_samples,
            frames_with_motion_candidates,
            max_mouth_motion,
            confident_speaker_samples
        );
        eprintln!(
            "[speaker-framing] Decision diagnostics clip {index:02}: distinct_speakers={}, speaker_label_changes={}, overlapping_speech_frames={}, camera_assignments={}, confident_speaker_samples={}.",
            distinct_speaker_labels.len(),
            speaker_label_changes,
            overlapping_speech_frames,
            speaker_quadrants.len(),
            confident_speaker_samples
        );
        eprintln!(
            "[speaker-framing] No persistent face was detected in clip {index:02}; using manual crop focus."
        );
        return Ok(None);
    };

    eprintln!(
        "[speaker-framing] Diagnostics clip {index:02}: frames={}, dialogue_active_frames={}, face_observations={}, usable_face_observations={}, size_rejected={}, frames_with_faces={}, frames_without_faces={}, motion_samples_over_threshold={}, frames_with_motion_candidates={}, max_mouth_motion={:.3}, confident_speaker_samples={}.",
        frames.len(),
        dialogue_active_frames,
        face_observations_total,
        usable_face_observations,
        size_rejected_observations,
        frames_with_faces,
        frames_without_faces,
        eligible_motion_samples,
        frames_with_motion_candidates,
        max_mouth_motion,
        confident_speaker_samples
    );
    eprintln!(
        "[speaker-framing] Decision diagnostics clip {index:02}: distinct_speakers={}, speaker_label_changes={}, overlapping_speech_frames={}, camera_assignments={}, confident_speaker_samples={}.",
        distinct_speaker_labels.len(),
        speaker_label_changes,
        overlapping_speech_frames,
        speaker_quadrants.len(),
        confident_speaker_samples
    );
    let using_speaker_path = confident_speaker_samples >= 3;
    let mut observations = if using_speaker_path {
        crop_path
    } else {
        eprintln!(
            "[speaker-framing] Speech/mouth-motion confidence was low for clip {index:02}; falling back to dominant-face framing."
        );
        dominant_summary.observations
    };
    observations.sort_by(|left, right| {
        left.0
            .partial_cmp(&right.0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let smoothed = observations
        .iter()
        .enumerate()
        .map(|(index, point)| {
            let start = index.saturating_sub(1);
            let end = (index + 2).min(observations.len());
            let window = &observations[start..end];
            let average =
                window.iter().map(|sample| sample.1).sum::<f64>() / window.len() as f64;
            (point.0, average)
        })
        .collect::<Vec<_>>();

    if using_speaker_path {
        eprintln!(
            "[speaker-framing] Used subtitle-timed mouth-motion estimates in clip {index:02} ({} confident samples, {} speaker changes).",
            confident_speaker_samples,
            speaker_switches
        );
    } else {
        eprintln!(
            "[speaker-framing] Using the dominant persistent face in clip {index:02} ({} sampled positions).",
            smoothed.len()
        );
    }
    Ok(Some(build_crop_x_expression(&smoothed)))
}

#[cfg(not(feature = "face-tracking"))]
fn face_tracking_crop_expression(
    _input: &Path,
    _candidate: &Candidate,
    _cues: &[Cue],
    _speaker_segments: &[SpeakerSegment],
    _output: &Path,
    _index: usize,
) -> Result<Option<String>, Box<dyn Error>> {
    Err("This RustKlap build does not include the optional face-tracking feature. Rebuild with --features face-tracking.".into())
}

fn output_dimensions(quality: &str, aspect_ratio: &str) -> (u32, u32) {
    let standard = quality == "standard";
    match (aspect_ratio, standard) {
        ("1:1", true) => (1080, 1080),
        ("1:1", false) => (720, 720),
        ("4:5", true) => (1080, 1350),
        ("4:5", false) => (720, 900),
        ("16:9", true) => (1920, 1080),
        ("16:9", false) => (1280, 720),
        ("9:16", true) => (1080, 1920),
        _ => (720, 1280),
    }
}

fn render_clip(
    index: usize,
    candidate: &Candidate,
    cues: &[Cue],
    input: &Path,
    output: &Path,
    settings: RenderSettings<'_>,
    keep_editable: bool,
) -> Result<(), Box<dyn Error>> {
    let (width, height) = output_dimensions(settings.quality, settings.aspect_ratio);
    let caption_name = format!("captions_{index:02}.srt");
    let caption_path = output.join(&caption_name);
    fs::write(
        &caption_path,
        slice_srt(cues, candidate.start, candidate.end),
    )?;

    let ass_name = format!("captions_{index:02}.ass");
    let ass_path = output.join(&ass_name);
    fs::write(
        &ass_path,
        build_ass(
            cues,
            candidate.start,
            candidate.end,
            settings.caption_style,
            width,
            height,
            settings.hook_title,
        ),
    )?;

    let clip_name = format!("clip_{index:02}.mp4");
    let crop_x = if settings.face_tracking {
        face_tracking_crop_expression(input, candidate, cues, settings.speaker_segments, output, index)?
            .unwrap_or_else(|| format!("(iw-ow)*{:.2}/100", settings.focus_x))
    } else {
        format!("(iw-ow)*{:.2}/100", settings.focus_x)
    };
    let crop_filter = format!(
        "scale={width}:{height}:force_original_aspect_ratio=increase,crop={width}:{height}:x='{crop_x}':y='(ih-oh)/2',setsar=1"
    );
    let subtitle_filter = format!("subtitles={ass_name}");
    let duration = candidate.end - candidate.start;
    let video_bitrate = if width >= 1080 { "8M" } else { "5M" };

    let result = if keep_editable {
        // Keep a clean, uncropped source segment for reframing and transcript
        // edits in the browser studio. The uploaded full source is still deleted.
        let base_name = format!("base_{index:02}.mp4");
        let base_result = Command::new("ffmpeg")
            .current_dir(output)
            .args(["-hide_banner", "-loglevel", "warning", "-y", "-threads", crate::media::FFMPEG_THREADS, "-filter_threads", crate::media::FFMPEG_FILTER_THREADS, "-ss"])
            .arg(format!("{:.3}", candidate.start))
            .arg("-i")
            .arg(input)
            .arg("-t")
            .arg(format!("{duration:.3}"))
            .arg("-vf")
            .arg("setsar=1")
            .args(["-r", "30"])
            .args(&crate::media::video_encoder_args("24", video_bitrate)?)
            .args(["-threads", crate::media::FFMPEG_THREADS])
            .args(["-threads", crate::media::FFMPEG_THREADS])
            .args([
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-b:a",
                "128k",
                "-movflags",
                "+faststart",
            ])
            .arg(&base_name)
            .output()?;
        if !base_result.status.success() {
            return Err(format!(
                "FFmpeg failed while creating the editable intermediate {base_name}: {}",
                String::from_utf8_lossy(&base_result.stderr)
            )
            .into());
        }

        let final_filter = format!("{crop_filter},{subtitle_filter}");
        Command::new("ffmpeg")
            .current_dir(output)
            .args(["-hide_banner", "-loglevel", "warning", "-y", "-threads", crate::media::FFMPEG_THREADS, "-filter_threads", crate::media::FFMPEG_FILTER_THREADS, "-i"])
            .arg(&base_name)
            .arg("-vf")
            .arg(&final_filter)
            .args(["-r", "30"])
            .args(&crate::media::video_encoder_args("24", video_bitrate)?)
            .args(["-threads", crate::media::FFMPEG_THREADS])
            .args([
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-b:a",
                "128k",
                "-movflags",
                "+faststart",
            ])
            .arg(&clip_name)
            .output()?
    } else {
        let filter = format!("{crop_filter},{subtitle_filter}");
        Command::new("ffmpeg")
            .current_dir(output)
            .args(["-hide_banner", "-loglevel", "warning", "-y", "-threads", crate::media::FFMPEG_THREADS, "-filter_threads", crate::media::FFMPEG_FILTER_THREADS, "-ss"])
            .arg(format!("{:.3}", candidate.start))
            .arg("-i")
            .arg(input)
            .arg("-t")
            .arg(format!("{duration:.3}"))
            .arg("-vf")
            .arg(filter)
            .args(["-r", "30"])
            .args(&crate::media::video_encoder_args("24", video_bitrate)?)
            .args(["-threads", crate::media::FFMPEG_THREADS])
            .args([
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-b:a",
                "128k",
                "-movflags",
                "+faststart",
            ])
            .arg(&clip_name)
            .output()?
    };

    if !result.status.success() {
        return Err(format!(
            "FFmpeg failed while rendering {clip_name}: {}",
            String::from_utf8_lossy(&result.stderr)
        )
        .into());
    }
    println!(
        "[OK] {} ({:.1}s–{:.1}s, score {:.2})",
        output.join(&clip_name).display(),
        candidate.start,
        candidate.end,
        candidate.score
    );
    Ok(())
}

fn ass_timestamp(seconds: f64) -> String {
    let centiseconds = (seconds.max(0.0) * 100.0).round() as u64;
    let hours = centiseconds / 360_000;
    let minutes = (centiseconds / 6_000) % 60;
    let secs = (centiseconds / 100) % 60;
    let fraction = centiseconds % 100;
    format!("{hours}:{minutes:02}:{secs:02}.{fraction:02}")
}

fn ass_escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('{', "\\{")
        .replace('}', "\\}")
        .replace('\r', "")
        .replace('\n', "\\N")
}

fn build_ass(
    cues: &[Cue],
    start: f64,
    end: f64,
    caption_style: &str,
    width: u32,
    height: u32,
    hook_title: &str,
) -> String {
    let scale = width as f64 / 1080.0;
    let (base_font, outline, shadow, margin) = match caption_style {
        "punchy" => (62u32, 5u32, 2u32, 180u32),
        "clean" => (46u32, 2u32, 0u32, 160u32),
        "pop" => (62u32, 5u32, 2u32, 180u32),
        "typewriter" => (54u32, 4u32, 1u32, 180u32),
        _ => (54u32, 4u32, 1u32, 180u32),
    };
    let font = (base_font as f64 * scale).round() as u32;
    let outline = (outline as f64 * scale).round() as u32;
    let shadow = (shadow as f64 * scale).round() as u32;
    let margin = (margin as f64 * scale).round() as u32;
    let (bold, back_style) = if caption_style == "clean" { (0, 1) } else { (1, 1) };
    let style_line = format!(
        "Style: Default,Arial,{font},&H00FFFFFF,&H0000C7FF,&H00101010,&H64000000,{bold},0,0,0,100,100,0,0,{back_style},{outline},{shadow},2,70,70,{margin},1"
    );
    let hook_font = (48.0 * scale).round() as u32;
    let hook_style = format!(
        "Style: Hook,Arial,{hook_font},&H00FFFFFF,&H0000C7FF,&H00101010,&H960B0D11,1,0,0,0,100,100,0,0,3,8,3,8,60,60,55,1"
    );
    let mut ass = format!(
        "[Script Info]\nScriptType: v4.00+\nPlayResX: {width}\nPlayResY: {height}\nWrapStyle: 2\nScaledBorderAndShadow: yes\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n{style_line}\n{hook_style}\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n"
    );

    let title = hook_title.trim();
    if !title.is_empty() && end > start {
        ass.push_str(&format!(
            "Dialogue: 1,0:00:00.00,{},Hook,,0,0,0,,{}\\n",
            ass_timestamp((end - start).min(3.5)),
            ass_escape(title)
        ));
    }

    for cue in cues.iter().filter(|cue| cue.end > start && cue.start < end) {
        let cue_start = cue.start.max(start) - start;
        let cue_end = cue.end.min(end) - start;
        let words: Vec<&str> = cue.text.split_whitespace().collect();
        if words.is_empty() || cue_end <= cue_start {
            continue;
        }

        let weights: Vec<u64> = words
            .iter()
            .map(|word| word.chars().count().clamp(1, 15) as u64)
            .collect();
        let total_weight: u64 = weights.iter().sum();
        let total_cs = (((cue_end - cue_start) * 100.0).round() as u64).max(1);
        let mut assigned = 0u64;
        let mut karaoke = String::new();

        for (index, word) in words.iter().enumerate() {
            let remaining = total_cs.saturating_sub(assigned);
            let duration = if index + 1 == words.len() {
                remaining
            } else {
                ((weights[index] * total_cs / total_weight).max(1)).min(remaining)
            };
            assigned += duration;
            let tag = if caption_style == "typewriter" { "k" } else { "kf" };
            let pop = if caption_style == "pop" { "{\\t(0,90,\\fscx125\\fscy125)\\t(90,180,\\fscx100\\fscy100)}" } else { "" };
            karaoke.push_str(&format!("{pop}{{\\{tag}{duration}}}{}", ass_escape(word)));
            if index + 1 < words.len() {
                karaoke.push(' ');
            }
        }

        ass.push_str(&format!(
            "Dialogue: 0,{},{},Default,,0,0,0,,{}\n",
            ass_timestamp(cue_start),
            ass_timestamp(cue_end),
            karaoke
        ));
    }
    ass
}

fn write_manifest(output: &Path, clips: &[Candidate]) -> Result<(), Box<dyn Error>> {
    let mut report = String::from("clip,start_seconds,end_seconds,score,transcript_excerpt\n");
    for (index, clip) in clips.iter().enumerate() {
        let excerpt = clip
            .excerpt
            .replace('"', "'")
            .replace(',', ";")
            .replace('\n', " ");
        report.push_str(&format!(
            "clip_{:02}.mp4,{:.3},{:.3},{:.3},\"{}\"\n",
            index + 1,
            clip.start,
            clip.end,
            clip.score,
            excerpt
        ));
    }
    fs::write(output.join("manifest.csv"), report)?;
    Ok(())
}

fn print_help() {
    println!(
        r#"RustKlap — local-first long-video to short-clips

USAGE:
  rustklap <input-video> [options]
  rustklap check
  rustklap serve [--port 8787] [--data rustklap-data]

OPTIONS:
  --out <folder>              Output folder (default: rustklap-output)
  --transcript <file.srt>     Use an existing subtitle transcript
  --whisper-model <model>     Optional; packaged Windows builds auto-detect the bundled model
  --language <en|sw>          Whisper language: English (default) or Kiswahili
  --count <n>                 Number of clips (default: 5, max: 30)
  --min-seconds <n>           Minimum clip length (default: 25)
  --max-seconds <n>           Maximum clip length (default: 55, max: 180)
  --caption-style <name>      classic, punchy, clean, pop or typewriter captions
  --focus-x <0-100>           Manual horizontal crop focus (default: 50)
  --quality <name>            light (720p, default) or standard (1080p)
  --aspect-ratio <ratio>       9:16, 1:1, 4:5 or 16:9 (default: 9:16)
  --prompt <text>              Boost windows with matching transcript keywords
  --hook-title <text>          Add a title overlay during the opening 3.5 seconds
  --feedback-file <path>       Apply local good/bad clip feedback after 2+ of each
  --diarization <file.json>     Use timestamped speaker segments to guide face matching
  --diarization-auto            Run the bundled CPU speaker diarization model (native builds)
  --speaker-aware              Estimate the visible active speaker from SRT timing + mouth motion (experimental)
  --face-tracking              Alias for --speaker-aware (legacy flag)
  --scene-aware                Scan at 2 fps and snap nearby clip edges to scene cuts
  --editable                  Keep clean intermediates for later edits

EXAMPLE:
  rustklap "talk.mp4" --transcript "talk.srt" --count 5 --out "shorts"
  rustklap "talk.mp4" --whisper-model "models/ggml-base.en.bin" --language en --out "shorts"
  rustklap "hotuba.mp4" --whisper-model "models/ggml-base.bin" --language sw --out "clips"

REQUIREMENTS:
  FFmpeg + ffprobe on PATH. Packaged Windows builds discover their bundled whisper-cli and models/ggml-tiny.bin automatically.

NOTES:
  Selection uses transcript heuristics, not a trained recommendation model.
  --focus-x sets manual crop; --speaker-aware follows likely speaking faces when confidence is high.
  --diarization accepts {{"segments":[{{"start":0.0,"end":2.5,"speaker":"speaker_0"}}]}}; labels must come from an audio diarization engine.
  Speaker framing matches supplied audio speaker timestamps to visible mouth motion; it does not generate voice identities itself.
  --diarization-auto runs the bundled CPU speaker diarization model when native-diarization is enabled.
  --diarization-engine remains available as an advanced external adapter fallback.
  --quality light reduces pixel count for lower-resource computers.
  --aspect-ratio selects the output layout; 16:9 light uses 1280×720.
  --prompt uses keyword overlap only; it is not semantic AI.
  --hook-title is a visual opening overlay; it does not alter the transcript.
  --language applies to local Whisper only; Kiswahili needs a multilingual model (not *.en.bin).
  --feedback-file applies a lightweight local keyword ranker after 2 good and 2 poor ratings.
  --speaker-aware is experimental; when its visual speech signal is weak, dominant-face framing is used.
  --diarization accepts precomputed audio speaker segments and associates labels with visible face tracks over time.
  --scene-aware performs an extra low-rate FFmpeg scan and snaps edges within 1 second only when duration remains valid.
  --editable retains clean, caption-free clip intermediates for later re-rendering.
  Review timing, framing, captions and rights before publishing.

LOCAL STUDIO:
  rustklap serve
  Open http://127.0.0.1:8787 in your browser.
"#
    );
}

#[cfg(test)]
mod caption_tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn speaker_activity_weighting_prefers_windows_with_more_annotated_speech() {
        let candidates = vec![
            Candidate { start: 0.0, end: 10.0, score: 20.0, excerpt: "short speaker turn".into() },
            Candidate { start: 10.0, end: 20.0, score: 20.0, excerpt: "dense speaker turns".into() },
        ];
        let segments = vec![
            SpeakerSegment { start: 10.0, end: 18.0, speaker: "speaker_1".into() },
            SpeakerSegment { start: 15.0, end: 19.0, speaker: "speaker_1".into() },
        ];
        let ranked = apply_speaker_activity_scores(candidates, &segments);
        assert_eq!(ranked[0].excerpt, "dense speaker turns");
        assert!(speaker_activity_ratio(10.0, 20.0, &segments) > 0.8);
        assert_eq!(speaker_activity_ratio(0.0, 10.0, &segments), 0.0);
    }

    #[test]
    fn crop_expression_caps_nested_points() {
        let samples = (0..100)
            .map(|index| (index as f64 * 0.25, (index as f64 / 100.0).clamp(0.0, 1.0)))
            .collect::<Vec<_>>();
        let expression = build_crop_x_expression(&samples);
        assert_eq!(expression.matches("if(lt(t,").count(), 47);
    }

    #[test]
    fn output_dimensions_cover_supported_aspect_ratios() {
        assert_eq!(output_dimensions("light", "9:16"), (720, 1280));
        assert_eq!(output_dimensions("light", "1:1"), (720, 720));
        assert_eq!(output_dimensions("standard", "4:5"), (1080, 1350));
        assert_eq!(output_dimensions("standard", "16:9"), (1920, 1080));
        assert!(build_crop_x_expression(&[]).contains("(iw-ow)/2"));
        assert!(build_crop_x_expression(&[(0.0, 0.5)]).contains("iw*0.50000-ow/2"));
        assert!(build_crop_x_expression(&[(0.0, 0.25), (2.0, 0.75)]).contains("lt(t,2.000)"));
    }

    #[cfg(feature = "face-tracking")]
    #[test]
    fn mouth_motion_score_rejects_uniform_head_or_camera_movement() {
        let previous_mouth = [20, 30, 40, 50];
        let current_mouth = [80, 90, 100, 110];
        let previous_control = [20, 30, 40, 50];
        let current_control = [80, 90, 100, 110];
        assert_eq!(
            lip_motion_score(&previous_mouth, &current_mouth, &previous_control, &current_control),
            0.0
        );
    }

    #[cfg(feature = "face-tracking")]
    #[test]
    fn mouth_motion_score_keeps_localized_lower_face_movement() {
        let previous_mouth = [20, 20, 20, 20];
        let current_mouth = [60, 70, 50, 80];
        let previous_control = [20, 20, 20, 20];
        let current_control = [22, 21, 19, 20];
        assert!(lip_motion_score(&previous_mouth, &current_mouth, &previous_control, &current_control) > 20.0);
    }

    #[cfg(feature = "face-tracking")]
    #[test]
    fn quadrant_motion_history_survives_face_tracker_id_changes() {
        let mut history = std::collections::VecDeque::new();
        // The 0.125-second sample is too close for a stable comparison. The
        // next sample is 0.25 seconds from the original and can be compared
        // even when observations came from different tracker IDs.
        assert_eq!(
            timed_region_motion(&mut history, 0.0, vec![20; 24], vec![20; 12], 0.0),
            None
        );
        assert_eq!(
            timed_region_motion(&mut history, 0.125, vec![24; 24], vec![20; 12], 0.0),
            None
        );
        let motion = timed_region_motion(
            &mut history,
            0.25,
            vec![80; 24],
            vec![20; 12],
            0.02,
        );
        assert!(motion.is_some_and(|value| value.0 > 2.8 && value.1 > 0.0));
    }

    #[cfg(feature = "face-tracking")]
    #[test]
    fn primary_face_track_selection_rejects_peripheral_persistent_false_positive() {
        let mut tracks = HashMap::new();
        let peripheral_frequent = FaceTrackSummary {
            observations: (0..357)
                .map(|index| (index as f64 * 0.25, 0.35))
                .collect(),
            quadrant_observations: [("bottom-left", 357)].into_iter().collect(),
            quadrant_area: [("bottom-left", 357.0 * 2_360.8)].into_iter().collect(),
            quadrant_centers: [("bottom-left", vec![(0.351, 0.892); 357])]
                .into_iter()
                .collect(),
            ..FaceTrackSummary::default()
        };
        tracks.insert(1, peripheral_frequent);

        let participant_face = FaceTrackSummary {
            observations: (0..212)
                .map(|index| (index as f64 * 0.25, 0.33))
                .collect(),
            quadrant_observations: [("bottom-left", 212)].into_iter().collect(),
            quadrant_area: [("bottom-left", 212.0 * 4_518.4)].into_iter().collect(),
            quadrant_centers: [("bottom-left", vec![(0.329, 0.814); 212])]
                .into_iter()
                .collect(),
            ..FaceTrackSummary::default()
        };
        tracks.insert(40, participant_face);

        let selected = select_primary_face_tracks(&tracks, 20, 0.80);
        assert_eq!(selected.get("bottom-left"), Some(&40));
    }

    #[cfg(feature = "face-tracking")]
    #[test]
    fn primary_face_track_selection_leaves_quadrant_unanchored_when_all_tracks_are_peripheral() {
        let mut tracks = HashMap::new();
        let peripheral = FaceTrackSummary {
            observations: (0..357)
                .map(|index| (index as f64 * 0.25, 0.35))
                .collect(),
            quadrant_observations: [("bottom-left", 357)].into_iter().collect(),
            quadrant_area: [("bottom-left", 357.0 * 2_360.8)].into_iter().collect(),
            quadrant_centers: [("bottom-left", vec![(0.351, 0.892); 357])]
                .into_iter()
                .collect(),
            ..FaceTrackSummary::default()
        };
        tracks.insert(1, peripheral);

        let selected = select_primary_face_tracks(&tracks, 20, 0.80);
        assert!(!selected.contains_key("bottom-left"));
    }

    #[cfg(feature = "face-tracking")]
    #[test]
    fn unanchored_quadrant_can_use_sparse_largest_face_candidates() {
        let smaller = FrameFace {
            id: 1,
            center: 0.44,
            center_y: 0.51,
            quadrant: "bottom-left",
            area: 1_700.0,
            mouth: vec![1; 60],
            control: vec![1; 24],
        };
        let larger = FrameFace {
            id: 2,
            center: 0.47,
            center_y: 0.52,
            quadrant: "bottom-left",
            area: 2_100.0,
            mouth: vec![2; 60],
            control: vec![2; 24],
        };
        let other_quadrant = FrameFace {
            id: 3,
            center: 0.80,
            center_y: 0.75,
            quadrant: "bottom-right",
            area: 5_000.0,
            mouth: vec![3; 60],
            control: vec![3; 24],
        };
        let candidates = [smaller, larger, other_quadrant];
        let selected = select_fallback_quadrant_face(&candidates, "bottom-left")
            .expect("unanchored sparse quadrant should retain its own candidate");
        assert_eq!(selected.id, 2);
    }

    #[cfg(feature = "face-tracking")]
    #[test]
    fn primary_face_anchor_beats_a_larger_off_center_false_detection() {
        let false_positive = FrameFace {
            id: 8,
            center: 0.33,
            center_y: 0.81,
            quadrant: "bottom-left",
            area: 5_000.0,
            mouth: vec![5; 60],
            control: vec![5; 24],
        };
        let tracker_replacement = FrameFace {
            id: 9,
            center: 0.36,
            center_y: 0.90,
            quadrant: "bottom-left",
            area: 2_100.0,
            mouth: vec![9; 60],
            control: vec![9; 24],
        };
        let faces = vec![false_positive, tracker_replacement];
        let selected = select_primary_quadrant_face(
            &faces,
            "bottom-left",
            7,
            (0.35, 0.89),
            0.065,
        )
        .expect("nearby tracker replacement should match the persistent face anchor");
        assert_eq!(selected.id, 9);
    }

    #[cfg(feature = "face-tracking")]
    #[test]
    fn primary_face_anchor_rejects_distant_false_detections() {
        let false_positive = FrameFace {
            id: 8,
            center: 0.33,
            center_y: 0.81,
            quadrant: "bottom-left",
            area: 5_000.0,
            mouth: vec![5; 60],
            control: vec![5; 24],
        };
        assert!(select_primary_quadrant_face(
            &[false_positive],
            "bottom-left",
            7,
            (0.35, 0.89),
            0.065,
        )
        .is_none());
    }

    #[cfg(feature = "face-tracking")]
    #[test]
    fn primary_face_id_is_preferred_when_present() {
        let primary = FrameFace {
            id: 7,
            center: 0.42,
            center_y: 0.91,
            quadrant: "bottom-left",
            area: 1_900.0,
            mouth: vec![7; 60],
            control: vec![7; 24],
        };
        let closer_false_positive = FrameFace {
            id: 8,
            center: 0.35,
            center_y: 0.89,
            quadrant: "bottom-left",
            area: 5_000.0,
            mouth: vec![8; 60],
            control: vec![8; 24],
        };
        let candidates = [closer_false_positive, primary];
        let selected = select_primary_quadrant_face(
            &candidates,
            "bottom-left",
            7,
            (0.35, 0.89),
            0.065,
        )
        .expect("the primary tracker ID should remain authoritative");
        assert_eq!(selected.id, 7);
    }

    #[test]
    fn speaker_aware_flag_and_legacy_flag_both_enable_framing() {
        let current = parse_args(&[
            "video.mp4".to_string(),
            "--speaker-aware".to_string(),
        ]).unwrap();
        let legacy = parse_args(&[
            "video.mp4".to_string(),
            "--face-tracking".to_string(),
        ]).unwrap();
        assert!(current.face_tracking);
        assert!(legacy.face_tracking);
    }

    #[test]
    fn camera_quadrants_match_the_two_by_two_mosaic_layout() {
        assert_eq!(camera_quadrant(0.25, 0.25), "top-left");
        assert_eq!(camera_quadrant(0.75, 0.25), "top-right");
        assert_eq!(camera_quadrant(0.25, 0.75), "bottom-left");
        assert_eq!(camera_quadrant(0.75, 0.75), "bottom-right");
    }

    #[test]
    fn missing_face_observations_are_excluded_from_motion_evidence() {
        let speakers = vec!["A".to_string(), "B".to_string()];
        let mut evidence = HashMap::new();

        accumulate_speaker_quadrant_evidence(
            &mut evidence,
            &speakers,
            Some("A"),
            false,
            [Some(4.0), None, Some(2.0), None],
        );

        let a_top_left = evidence["A"]["top-left"];
        assert_eq!(a_top_left.active_motion_sum, 4.0);
        assert_eq!(a_top_left.active_frames, 1);
        assert_eq!(a_top_left.active_motion_hits, 1);
        let b_top_left = evidence["B"]["top-left"];
        assert_eq!(b_top_left.inactive_motion_sum, 4.0);
        assert_eq!(b_top_left.inactive_frames, 1);
        assert_eq!(b_top_left.inactive_motion_hits, 1);
        assert!(!evidence["A"].contains_key("top-right"));
        assert!(!evidence["A"].contains_key("bottom-right"));

        accumulate_speaker_quadrant_evidence(
            &mut evidence,
            &speakers,
            Some("B"),
            false,
            [None, Some(3.0), None, None],
        );
        let a_top_right = evidence["A"]["top-right"];
        let b_top_right = evidence["B"]["top-right"];
        assert_eq!(a_top_right.inactive_frames, 1);
        assert_eq!(b_top_right.active_frames, 1);
        assert_eq!(b_top_right.active_motion_sum, 3.0);
        assert_eq!(b_top_right.active_motion_hits, 1);
    }

    #[test]
    fn single_speaker_reference_inactive_intervals_supply_negative_baseline() {
        let speakers = vec!["PM".to_string()];
        let mut evidence = HashMap::new();

        for _ in 0..3 {
            accumulate_speaker_quadrant_evidence(
                &mut evidence,
                &speakers,
                Some("PM"),
                false,
                [Some(4.0), None, None, None],
            );
        }
        for _ in 0..3 {
            accumulate_speaker_quadrant_evidence(
                &mut evidence,
                &speakers,
                None,
                true,
                [Some(0.0), None, None, None],
            );
        }

        let pm_top_left = evidence["PM"]["top-left"];
        assert_eq!(pm_top_left.active_frames, 3);
        assert_eq!(pm_top_left.inactive_frames, 3);
        assert_eq!(speaker_quadrant_activity_score(&pm_top_left), Some(1.0));
    }

    #[test]
    fn overlapping_speech_is_not_misclassified_as_inactive() {
        let speakers = vec!["A".to_string(), "B".to_string()];
        let mut evidence = HashMap::new();

        accumulate_speaker_quadrant_evidence(
            &mut evidence,
            &speakers,
            None,
            false,
            [Some(4.0), Some(3.0), None, None],
        );

        assert!(evidence.is_empty());
    }

    #[test]
    fn speaker_quadrant_activity_score_uses_motion_hit_rates() {
        let evidence = SpeakerQuadrantEvidence {
            active_motion_sum: 120.0,
            active_motion_hits: 6,
            active_frames: 12,
            inactive_motion_sum: 12.0,
            inactive_motion_hits: 2,
            inactive_frames: 12,
            ..SpeakerQuadrantEvidence::default()
        };
        // (6/12) - (2/12) = 1/3. Raw pixel magnitude is diagnostic only.
        let score = speaker_quadrant_activity_score(&evidence).unwrap();
        assert!((score - (1.0 / 3.0)).abs() < 1e-9);

        let without_inactive_baseline = SpeakerQuadrantEvidence {
            active_motion_hits: 6,
            active_frames: 12,
            ..SpeakerQuadrantEvidence::default()
        };
        assert!(speaker_quadrant_activity_score(&without_inactive_baseline).is_none());
    }

    #[test]
    fn aperture_score_requires_both_speech_and_silence_samples() {
        let stats = SpeakerQuadrantEvidence {
            active_aperture_hits: 6, active_aperture_frames: 8,
            inactive_aperture_hits: 1, inactive_aperture_frames: 8,
            ..SpeakerQuadrantEvidence::default()
        };
        assert!((speaker_quadrant_aperture_score(&stats).unwrap() - 0.625).abs() < 1e-9);
        let no_silence = SpeakerQuadrantEvidence {
            active_aperture_hits: 6, active_aperture_frames: 8,
            ..SpeakerQuadrantEvidence::default()
        };
        assert!(speaker_quadrant_aperture_score(&no_silence).is_none());
    }

    #[test]
    fn overlapping_speech_does_not_supply_aperture_baseline() {
        let speakers = vec!["A".to_string(), "B".to_string()];
        let mut evidence = HashMap::new();
        accumulate_speaker_quadrant_aperture_evidence(
            &mut evidence, &speakers, None, false,
            [Some(0.02), Some(0.02), Some(0.02), Some(0.02)],
        );
        assert!(evidence.is_empty());
    }

    #[test]
    fn aperture_fallback_assigns_only_a_speaker_without_lip_motion_evidence() {
        let motion = |active: usize, inactive: usize| SpeakerQuadrantEvidence {
            active_motion_hits: active, active_frames: 12,
            inactive_motion_hits: inactive, inactive_frames: 12,
            ..SpeakerQuadrantEvidence::default()
        };
        let aperture = |active: usize, inactive: usize| SpeakerQuadrantEvidence {
            active_aperture_hits: active, active_aperture_frames: 12,
            inactive_aperture_hits: inactive, inactive_aperture_frames: 12,
            ..SpeakerQuadrantEvidence::default()
        };
        let mut evidence: HashMap<
            String,
            HashMap<&'static str, SpeakerQuadrantEvidence>,
        > = HashMap::new();
        evidence.insert("A".to_string(), [
            ("top-left", motion(1,1)), ("top-right", motion(1,1)),
            ("bottom-left", motion(1,1)), ("bottom-right", motion(9,1)),
        ].into_iter().collect());
        evidence.insert("B".to_string(), [
            ("top-left", motion(1,1)), ("top-right", motion(10,1)),
            ("bottom-left", motion(1,1)), ("bottom-right", motion(1,1)),
        ].into_iter().collect());
        evidence.insert("C".to_string(), [
            ("top-left", motion(1,1)), ("top-right", motion(1,1)),
            ("bottom-left", motion(1,1)), ("bottom-right", motion(1,1)),
        ].into_iter().collect());
        for (quadrant, active, inactive) in [
            ("top-left",2,2), ("top-right",1,4),
            ("bottom-left",10,2), ("bottom-right",2,4),
        ] {
            evidence.get_mut("C").unwrap().insert(quadrant, aperture(active,inactive));
        }
        evidence.insert("D".to_string(), [
            ("top-left", motion(11,1)), ("top-right", motion(1,1)),
            ("bottom-left", motion(1,1)), ("bottom-right", motion(1,1)),
        ].into_iter().collect());
        let assignments = assign_speaker_camera_quadrants(&evidence);
        assert_eq!(assignments.get("A"), Some(&"bottom-right"));
        assert_eq!(assignments.get("B"), Some(&"top-right"));
        assert_eq!(assignments.get("C"), Some(&"bottom-left"));
        assert_eq!(assignments.get("D"), Some(&"top-left"));
    }

    #[test]
    fn global_camera_assignment_resolves_a_greedy_quadrant_collision() {
        let evidence_for = |active_rate: f64, inactive_rate: f64| {
            SpeakerQuadrantEvidence {
                active_motion_sum: active_rate * 12.0,
                active_motion_hits: (active_rate * 12.0).round() as usize,
                active_frames: 12,
                inactive_motion_sum: inactive_rate * 12.0,
                inactive_motion_hits: (inactive_rate * 12.0).round() as usize,
                inactive_frames: 12,
                ..SpeakerQuadrantEvidence::default()
            }
        };
        let mut evidence = HashMap::new();
        evidence.insert(
            "A".to_string(),
            [
                ("top-left", evidence_for(0.10, 0.10)),
                ("top-right", evidence_for(0.10, 0.10)),
                ("bottom-left", evidence_for(0.10, 0.10)),
                ("bottom-right", evidence_for(0.90, 0.10)),
            ]
            .into_iter()
            .collect(),
        );
        evidence.insert(
            "B".to_string(),
            [
                ("top-left", evidence_for(0.10, 0.10)),
                ("top-right", evidence_for(0.80, 0.10)),
                ("bottom-left", evidence_for(0.10, 0.10)),
                ("bottom-right", evidence_for(0.10, 0.10)),
            ]
            .into_iter()
            .collect(),
        );
        // C has a slightly stronger local score in top-left, but D's evidence
        // for that camera is much stronger. The global solution must reserve
        // top-left for D and assign C to bottom-left.
        evidence.insert(
            "C".to_string(),
            [
                ("top-left", evidence_for(0.90, 0.10)),
                ("top-right", evidence_for(0.10, 0.10)),
                ("bottom-left", evidence_for(0.80, 0.10)),
                ("bottom-right", evidence_for(0.10, 0.10)),
            ]
            .into_iter()
            .collect(),
        );
        evidence.insert(
            "D".to_string(),
            [
                ("top-left", evidence_for(0.95, 0.10)),
                ("top-right", evidence_for(0.10, 0.10)),
                ("bottom-left", evidence_for(0.10, 0.10)),
                ("bottom-right", evidence_for(0.10, 0.10)),
            ]
            .into_iter()
            .collect(),
        );

        let assignments = assign_speaker_camera_quadrants(&evidence);
        assert_eq!(assignments.get("A"), Some(&"bottom-right"));
        assert_eq!(assignments.get("B"), Some(&"top-right"));
        assert_eq!(assignments.get("C"), Some(&"bottom-left"));
        assert_eq!(assignments.get("D"), Some(&"top-left"));
        assert_eq!(assignments.values().copied().collect::<std::collections::HashSet<_>>().len(), 4);
    }

    #[cfg(feature = "face-tracking")]
    #[test]
    fn primary_camera_face_ignores_transient_larger_false_tracks() {
        let mut tracks = HashMap::new();
        tracks.insert(
            11,
            FaceTrackSummary {
                total_area: 80.0 * 2_500.0,
                observations: (0..80).map(|i| (i as f64 * 0.25, 0.35)).collect(),
                quadrant_observations: [("bottom-left", 76)].into_iter().collect(),
                quadrant_area: [("bottom-left", 76.0 * 2_500.0)].into_iter().collect(),
                quadrant_centers: [("bottom-left", vec![(0.33, 0.81); 76])]
                    .into_iter()
                    .collect(),
            },
        );
        // A much larger but short-lived false detection cannot win by area.
        tracks.insert(
            22,
            FaceTrackSummary {
                total_area: 8.0 * 9_000.0,
                observations: (0..8).map(|i| (i as f64 * 0.25, 0.35)).collect(),
                quadrant_observations: [("bottom-left", 8)].into_iter().collect(),
                quadrant_area: [("bottom-left", 8.0 * 9_000.0)].into_iter().collect(),
                quadrant_centers: [("bottom-left", vec![(0.48, 0.94); 8])]
                    .into_iter()
                    .collect(),
            },
        );
        // A persistent track that spends most of its time in another quadrant
        // is rejected as a camera-position identity candidate.
        tracks.insert(
            33,
            FaceTrackSummary {
                total_area: 60.0 * 1_800.0,
                observations: (0..60).map(|i| (i as f64 * 0.25, 0.35)).collect(),
                quadrant_observations: [
                    ("bottom-left", 18),
                    ("top-left", 42),
                ].into_iter().collect(),
                quadrant_area: [
                    ("bottom-left", 18.0 * 1_800.0),
                    ("top-left", 42.0 * 1_800.0),
                ].into_iter().collect(),
                quadrant_centers: [
                    ("bottom-left", vec![(0.33, 0.81); 18]),
                    ("top-left", vec![(0.24, 0.29); 42]),
                ].into_iter().collect(),
            },
        );

        let selected = select_primary_face_tracks(&tracks, 20, 0.80);
        assert_eq!(selected.get("bottom-left"), Some(&11));
        assert!(!selected.contains_key("top-left"));
    }

    #[cfg(feature = "face-tracking")]
    #[test]
    fn primary_camera_face_rejects_tracks_that_hop_between_quadrants() {
        let mut tracks = HashMap::new();
        tracks.insert(
            7,
            FaceTrackSummary {
                total_area: 40.0 * 2_000.0,
                observations: (0..40).map(|i| (i as f64 * 0.25, 0.4)).collect(),
                quadrant_observations: [
                    ("top-left", 20),
                    ("bottom-left", 20),
                ].into_iter().collect(),
                quadrant_area: [
                    ("top-left", 20.0 * 2_000.0),
                    ("bottom-left", 20.0 * 2_000.0),
                ].into_iter().collect(),
                quadrant_centers: HashMap::new(),
            },
        );
        assert!(select_primary_face_tracks(&tracks, 15, 0.80).is_empty());
    }

    #[test]
    fn global_camera_assignment_leaves_a_weak_speaker_unassigned() {
        let evidence_for = |active_rate: f64, inactive_rate: f64| {
            SpeakerQuadrantEvidence {
                active_motion_sum: active_rate * 12.0,
                active_motion_hits: (active_rate * 12.0).round() as usize,
                active_frames: 12,
                inactive_motion_sum: inactive_rate * 12.0,
                inactive_motion_hits: (inactive_rate * 12.0).round() as usize,
                inactive_frames: 12,
                ..SpeakerQuadrantEvidence::default()
            }
        };
        let mut evidence = HashMap::new();
        evidence.insert(
            "weak".to_string(),
            [
                ("top-left", evidence_for(0.10, 0.30)),
                ("top-right", evidence_for(0.10, 0.20)),
                ("bottom-left", evidence_for(0.05, 0.20)),
                ("bottom-right", evidence_for(0.05, 0.20)),
            ].into_iter().collect(),
        );
        evidence.insert(
            "speaker_b".to_string(),
            [
                ("top-left", evidence_for(0.10, 0.10)),
                ("top-right", evidence_for(0.85, 0.10)),
                ("bottom-left", evidence_for(0.10, 0.10)),
                ("bottom-right", evidence_for(0.10, 0.10)),
            ].into_iter().collect(),
        );

        let assignments = assign_speaker_camera_quadrants(&evidence);
        assert!(!assignments.contains_key("weak"));
        assert_eq!(assignments.get("speaker_b"), Some(&"top-right"));
    }

    #[test]
    fn global_camera_assignment_requires_repeated_active_speech_evidence() {
        let mut evidence = HashMap::new();
        evidence.insert(
            "speaker_0".to_string(),
            [
                (
                    "top-left",
                    SpeakerQuadrantEvidence {
                        active_motion_sum: 12.0,
                        active_motion_hits: 2,
                        active_frames: 2,
                        inactive_motion_sum: 0.0,
                        inactive_motion_hits: 0,
                        inactive_frames: 10,
                        ..SpeakerQuadrantEvidence::default()
                    },
                ),
                (
                    "top-right",
                    SpeakerQuadrantEvidence {
                        active_motion_sum: 0.0,
                        active_motion_hits: 0,
                        active_frames: 2,
                        inactive_motion_sum: 0.0,
                        inactive_motion_hits: 0,
                        inactive_frames: 10,
                        ..SpeakerQuadrantEvidence::default()
                    },
                ),
            ]
            .into_iter()
            .collect(),
        );
        assert!(assign_speaker_camera_quadrants(&evidence).is_empty());
    }

    #[test]
    fn diarization_parser_sorts_and_validates_speaker_segments() {
        let json = r#"{"segments":[
            {"start":3.0,"end":4.5,"speaker":"speaker_1"},
            {"start":0.5,"end":2.0,"speaker":"speaker_0"}
        ]}"#;
        let parsed = parse_diarization_json(json, 5.0).unwrap();
        assert_eq!(parsed[0].speaker, "speaker_0");
        assert_eq!(parsed[1].speaker, "speaker_1");
        assert_eq!(speaker_at_time(&parsed, 1.0), Some("speaker_0"));
        assert_eq!(speaker_at_time(&parsed, 3.5), Some("speaker_1"));
        assert_eq!(speaker_at_time(&parsed, 2.5), None);
    }

    #[test]
    fn diarization_parser_rejects_malformed_timestamps_and_labels() {
        let invalid_time = r#"{"segments":[{"start":2.0,"end":1.0,"speaker":"speaker_0"}]}"#;
        let empty_label = r#"{"segments":[{"start":0.0,"end":1.0,"speaker":" "}]}"#;
        assert!(parse_diarization_json(invalid_time, 5.0).is_err());
        assert!(parse_diarization_json(empty_label, 5.0).is_err());
    }

    #[test]
    fn diarization_parser_clips_partial_segments_and_discards_segments_after_video_end() {
        let json = r#"{"segments":[
            {"start":6.1,"end":7.2,"speaker":"speaker_after"},
            {"start":4.5,"end":6.0,"speaker":"speaker_partial"},
            {"start":1.0,"end":2.0,"speaker":"speaker_inside"}
        ]}"#;
        let parsed = parse_diarization_json(json, 5.0).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].speaker, "speaker_inside");
        assert_eq!(parsed[1].speaker, "speaker_partial");
        assert_eq!(parsed[1].start, 4.5);
        assert_eq!(parsed[1].end, 5.0);
        assert_eq!(speaker_at_time(&parsed, 4.9), Some("speaker_partial"));
        assert_eq!(speaker_at_time(&parsed, 5.0), None);
    }

    #[test]
    fn diarization_parser_rejects_when_all_segments_are_after_video_end() {
        let json = r#"{"segments":[
            {"start":5.1,"end":6.0,"speaker":"speaker_0"}
        ]}"#;
        assert!(parse_diarization_json(json, 5.0).is_err());
    }
    #[test]
    fn overlapping_different_speaker_segments_are_ambiguous_for_single_face_crop() {
        let json = r#"{"segments":[
            {"start":0.0,"end":2.0,"speaker":"speaker_0"},
            {"start":1.0,"end":3.0,"speaker":"speaker_1"}
        ]}"#;
        let parsed = parse_diarization_json(json, 5.0).unwrap();
        assert_eq!(speaker_at_time(&parsed, 1.5), None);
        assert_eq!(speaker_at_time(&parsed, 2.5), Some("speaker_1"));
    }

    #[test]
    fn diarization_option_is_optional_and_parsed() {
        let options = parse_args(&[
            "video.mp4".to_string(),
            "--diarization".to_string(),
            "speakers.json".to_string(),
        ]).unwrap();
        assert_eq!(options.diarization, Some(PathBuf::from("speakers.json")));
        assert!(parse_args(&["video.mp4".to_string(), "--diarization".to_string()]).is_err());
    }

    #[test]
    fn scene_parser_reads_sorted_unique_ffmpeg_timestamps() {
        let log = "[Parsed_showinfo_1] n: 0 pts_time:5.000000 fmt=yuv420p\n[Parsed_showinfo_1] n: 1 pts_time:10.500000 fmt=yuv420p\n[Parsed_showinfo_1] n: 2 pts_time:5.000000 fmt=yuv420p\n";
        assert_eq!(parse_scene_times(log), vec![5.0, 10.5]);
    }

    #[test]
    fn scene_snapping_moves_nearby_edges_when_duration_stays_valid() {
        let candidates = vec![Candidate {
            start: 1.6,
            end: 7.4,
            score: 4.0,
            excerpt: "a useful clip".to_string(),
        }];
        let snapped = snap_candidates_to_scene_boundaries(candidates, &[2.0, 7.0], 5.0, 8.0, 20.0);
        assert_eq!(snapped.len(), 1);
        assert!((snapped[0].start - 2.0).abs() < 0.001);
        assert!((snapped[0].end - 7.0).abs() < 0.001);
        assert!(snapped[0].score > 4.0);
    }

    #[test]
    fn scene_snapping_keeps_original_range_when_it_breaks_duration_limits() {
        let candidates = vec![Candidate {
            start: 1.0,
            end: 6.0,
            score: 2.0,
            excerpt: "a useful clip".to_string(),
        }];
        let snapped = snap_candidates_to_scene_boundaries(candidates, &[1.8], 5.0, 5.5, 20.0);
        assert!((snapped[0].start - 1.0).abs() < 0.001);
        assert!((snapped[0].end - 6.0).abs() < 0.001);
    }

    #[test]
    fn scene_aware_flag_is_optional_and_off_by_default() {
        let default = parse_args(&["video.mp4".to_string()]).unwrap();
        assert!(!default.scene_aware);
        let enabled = parse_args(&["video.mp4".to_string(), "--scene-aware".to_string()]).unwrap();
        assert!(enabled.scene_aware);
    }

    #[test]
    fn language_option_accepts_english_and_swahili_only() {
        let english = parse_args(&[
            "video.mp4".to_string(),
            "--language".to_string(),
            "en".to_string(),
        ])
        .unwrap();
        assert_eq!(english.language, "en");

        let swahili = parse_args(&[
            "video.mp4".to_string(),
            "--language".to_string(),
            "sw".to_string(),
        ])
        .unwrap();
        assert_eq!(swahili.language, "sw");

        let unsupported = parse_args(&[
            "video.mp4".to_string(),
            "--language".to_string(),
            "fr".to_string(),
        ]);
        assert!(unsupported.is_err());
    }

    #[test]
    fn animated_caption_presets_generate_distinct_ass_effects() {
        let cues = vec![Cue { start: 0.0, end: 2.0, text: "Hello habari dunia".into() }];
        let pop = build_ass(&cues, 0.0, 2.0, "pop", 720, 1280, "");
        let typewriter = build_ass(&cues, 0.0, 2.0, "typewriter", 720, 1280, "");
        assert!(pop.contains("fscx125") && pop.contains("fscy125"));
        assert!(typewriter.contains("\\k"));
        assert!(pop.contains("habari") && typewriter.contains("dunia"));
    }

    #[test]
    fn ass_builder_writes_word_highlight_and_style() {
        let cues = vec![Cue {
            start: 1.0,
            end: 3.0,
            text: "Hello world".to_string(),
        }];
        let ass = build_ass(&cues, 0.0, 4.0, "punchy", 1080, 1920, "New product launch");
        assert!(ass.contains("Fontsize,"));
        assert!(ass.contains("62,"));
        assert!(ass.contains("PlayResX: 1080"));
        assert!(ass.contains("{\\kf"));
        assert!(ass.contains("Hello"));
        assert!(ass.contains("world"));
        assert!(ass.contains("Style: Hook"));
        assert!(ass.contains("New product launch"));
        assert!(ass.contains("Dialogue: 1,0:00:00.00,0:00:03.50,Hook"));
        let without_title = build_ass(&cues, 0.0, 4.0, "punchy", 1080, 1920, "");
        assert!(!without_title.contains("Dialogue: 1,"));
    }
    #[test]
    fn parses_silence_ranges_and_scores_audio_activity() {
        let log = "[silencedetect] silence_start: 1.000\n[silencedetect] silence_end: 3.000 | silence_duration: 2.000\n[silencedetect] silence_start: 8.000";
        let ranges = parse_silence_ranges(log, 10.0);
        assert_eq!(ranges, vec![(1.0, 3.0), (8.0, 10.0)]);
        assert!((audio_activity_ratio(0.0, 10.0, &ranges) - 0.6).abs() < 0.001);
        assert!(audio_activity_ratio(1.0, 3.0, &ranges).abs() < 0.001);
    }

    #[test]
    fn audio_activity_adjustment_is_bounded_and_reorders_equal_candidates() {
        let candidates = vec![
            Candidate { start: 0.0, end: 10.0, score: 20.0, excerpt: "active".into() },
            Candidate { start: 10.0, end: 20.0, score: 20.0, excerpt: "silent".into() },
        ];
        let ranked = apply_audio_activity_scores(candidates, &[(10.0, 20.0)]);
        assert!(ranked[0].score > ranked[1].score);
        assert!((ranked[0].score - 20.0).abs() <= 3.0);
        assert!((ranked[1].score - 20.0).abs() <= 3.0);
    }

    #[test]
    fn native_diarization_option_is_parsed_and_exclusive() {
        let enabled = parse_args(&["video.mp4".to_string(), "--diarization-auto".to_string()]).unwrap();
        assert!(enabled.diarization_auto);
        assert!(parse_args(&[
            "video.mp4".to_string(),
            "--diarization-auto".to_string(),
            "--diarization".to_string(),
            "segments.json".to_string(),
        ]).is_err());
    }

    #[test]
    fn packaged_speech_assets_are_discovered_beside_the_executable() {
        let root = env::temp_dir().join(format!("rustklap-speech-assets-{}", std::process::id()));
        let runtime = root.join("speech-runtime");
        let models = root.join("models");
        fs::create_dir_all(&runtime).unwrap();
        fs::create_dir_all(&models).unwrap();
        let executable = root.join("RustKlap.exe");
        let whisper = runtime.join("whisper-cli.exe");
        let model = models.join("ggml-tiny.bin");
        fs::write(&executable, b"test executable").unwrap();
        fs::write(&whisper, b"test runtime").unwrap();
        fs::write(&model, b"test model").unwrap();

        assert_eq!(packaged_whisper_cli_for(&executable, "whisper-cli.exe"), Some(whisper.clone()));
        assert_eq!(packaged_whisper_model_for(&executable), Some(model.clone()));

        fs::remove_file(&whisper).unwrap();
        fs::remove_file(&model).unwrap();
        assert_eq!(packaged_whisper_cli_for(&executable, "whisper-cli.exe"), None);
        assert_eq!(packaged_whisper_model_for(&executable), None);
        fs::remove_dir_all(root).unwrap();
    }

}

