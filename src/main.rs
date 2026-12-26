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

mod server;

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
}

#[derive(Clone, Copy)]
struct RenderSettings<'a> {
    caption_style: &'a str,
    focus_x: f64,
    quality: &'a str,
    aspect_ratio: &'a str,
    hook_title: &'a str,
    face_tracking: bool,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("\nRustKlap error: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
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
                .or_else(|| env::var_os("RUSTKLAP_WHISPER_MODEL").map(PathBuf::from));
            let Some(model_path) = model else {
                return Err("No transcript supplied. Provide --transcript video.srt, or set --whisper-model / RUSTKLAP_WHISPER_MODEL to enable local Whisper transcription.".into());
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
        face_tracking: options.face_tracking,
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
        .args(["-hide_banner", "-nostats", "-loglevel", "info", "-i"])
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
    };

    let mut index = 1;
    while index < args.len() {
        let flag = &args[index];
        if flag == "--editable" {
            options.keep_editable = true;
            index += 1;
            continue;
        }
        if flag == "--face-tracking" {
            options.face_tracking = true;
            index += 1;
            continue;
        }
        if flag == "--scene-aware" {
            options.scene_aware = true;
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
            _ => return Err(format!("Unknown option: {flag}").into()),
        }
        index += 2;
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
    if !matches!(options.caption_style.as_str(), "classic" | "punchy" | "clean") {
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

fn check_dependencies() -> Result<(), Box<dyn Error>> {
    for binary in ["ffmpeg", "ffprobe"] {
        match Command::new(binary).arg("-version").output() {
            Ok(output) if output.status.success() => println!("[OK] {binary}"),
            _ => println!("[MISSING] {binary} — install FFmpeg and add it to PATH"),
        }
    }
    match Command::new("whisper-cli")
        .arg("--help")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        Ok(_) => println!("[OK] whisper-cli (optional; requires a compatible model file)"),
        Err(_) => {
            println!("[OPTIONAL] whisper-cli not found; use an existing SRT transcript instead")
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
    check_binary("whisper-cli")?;

    let wav_path = output.join("rustklap-audio-16k.wav");
    let audio = Command::new("ffmpeg")
        .args(["-y", "-i"])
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
    let result = Command::new("whisper-cli")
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
    let Some((_, last_center)) = samples.last() else {
        return "(iw-ow)/2".to_string();
    };
    let mut expression = crop_x_for_center(*last_center);
    for index in (0..samples.len().saturating_sub(1)).rev() {
        let (start_time, start_center) = samples[index];
        let (end_time, end_center) = samples[index + 1];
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
fn face_tracking_crop_expression(
    input: &Path,
    candidate: &Candidate,
    output: &Path,
    index: usize,
) -> Result<Option<String>, Box<dyn Error>> {
    use rsface::detector::{Detector, DetectorConfig};
    use rsface::haar::bundled::bundled_frontalface_cascade;
    use rsface::image::codec::read_pgm;
    use rsface::tracker::{FaceTracker, TrackerConfig};
    use std::collections::HashMap;

    #[derive(Default)]
    struct TrackSummary {
        total_area: f64,
        observations: Vec<(f64, f64)>,
    }

    const SAMPLE_INTERVAL: f64 = 2.0;
    let frame_dir = output.join(format!(".rustklap-face-scan-{index:02}"));
    if frame_dir.exists() {
        fs::remove_dir_all(&frame_dir)?;
    }
    fs::create_dir_all(&frame_dir)?;
    let frame_pattern = frame_dir.join("frame_%05d.pgm");
    let duration = candidate.end - candidate.start;
    let extraction = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-ss"])
        .arg(format!("{:.3}", candidate.start))
        .arg("-i")
        .arg(input)
        .arg("-t")
        .arg(format!("{duration:.3}"))
        .args([
            "-vf",
            "fps=1/2,scale=480:-2:flags=area,format=gray",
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
            "FFmpeg could not extract face-tracking frames: {}",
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

    let detector = Detector::new(
        bundled_frontalface_cascade(),
        DetectorConfig::fast()
            .with_min_size(24)
            .with_min_neighbors(2)
            .with_equalize_hist(true),
    );
    let mut tracker = FaceTracker::new(TrackerConfig {
        max_age: 2,
        ..TrackerConfig::default()
    });
    let mut track_summaries: HashMap<u32, TrackSummary> = HashMap::new();

    for (frame_index, frame_path) in frames.iter().enumerate() {
        let mut frame_file = File::open(frame_path)?;
        let frame = read_pgm(&mut frame_file)?;
        if frame.width() == 0 {
            continue;
        }
        let sample_width = frame.width() as f64;
        let detections = detector.detect(&frame);
        let tracked = tracker.update(&detections);
        let timestamp = frame_index as f64 * SAMPLE_INTERVAL;
        for face in tracked {
            let area = face.rect.area();
            if area < 400 {
                continue;
            }
            let center = face.rect.center().0 as f64 / sample_width;
            let summary = track_summaries.entry(face.id).or_default();
            summary.total_area += area as f64;
            summary.observations.push((timestamp, center.clamp(0.0, 1.0)));
        }
    }
    let _ = fs::remove_dir_all(&frame_dir);

    // A single isolated box is not a track. Require a face to survive at
    // least one consecutive sample association before it can steer framing.
    let Some((_, summary)) = track_summaries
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
            "[face-tracking] No persistent face was detected in clip {index:02}; using manual crop focus."
        );
        return Ok(None);
    };

    let mut observations = summary.observations;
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
    eprintln!(
        "[face-tracking] Using the dominant face track for clip {index:02} ({} sampled positions).",
        smoothed.len()
    );
    Ok(Some(build_crop_x_expression(&smoothed)))
}

#[cfg(not(feature = "face-tracking"))]
fn face_tracking_crop_expression(
    _input: &Path,
    _candidate: &Candidate,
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
        face_tracking_crop_expression(input, candidate, output, index)?
            .unwrap_or_else(|| format!("(iw-ow)*{:.2}/100", settings.focus_x))
    } else {
        format!("(iw-ow)*{:.2}/100", settings.focus_x)
    };
    let crop_filter = format!(
        "scale={width}:{height}:force_original_aspect_ratio=increase,crop={width}:{height}:x='{crop_x}':y='(ih-oh)/2',setsar=1"
    );
    let subtitle_filter = format!("subtitles={ass_name}");
    let duration = candidate.end - candidate.start;

    let result = if keep_editable {
        // Keep a clean, uncropped source segment for reframing and transcript
        // edits in the browser studio. The uploaded full source is still deleted.
        let base_name = format!("base_{index:02}.mp4");
        let base_result = Command::new("ffmpeg")
            .current_dir(output)
            .args(["-hide_banner", "-loglevel", "warning", "-y", "-ss"])
            .arg(format!("{:.3}", candidate.start))
            .arg("-i")
            .arg(input)
            .arg("-t")
            .arg(format!("{duration:.3}"))
            .arg("-vf")
            .arg("setsar=1")
            .args([
                "-r",
                "30",
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-crf",
                "24",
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
            .args(["-hide_banner", "-loglevel", "warning", "-y", "-i"])
            .arg(&base_name)
            .arg("-vf")
            .arg(&final_filter)
            .args([
                "-r",
                "30",
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-crf",
                "24",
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
            .args(["-hide_banner", "-loglevel", "warning", "-y", "-ss"])
            .arg(format!("{:.3}", candidate.start))
            .arg("-i")
            .arg(input)
            .arg("-t")
            .arg(format!("{duration:.3}"))
            .arg("-vf")
            .arg(filter)
            .args([
                "-r",
                "30",
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-crf",
                "24",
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
            karaoke.push_str(&format!("{{\\kf{duration}}}{}", ass_escape(word)));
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
  --whisper-model <model>     Transcribe locally with whisper.cpp (optional)
  --language <en|sw>          Whisper language: English (default) or Kiswahili
  --count <n>                 Number of clips (default: 5, max: 30)
  --min-seconds <n>           Minimum clip length (default: 25)
  --max-seconds <n>           Maximum clip length (default: 55, max: 180)
  --caption-style <name>      classic, punchy or clean word-highlighting captions
  --focus-x <0-100>           Manual horizontal crop focus (default: 50)
  --quality <name>            light (720p, default) or standard (1080p)
  --aspect-ratio <ratio>       9:16, 1:1, 4:5 or 16:9 (default: 9:16)
  --prompt <text>              Boost windows with matching transcript keywords
  --hook-title <text>          Add a title overlay during the opening 3.5 seconds
  --feedback-file <path>       Apply local good/bad clip feedback after 2+ of each
  --face-tracking              Track a dominant face for automatic crop framing (CPU-heavy)
  --scene-aware                Scan at 2 fps and snap nearby clip edges to scene cuts
  --editable                  Keep clean intermediates for later edits

EXAMPLE:
  rustklap "talk.mp4" --transcript "talk.srt" --count 5 --out "shorts"
  rustklap "talk.mp4" --whisper-model "models/ggml-base.en.bin" --language en --out "shorts"
  rustklap "hotuba.mp4" --whisper-model "models/ggml-base.bin" --language sw --out "clips"

REQUIREMENTS:
  FFmpeg + ffprobe on PATH. whisper-cli and a compatible model are optional.

NOTES:
  Selection uses transcript heuristics, not a trained recommendation model.
  --focus-x sets manual crop; --face-tracking optionally follows the largest detected face.
  Face tracking is experimental and does not identify the active speaker.
  --quality light reduces pixel count for lower-resource computers.
  --aspect-ratio selects the output layout; 16:9 light uses 1280×720.
  --prompt uses keyword overlap only; it is not semantic AI.
  --hook-title is a visual opening overlay; it does not alter the transcript.
  --language applies to local Whisper only; Kiswahili needs a multilingual model (not *.en.bin).
  --feedback-file applies a lightweight local keyword ranker after 2 good and 2 poor ratings.
  --face-tracking follows a dominant detected face; it is not speaker recognition.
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
}

