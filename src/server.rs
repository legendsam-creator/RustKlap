use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const PAGE: &str = include_str!("../web/index.html");
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_TRANSCRIPT_BYTES: u64 = 10 * 1024 * 1024;
const MAX_VIDEO_BYTES: u64 = 20 * 1024 * 1024 * 1024;

pub fn serve(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut port: u16 = 8787;
    let mut data_dir = PathBuf::from("rustklap-data");
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--port" => {
                index += 1;
                port = args.get(index).ok_or("Missing value after --port")?.parse()?;
            }
            "--data" => {
                index += 1;
                data_dir = PathBuf::from(args.get(index).ok_or("Missing value after --data")?);
            }
            other => return Err(format!("Unknown serve option: {other}").into()),
        }
        index += 1;
    }

    let data_dir = if data_dir.is_absolute() {
        data_dir
    } else {
        std::env::current_dir()?.join(data_dir)
    };
    fs::create_dir_all(data_dir.join("incoming"))?;
    fs::create_dir_all(data_dir.join("jobs"))?;

    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let address = listener.local_addr()?;
    println!("RustKlap local studio is running at http://127.0.0.1:{}", address.port());
    println!("Media stays on this computer. Press Ctrl+C to stop.");
    println!("Data directory: {}", data_dir.display());

    // One local user and one render at a time keeps memory and CPU use predictable.
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                if let Err(error) = handle_connection(stream, &data_dir, address.port()) {
                    eprintln!("Request failed: {error}");
                }
            }
            Err(error) => eprintln!("Connection failed: {error}"),
        }
    }
    Ok(())
}

fn handle_connection(
    stream: TcpStream,
    data_dir: &Path,
    port: u16,
) -> Result<(), Box<dyn std::error::Error>> {
    stream.set_read_timeout(Some(std::time::Duration::from_secs(900)))?;
    stream.set_write_timeout(Some(std::time::Duration::from_secs(900)))?;
    let mut reader = BufReader::new(stream);

    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    if request_line.trim().is_empty() {
        return Ok(());
    }
    let mut request_parts = request_line.split_whitespace();
    let method = request_parts.next().unwrap_or("");
    let target = request_parts.next().unwrap_or("/");
    let mut headers = HashMap::new();
    let mut header_bytes = request_line.len();

    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            return Ok(());
        }
        header_bytes += read;
        if header_bytes > MAX_HEADER_BYTES {
            write_json(&mut reader, 431, "{\"error\":\"Request headers are too large\"}")?;
            return Ok(());
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((key, value)) = line.split_once(':') {
            headers.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }

    let host = headers.get("host").map(String::as_str).unwrap_or("");
    let expected_ip_host = format!("127.0.0.1:{port}");
    let expected_localhost_host = format!("localhost:{port}");
    if host != expected_ip_host.as_str() && host != expected_localhost_host.as_str() {
        write_json(&mut reader, 403, "{\"error\":\"Only local browser requests are allowed\"}")?;
        return Ok(());
    }

    if let Some(origin) = headers.get("origin") {
        let allowed_a = format!("http://127.0.0.1:{port}");
        let allowed_b = format!("http://localhost:{port}");
        if origin != &allowed_a && origin != &allowed_b {
            write_json(&mut reader, 403, "{\"error\":\"Cross-origin requests are not allowed\"}")?;
            return Ok(());
        }
    }

    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let params = parse_query(query);
    let content_length = headers
        .get("content-length")
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);

    match (method, path) {
        ("GET", "/") => write_response(
            reader.get_mut(),
            200,
            "text/html; charset=utf-8",
            PAGE.as_bytes(),
        )?,
        ("GET", "/api/health") => {
            let ffmpeg = command_available("ffmpeg");
            let ffprobe = command_available("ffprobe");
            let whisper = command_available("whisper-cli");
            let body = format!(
                "{{\"ok\":true,\"ffmpeg\":{},\"ffprobe\":{},\"whisper\":{},\"localOnly\":true}}",
                ffmpeg, ffprobe, whisper
            );
            write_json(&mut reader, 200, &body)?;
        }
        ("GET", "/api/jobs") => {
            match saved_jobs_json(data_dir) {
                Ok(body) => write_json(&mut reader, 200, &body)?,
                Err(error) => write_json(
                    &mut reader,
                    500,
                    &format!("{{\"error\":\"Could not list saved sessions\",\"details\":\"{}\"}}", json_escape(&error.to_string())),
                )?,
            }
        }
        ("POST", "/api/jobs/delete") => {
            if content_length != 0 {
                write_json(&mut reader, 400, "{\"error\":\"Session deletion does not accept a request body\"}")?;
                return Ok(());
            }
            let Some(job) = params.get("job").filter(|value| safe_id(value)) else {
                write_json(&mut reader, 400, "{\"error\":\"A valid job ID is required\"}")?;
                return Ok(());
            };
            let job_path = data_dir.join("jobs").join(job);
            match fs::symlink_metadata(&job_path) {
                Ok(metadata) if metadata.file_type().is_dir() => {}
                Ok(_) => {
                    write_json(&mut reader, 400, "{\"error\":\"The selected session path is not a directory\"}")?;
                    return Ok(());
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    write_json(&mut reader, 404, "{\"error\":\"The selected session was not found\"}")?;
                    return Ok(());
                }
                Err(error) => {
                    write_json(&mut reader, 500, &format!(
                        "{{\"error\":\"Could not inspect the selected session\",\"details\":\"{}\"}}",
                        json_escape(&error.to_string())
                    ))?;
                    return Ok(());
                }
            }
            match fs::remove_dir_all(&job_path) {
                Ok(()) => write_json(&mut reader, 200, &format!(
                    "{{\"ok\":true,\"job\":\"{}\"}}",
                    json_escape(job)
                ))?,
                Err(error) => write_json(&mut reader, 500, &format!(
                    "{{\"error\":\"Could not delete the selected session\",\"details\":\"{}\"}}",
                    json_escape(&error.to_string())
                ))?,
            }
        }
        ("POST", "/api/feedback") => {
            let Some(job) = params.get("job").filter(|value| safe_id(value)) else {
                write_json(&mut reader, 400, "{\"error\":\"A valid job ID is required\"}")?;
                return Ok(());
            };
            let Some(clip_name) = params.get("clip").map(String::as_str) else {
                write_json(&mut reader, 400, "{\"error\":\"A clip name is required\"}")?;
                return Ok(());
            };
            let Some(index) = clip_index_from_name(clip_name) else {
                write_json(&mut reader, 400, "{\"error\":\"Only original clip_01.mp4 style names can be rated\"}")?;
                return Ok(());
            };
            let rating = params.get("rating").map(String::as_str).unwrap_or("");
            let positive = match rating {
                "good" => true,
                "bad" => false,
                _ => {
                    write_json(&mut reader, 400, "{\"error\":\"Rating must be good or bad\"}")?;
                    return Ok(());
                }
            };
            let job_dir = data_dir.join("jobs").join(job);
            if !job_dir.join(clip_name).is_file() {
                write_json(&mut reader, 404, "{\"error\":\"The selected clip does not exist\"}")?;
                return Ok(());
            }
            let manifest = read_manifest(&job_dir.join("manifest.csv"));
            let Some((_, _, _, excerpt)) = manifest.get(clip_name) else {
                write_json(&mut reader, 422, "{\"error\":\"This clip has no transcript excerpt to learn from\"}")?;
                return Ok(());
            };
            if excerpt.trim().is_empty() {
                write_json(&mut reader, 422, "{\"error\":\"This clip has no transcript excerpt to learn from\"}")?;
                return Ok(());
            }

            let record_id = format!("{job}-clip-{index:02}");
            let record = rustklap::encode_feedback_record(&record_id, positive, excerpt);
            let preferences_dir = data_dir.join("preferences");
            fs::create_dir_all(&preferences_dir)?;
            let feedback_path = preferences_dir.join("feedback.tsv");
            let existing = fs::read_to_string(&feedback_path).unwrap_or_default();
            let updated = replace_feedback_record(&existing, &record_id, &record);
            fs::write(&feedback_path, &updated)?;
            let example_count = rustklap::parse_feedback_records(&updated).len();
            let good_count = rustklap::parse_feedback_records(&updated)
                .iter()
                .filter(|example| example.positive)
                .count();
            let bad_count = example_count - good_count;
            let body = format!(
                "{{\"ok\":true,\"rating\":\"{}\",\"examples\":{},\"positive_examples\":{},\"negative_examples\":{},\"learning_active\":{}}}",
                rating,
                example_count,
                good_count,
                bad_count,
                good_count >= 2 && bad_count >= 2
            );
            write_json(&mut reader, 200, &body)?;
        }
        ("POST", "/api/transcript") => {
            if content_length == 0 || content_length > MAX_TRANSCRIPT_BYTES {
                write_json(&mut reader, 413, "{\"error\":\"Transcript must be between 1 byte and 10 MB\"}")?;
                return Ok(());
            }
            let Some(job) = params.get("job").filter(|value| safe_id(value)) else {
                write_json(&mut reader, 400, "{\"error\":\"A valid job ID is required\"}")?;
                return Ok(());
            };
            let mut body = Vec::with_capacity(content_length as usize);
            let copied = (&mut reader)
                .take(content_length)
                .read_to_end(&mut body)?;
            if copied as u64 != content_length {
                write_json(&mut reader, 400, "{\"error\":\"Transcript upload ended unexpectedly\"}")?;
                return Ok(());
            }
            let text = String::from_utf8(body)?;
            if rustklap::parse_srt(&text).is_empty() {
                write_json(&mut reader, 422, "{\"error\":\"The uploaded file does not contain valid SRT subtitle cues\"}")?;
                return Ok(());
            }
            let transcript_dir = data_dir.join("incoming");
            fs::create_dir_all(&transcript_dir)?;
            fs::write(transcript_dir.join(format!("{job}.srt")), text)?;
            write_json(&mut reader, 200, "{\"ok\":true,\"message\":\"Transcript received\"}")?;
        }
        ("POST", "/api/process") => {
            if content_length == 0 || content_length > MAX_VIDEO_BYTES {
                write_json(&mut reader, 413, "{\"error\":\"Video must be between 1 byte and 20 GB\"}")?;
                return Ok(());
            }
            let Some(job) = params.get("job").filter(|value| safe_id(value)) else {
                write_json(&mut reader, 400, "{\"error\":\"A valid job ID is required\"}")?;
                return Ok(());
            };
            let filename = params.get("filename").map(String::as_str).unwrap_or("video.mp4");
            let Some(extension) = allowed_video_extension(filename) else {
                write_json(&mut reader, 415, "{\"error\":\"Supported video formats: MP4, MOV, MKV, WEBM, AVI, M4V\"}")?;
                return Ok(());
            };

            let incoming = data_dir.join("incoming");
            let output_dir = data_dir.join("jobs").join(job);
            let input_path = incoming.join(format!("{job}.{extension}"));
            let transcript_path = incoming.join(format!("{job}.srt"));
            if output_dir.exists() {
                write_json(&mut reader, 409, "{\"error\":\"This job ID has already been used. Start a new job.\"}")?;
                return Ok(());
            }
            fs::create_dir_all(&incoming)?;
            fs::create_dir_all(&output_dir)?;

            let mut file = File::create(&input_path)?;
            let copied = {
                let mut limited = (&mut reader).take(content_length);
                io::copy(&mut limited, &mut file)?
            };
            file.flush()?;
            drop(file);
            if copied != content_length {
                let _ = fs::remove_file(&input_path);
                let _ = fs::remove_dir_all(&output_dir);
                write_json(&mut reader, 400, "{\"error\":\"Video upload ended unexpectedly\"}")?;
                return Ok(());
            }

            let count = query_number(&params, "count", 5usize, 1, 30);
            let min_seconds = query_float(&params, "min_seconds", 25.0, 5.0, 180.0);
            let max_seconds = query_float(&params, "max_seconds", 55.0, min_seconds, 180.0);
            let focus_x = query_float(&params, "focus_x", 50.0, 0.0, 100.0);
            let caption_style = params
                .get("caption_style")
                .map(String::as_str)
                .unwrap_or("classic");
            let quality = params
                .get("quality")
                .map(|value| value.to_ascii_lowercase())
                .unwrap_or_else(|| "light".to_string());
            let quality = if quality == "standard" { "standard" } else { "light" };
            let aspect_ratio = params
                .get("aspect_ratio")
                .map(String::as_str)
                .unwrap_or("9:16");
            let prompt = params
                .get("prompt")
                .map(String::as_str)
                .unwrap_or("")
                .trim();
            let face_tracking = params
                .get("face_tracking")
                .map(|value| value == "true")
                .unwrap_or(false);
            let scene_aware = params
                .get("scene_aware")
                .map(|value| value == "true")
                .unwrap_or(false);
            let diarization_engine = params.get("diarization_engine").map(String::as_str).unwrap_or("").trim();
            let diarization_auto = params.get("diarization_auto").map(|value| value == "true").unwrap_or(false);
            if diarization_auto && !diarization_engine.is_empty() {
                let _ = fs::remove_file(&input_path);
                let _ = fs::remove_dir_all(&output_dir);
                write_json(&mut reader, 400, r#"{"error":"Choose built-in diarization or the external adapter, not both"}"#)?;
                return Ok(());
            }
            if diarization_engine.chars().count() > 1024 {
                let _ = fs::remove_file(&input_path);
                let _ = fs::remove_dir_all(&output_dir);
                write_json(&mut reader, 400, "{\"error\":\"Diarization engine path is too long\"}")?;
                return Ok(());
            }
            let language = params.get("language").map(String::as_str).unwrap_or("en");
            let hook_title = params
                .get("hook_title")
                .map(|value| value.split_whitespace().collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
            if !matches!(language, "en" | "sw") {
                let _ = fs::remove_file(&input_path);
                let _ = fs::remove_dir_all(&output_dir);
                write_json(&mut reader, 400, "{\"error\":\"Language must be en (English) or sw (Kiswahili)\"}")?;
                return Ok(());
            }
            if hook_title.chars().count() > 100 {
                let _ = fs::remove_file(&input_path);
                let _ = fs::remove_dir_all(&output_dir);
                write_json(&mut reader, 400, "{\"error\":\"Opening title must be 100 characters or fewer\"}")?;
                return Ok(());
            }
            if prompt.chars().count() > 200 {
                let _ = fs::remove_file(&input_path);
                let _ = fs::remove_dir_all(&output_dir);
                write_json(&mut reader, 400, "{\"error\":\"Topic prompt must be 200 characters or fewer\"}")?;
                return Ok(());
            }
            if !matches!(aspect_ratio, "9:16" | "1:1" | "4:5" | "16:9") {
                let _ = fs::remove_file(&input_path);
                let _ = fs::remove_dir_all(&output_dir);
                write_json(&mut reader, 400, "{\"error\":\"Aspect ratio must be 9:16, 1:1, 4:5 or 16:9\"}")?;
                return Ok(());
            }
            if max_seconds < min_seconds {
                let _ = fs::remove_file(&input_path);
                let _ = fs::remove_dir_all(&output_dir);
                write_json(&mut reader, 400, "{\"error\":\"Maximum clip length must be greater than or equal to the minimum\"}")?;
                return Ok(());
            }

            let executable = std::env::current_exe()?;
            let mut command = Command::new(executable);
            command
                .arg(&input_path)
                .arg("--out")
                .arg(&output_dir)
                .arg("--count")
                .arg(count.to_string())
                .arg("--min-seconds")
                .arg(format!("{min_seconds:.1}"))
                .arg("--max-seconds")
                .arg(format!("{max_seconds:.1}"))
                .arg("--caption-style")
                .arg(caption_style)
                .arg("--focus-x")
                .arg(format!("{focus_x:.1}"))
                .arg("--quality")
                .arg(quality)
                .arg("--aspect-ratio")
                .arg(aspect_ratio)
                .arg("--language")
                .arg(language)
                .arg("--editable");
            if !prompt.is_empty() {
                command.arg("--prompt").arg(prompt);
            }
            if !hook_title.is_empty() {
                command.arg("--hook-title").arg(&hook_title);
            }
            if face_tracking {
                command.arg("--face-tracking");
            }
            if diarization_auto {
                command.arg("--diarization-auto");
            } else if !diarization_engine.is_empty() {
                command.arg("--diarization-engine").arg(diarization_engine);
            }
            if scene_aware {
                command.arg("--scene-aware");
            }
            let feedback_path = data_dir.join("preferences").join("feedback.tsv");
            if feedback_path.is_file() {
                command.arg("--feedback-file").arg(&feedback_path);
            }
            if transcript_path.is_file() {
                command.arg("--transcript").arg(&transcript_path);
            } else if let Some(model) = params.get("whisper_model").filter(|value| !value.trim().is_empty()) {
                command.arg("--whisper-model").arg(model);
            }
            let result = command.stdout(Stdio::piped()).stderr(Stdio::piped()).output();

            let _ = fs::remove_file(&input_path);
            let _ = fs::remove_file(&transcript_path);

            match result {
                Ok(output) if output.status.success() => {
                    let manifest = read_manifest(&output_dir.join("manifest.csv"));
                    let mut clips = Vec::new();
                    for entry in fs::read_dir(&output_dir)? {
                        let entry = entry?;
                        let path = entry.path();
                        if path.extension().and_then(|ext| ext.to_str()) == Some("mp4") {
                            if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
                                if !name.starts_with("clip_") || name.contains("_edit_") {
                                    continue;
                                }
                                if safe_filename(name) {
                                    let metadata = manifest
                                        .get(name)
                                        .map(|(start, end, score, excerpt)| {
                                            format!(
                                                ",\"start_seconds\":{start:.3},\"end_seconds\":{end:.3},\"score\":{score:.2},\"excerpt\":\"{}\"" ,
                                                json_escape(excerpt)
                                            )
                                        })
                                        .unwrap_or_default();
                                    clips.push(format!(
                                        "{{\"name\":\"{}\",\"url\":\"/media/{}/{}\"{metadata}}}",
                                        json_escape(name),
                                        job,
                                        name
                                    ));
                                }
                            }
                        }
                    }
                    clips.sort();
                    let body = format!(
                        "{{\"ok\":true,\"job\":\"{}\",\"aspect_ratio\":\"{}\",\"language\":\"{}\",\"prompt_applied\":{},\"face_tracking_requested\":{},\"manifest_url\":\"/media/{}/manifest.csv\",\"clips\":[{}],\"message\":\"Rendered {} clips\"}}",
                        job,
                        aspect_ratio,
                        language,
                        !prompt.is_empty(),
                        face_tracking,
                        job,
                        clips.join(","),
                        clips.len()
                    );
                    write_json(&mut reader, 200, &body)?;
                }
                Ok(output) => {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    let stdout = String::from_utf8_lossy(&output.stdout);
                    let details = if stderr.trim().is_empty() { stdout } else { stderr };
                    let details: String = details.chars().take(2500).collect();
                    let body = format!(
                        "{{\"error\":\"Video processing failed\",\"details\":\"{}\"}}",
                        json_escape(&details)
                    );
                    let _ = fs::remove_dir_all(&output_dir);
                    write_json(&mut reader, 422, &body)?;
                }
                Err(error) => {
                    let _ = fs::remove_dir_all(&output_dir);
                    let body = format!("{{\"error\":\"Could not start video processor: {}\"}}", json_escape(&error.to_string()));
                    write_json(&mut reader, 500, &body)?;
                }
            }
        }
        ("POST", "/api/edit") => {
            if content_length == 0 || content_length > MAX_TRANSCRIPT_BYTES {
                write_json(&mut reader, 413, "{\"error\":\"Edited SRT must be between 1 byte and 10 MB\"}")?;
                return Ok(());
            }
            let Some(job) = params.get("job").filter(|value| safe_id(value)) else {
                write_json(&mut reader, 400, "{\"error\":\"A valid job ID is required\"}")?;
                return Ok(());
            };
            let Some(clip_name) = params.get("clip").map(String::as_str) else {
                write_json(&mut reader, 400, "{\"error\":\"A source clip name is required\"}")?;
                return Ok(());
            };
            let Some(index) = clip_index_from_name(clip_name) else {
                write_json(&mut reader, 400, "{\"error\":\"Only original clip_01.mp4 style names can be edited\"}")?;
                return Ok(());
            };
            let caption_style = params
                .get("caption_style")
                .map(String::as_str)
                .unwrap_or("classic");
            if !matches!(caption_style, "classic" | "punchy" | "clean" | "pop" | "typewriter") {
                write_json(&mut reader, 400, "{\"error\":\"Caption style must be classic, punchy, clean, pop or typewriter\"}")?;
                return Ok(());
            }
            let aspect_ratio = params
                .get("aspect_ratio")
                .map(String::as_str)
                .unwrap_or("9:16");
            if !matches!(aspect_ratio, "9:16" | "1:1" | "4:5" | "16:9") {
                write_json(&mut reader, 400, "{\"error\":\"Aspect ratio must be 9:16, 1:1, 4:5 or 16:9\"}")?;
                return Ok(());
            }
            let quality = params.get("quality").map(String::as_str).unwrap_or("light");
            if !matches!(quality, "light" | "standard") {
                write_json(&mut reader, 400, "{\"error\":\"Quality must be light or standard\"}")?;
                return Ok(());
            }
            let focus_x = query_float(&params, "focus_x", 50.0, 0.0, 100.0);
            let hook_title = params
                .get("hook_title")
                .map(|value| value.split_whitespace().collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
            if hook_title.chars().count() > 100 {
                write_json(&mut reader, 400, "{\"error\":\"Opening title must be 100 characters or fewer\"}")?;
                return Ok(());
            }

            let output_dir = data_dir.join("jobs").join(job);
            let base_path = output_dir.join(format!("base_{index:02}.mp4"));
            if !base_path.is_file() {
                write_json(&mut reader, 404, "{\"error\":\"The editable source clip was not found. Re-run the original job with the current RustKlap studio.\"}")?;
                return Ok(());
            }

            let mut body = Vec::with_capacity(content_length as usize);
            let copied = (&mut reader)
                .take(content_length)
                .read_to_end(&mut body)?;
            if copied as u64 != content_length {
                write_json(&mut reader, 400, "{\"error\":\"Transcript edit ended unexpectedly\"}")?;
                return Ok(());
            }
            let transcript = match String::from_utf8(body) {
                Ok(value) => value,
                Err(_) => {
                    write_json(&mut reader, 400, "{\"error\":\"Edited transcript must be UTF-8 text\"}")?;
                    return Ok(());
                }
            };
            let cues = rustklap::parse_srt(&transcript);
            if cues.is_empty() {
                write_json(&mut reader, 422, "{\"error\":\"The edited transcript contains no valid SRT cues\"}")?;
                return Ok(());
            }

            let source_duration = match super::probe_duration(&base_path) {
                Ok(duration) => duration,
                Err(error) => {
                    write_json(&mut reader, 500, &format!(
                        "{{\"error\":\"Could not inspect editable clip\",\"details\":\"{}\"}}",
                        json_escape(&error.to_string())
                    ))?;
                    return Ok(());
                }
            };
            if cues.iter().any(|cue| cue.end > source_duration + 0.15) {
                write_json(&mut reader, 422, "{\"error\":\"SRT cue timestamps extend beyond the selected clip\"}")?;
                return Ok(());
            }
            let trim_start = query_float(&params, "start_seconds", 0.0, 0.0, source_duration);
            let trim_end = query_float(&params, "end_seconds", source_duration, 0.0, source_duration);
            if trim_end - trim_start < 1.0 {
                write_json(&mut reader, 422, "{\"error\":\"The edited clip must be at least one second long\"}")?;
                return Ok(());
            }
            let duration = trim_end - trim_start;
            let sliced_srt = rustklap::slice_srt(&cues, trim_start, trim_end);
            let edited_cues = rustklap::parse_srt(&sliced_srt);
            if let Err(error) = probe_dimensions(&base_path) {
                write_json(&mut reader, 500, &format!(
                    "{{\"error\":\"Could not inspect editable clip dimensions\",\"details\":\"{}\"}}",
                    json_escape(&error.to_string())
                ))?;
                return Ok(());
            }
            let (width, height) = super::output_dimensions(quality, aspect_ratio);
            let crop_filter = format!(
                "scale={width}:{height}:force_original_aspect_ratio=increase,crop={width}:{height}:x='(iw-ow)*{:.2}/100':y='(ih-oh)/2',setsar=1",
                focus_x
            );

            let mut revision = 1usize;
            let (clip_output_name, srt_name, ass_name, temp_name) = loop {
                let clip = format!("clip_{index:02}_edit_{revision:02}.mp4");
                if !output_dir.join(&clip).exists() {
                    break (
                        clip,
                        format!("captions_{index:02}_edit_{revision:02}.srt"),
                        format!("captions_{index:02}_edit_{revision:02}.ass"),
                        format!("clip_{index:02}_edit_{revision:02}.tmp.mp4"),
                    );
                }
                revision += 1;
                if revision > 999 {
                    write_json(&mut reader, 409, "{\"error\":\"This clip has reached the maximum edit revision count\"}")?;
                    return Ok(());
                }
            };

            let ass = super::build_ass(
                &edited_cues,
                0.0,
                duration,
                caption_style,
                width,
                height,
                &hook_title,
            );
            fs::write(output_dir.join(&srt_name), &sliced_srt)?;
            fs::write(output_dir.join(&ass_name), ass)?;
            let render_filter = format!("{crop_filter},subtitles={ass_name}");
            let video_bitrate = if width >= 1080 { "8M" } else { "5M" };
            let temp_path = output_dir.join(&temp_name);
            let render = Command::new("ffmpeg")
                .current_dir(&output_dir)
                .args(["-hide_banner", "-loglevel", "warning", "-y", "-threads", crate::media::FFMPEG_THREADS, "-filter_threads", crate::media::FFMPEG_FILTER_THREADS, "-ss"])
                .arg(format!("{trim_start:.3}"))
                .arg("-i")
                .arg(&base_path)
                .arg("-t")
                .arg(format!("{duration:.3}"))
                .arg("-vf")
                .arg(&render_filter)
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
                .arg(&temp_path)
                .output();

            match render {
                Ok(output) if output.status.success() => {
                    let final_path = output_dir.join(&clip_output_name);
                    if let Err(error) = fs::rename(&temp_path, &final_path) {
                        let _ = fs::remove_file(&temp_path);
                        let _ = fs::remove_file(output_dir.join(&srt_name));
                        let _ = fs::remove_file(output_dir.join(&ass_name));
                        write_json(&mut reader, 500, &format!(
                            "{{\"error\":\"Could not finalize edited clip\",\"details\":\"{}\"}}",
                            json_escape(&error.to_string())
                        ))?;
                        return Ok(());
                    }
                    let response = format!(
                        "{{\"ok\":true,\"name\":\"{}\",\"url\":\"/media/{}/{}\",\"srt_url\":\"/media/{}/{}\",\"aspect_ratio\":\"{}\",\"focus_x\":{focus_x:.1},\"start_seconds\":{trim_start:.3},\"end_seconds\":{trim_end:.3},\"duration_seconds\":{duration:.3}}}",
                        clip_output_name,
                        job,
                        clip_output_name,
                        job,
                        srt_name,
                        aspect_ratio
                    );
                    write_json(&mut reader, 200, &response)?;
                }
                Ok(output) => {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    let _ = fs::remove_file(&temp_path);
                    let _ = fs::remove_file(output_dir.join(&srt_name));
                    let _ = fs::remove_file(output_dir.join(&ass_name));
                    write_json(&mut reader, 422, &format!(
                        "{{\"error\":\"Could not render edited clip\",\"details\":\"{}\"}}",
                        json_escape(&stderr.chars().take(1500).collect::<String>())
                    ))?;
                }
                Err(error) => {
                    let _ = fs::remove_file(&temp_path);
                    let _ = fs::remove_file(output_dir.join(&srt_name));
                    let _ = fs::remove_file(output_dir.join(&ass_name));
                    write_json(&mut reader, 500, &format!(
                        "{{\"error\":\"Could not start FFmpeg for clip edit\",\"details\":\"{}\"}}",
                        json_escape(&error.to_string())
                    ))?;
                }
            }
        }

        ("POST", "/api/sequence") => {
            if content_length == 0 || content_length > 4096 {
                write_json(&mut reader, 413, "{\"error\":\"Select between 2 and 30 clips for a sequence\"}")?;
                return Ok(());
            }
            let Some(job) = params.get("job").filter(|value| safe_id(value)) else {
                write_json(&mut reader, 400, "{\"error\":\"A valid job ID is required\"}")?;
                return Ok(());
            };
            let mut body = Vec::with_capacity(content_length as usize);
            let copied = (&mut reader).take(content_length).read_to_end(&mut body)?;
            if copied as u64 != content_length {
                write_json(&mut reader, 400, "{\"error\":\"Sequence request ended unexpectedly\"}")?;
                return Ok(());
            }
            let request = match String::from_utf8(body) {
                Ok(value) => value,
                Err(_) => {
                    write_json(&mut reader, 400, "{\"error\":\"Clip order must be UTF-8 text\"}")?;
                    return Ok(());
                }
            };
            let names: Vec<&str> = request.lines().map(str::trim).filter(|name| !name.is_empty()).collect();
            if !(2..=30).contains(&names.len()) {
                write_json(&mut reader, 422, "{\"error\":\"Choose at least two and no more than 30 clips\"}")?;
                return Ok(());
            }
            for (index, name) in names.iter().enumerate() {
                if !valid_rendered_clip_filename(name) {
                    write_json(&mut reader, 400, "{\"error\":\"The sequence contains an invalid clip filename\"}")?;
                    return Ok(());
                }
                if names[..index].contains(name) {
                    write_json(&mut reader, 422, "{\"error\":\"A clip cannot appear twice in one sequence\"}")?;
                    return Ok(());
                }
            }

            let output_dir = data_dir.join("jobs").join(job);
            let mut expected_dimensions: Option<(u32, u32)> = None;
            let mut expected_audio: Option<bool> = None;
            let mut clip_durations = Vec::with_capacity(names.len());
            let transition = params.get("transition").map(String::as_str).unwrap_or("cut");
            if !matches!(transition, "cut" | "crossfade") {
                write_json(&mut reader, 400, "{\"error\":\"Transition must be cut or crossfade\"}")?;
                return Ok(());
            }
            for name in &names {
                let clip_path = output_dir.join(name);
                if !clip_path.is_file() {
                    write_json(&mut reader, 404, "{\"error\":\"One of the selected clips no longer exists\"}")?;
                    return Ok(());
                }
                let dimensions = match probe_dimensions(&clip_path) {
                    Ok(value) => value,
                    Err(error) => {
                        write_json(&mut reader, 422, &format!(
                            "{{\"error\":\"Could not inspect a selected clip\",\"details\":\"{}\"}}",
                            json_escape(&error.to_string())
                        ))?;
                        return Ok(());
                    }
                };
                let has_audio = match probe_has_audio(&clip_path) {
                    Ok(value) => value,
                    Err(error) => {
                        write_json(&mut reader, 422, &format!(
                            "{{\"error\":\"Could not inspect clip audio\",\"details\":\"{}\"}}",
                            json_escape(&error.to_string())
                        ))?;
                        return Ok(());
                    }
                };
                if expected_dimensions.is_some_and(|value| value != dimensions)
                    || expected_audio.is_some_and(|value| value != has_audio)
                {
                    write_json(&mut reader, 422, "{\"error\":\"Selected clips must use the same output dimensions and audio layout. Re-render them with matching settings before exporting the sequence.\"}")?;
                    return Ok(());
                }
                expected_dimensions = Some(dimensions);
                expected_audio = Some(has_audio);
                if transition == "crossfade" {
                    let duration = match probe_duration(&clip_path) {
                        Ok(value) => value,
                        Err(error) => {
                            write_json(&mut reader, 422, &format!(
                                "{{\"error\":\"Could not inspect a clip duration\",\"details\":\"{}\"}}",
                                json_escape(&error.to_string())
                            ))?;
                            return Ok(());
                        }
                    };
                    clip_durations.push(duration);
                }
            }

            let mut revision = 1usize;
            let (output_name, temporary_name, list_name) = loop {
                let output = format!("sequence_{revision:02}.mp4");
                let temporary = format!("sequence_{revision:02}.tmp.mp4");
                let list = format!("sequence_{revision:02}.concat.txt");
                if !output_dir.join(&output).exists() {
                    break (output, temporary, list);
                }
                revision += 1;
                if revision > 999 {
                    write_json(&mut reader, 409, "{\"error\":\"This session has reached the maximum sequence revision count\"}")?;
                    return Ok(());
                }
            };
            let video_bitrate = match expected_dimensions {
                Some((width, _)) if width >= 1080 => "8M",
                _ => "5M",
            };
            let render = if transition == "crossfade" {
                let (filter_graph, video_label, audio_label, _output_duration) =
                    match build_crossfade_filter(&clip_durations, expected_audio.unwrap_or(false)) {
                        Ok(value) => value,
                        Err(error) => {
                            write_json(&mut reader, 422, &format!(
                                "{{\"error\":\"Crossfade cannot be applied to this sequence\",\"details\":\"{}\"}}",
                                json_escape(error)
                            ))?;
                            return Ok(());
                        }
                    };
                let mut command = Command::new("ffmpeg");
                command
                    .current_dir(&output_dir)
                    .args(["-hide_banner", "-loglevel", "warning", "-y", "-filter_threads", crate::media::FFMPEG_FILTER_THREADS, "-filter_complex_threads", crate::media::FFMPEG_FILTER_THREADS]);
                for name in &names {
                    command.args(["-threads", crate::media::FFMPEG_THREADS, "-i"]).arg(name);
                }
                command.arg("-filter_complex").arg(filter_graph);
                command.arg("-map").arg(format!("[{video_label}]"));
                if let Some(audio_label) = audio_label {
                    command.arg("-map").arg(format!("[{audio_label}]"));
                } else {
                    command.arg("-an");
                }
                let video_args = crate::media::video_encoder_args("20", video_bitrate)?;
                command.args(&video_args).args(["-threads", crate::media::FFMPEG_THREADS, "-pix_fmt", "yuv420p"]);
                if expected_audio.unwrap_or(false) {
                    command.args(["-c:a", "aac", "-b:a", "160k"]);
                }
                command
                    .args(["-movflags", "+faststart"])
                    .arg(&temporary_name)
                    .output()
            } else {
                let concat_list = names.iter().map(|name| format!("file '{name}'\n")).collect::<String>();
                fs::write(output_dir.join(&list_name), concat_list)?;
                Command::new("ffmpeg")
                    .current_dir(&output_dir)
                    .args(["-hide_banner", "-loglevel", "warning", "-y", "-f", "concat", "-safe", "0", "-i"])
                    .arg(&list_name)
                    .args(["-c", "copy", "-movflags", "+faststart"])
                    .arg(&temporary_name)
                    .output()
            };
            match render {
                Ok(output) if output.status.success() => {
                    let final_path = output_dir.join(&output_name);
                    if let Err(error) = fs::rename(output_dir.join(&temporary_name), &final_path) {
                        let _ = fs::remove_file(output_dir.join(&temporary_name));
                        let _ = fs::remove_file(output_dir.join(&list_name));
                        write_json(&mut reader, 500, &format!(
                            "{{\"error\":\"Could not finalize the sequence export\",\"details\":\"{}\"}}",
                            json_escape(&error.to_string())
                        ))?;
                        return Ok(());
                    }
                    let _ = fs::remove_file(output_dir.join(&list_name));
                    let (width, height) = expected_dimensions.unwrap_or((0, 0));
                    let response = format!(
                        "{{\"ok\":true,\"name\":\"{}\",\"url\":\"/media/{}/{}\",\"clip_count\":{},\"width\":{},\"height\":{}}}",
                        output_name, job, output_name, names.len(), width, height
                    );
                    write_json(&mut reader, 200, &response)?;
                }
                Ok(output) => {
                    let _ = fs::remove_file(output_dir.join(&temporary_name));
                    let _ = fs::remove_file(output_dir.join(&list_name));
                    write_json(&mut reader, 422, &format!(
                        "{{\"error\":\"FFmpeg could not assemble the selected sequence\",\"details\":\"{}\"}}",
                        json_escape(&String::from_utf8_lossy(&output.stderr).chars().take(1200).collect::<String>())
                    ))?;
                }
                Err(error) => {
                    let _ = fs::remove_file(output_dir.join(&temporary_name));
                    let _ = fs::remove_file(output_dir.join(&list_name));
                    write_json(&mut reader, 500, &format!(
                        "{{\"error\":\"Could not start FFmpeg for sequence export\",\"details\":\"{}\"}}",
                        json_escape(&error.to_string())
                    ))?;
                }
            }
        }
        ("POST", "/api/split") => {
            if content_length != 0 {
                write_json(&mut reader, 400, "{\"error\":\"Clip splitting does not accept a request body\"}")?;
                return Ok(());
            }
            let Some(job) = params.get("job").filter(|value| safe_id(value)) else {
                write_json(&mut reader, 400, "{\"error\":\"A valid job ID is required\"}")?;
                return Ok(());
            };
            let Some(clip_name) = params.get("clip").filter(|value| valid_rendered_clip_filename(value)) else {
                write_json(&mut reader, 400, "{\"error\":\"A valid rendered clip filename is required\"}")?;
                return Ok(());
            };
            let Some(index) = clip_index_from_name(clip_name)
                .or_else(|| clip_revision_from_name(clip_name).map(|(index, _)| index))
                .or_else(|| split_clip_from_name(clip_name).map(|(index, _, _)| index))
            else {
                write_json(&mut reader, 400, "{\"error\":\"The selected clip name is invalid\"}")?;
                return Ok(());
            };
            let Some(split_seconds) = params
                .get("split_seconds")
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite())
            else {
                write_json(&mut reader, 400, "{\"error\":\"A finite split point in seconds is required\"}")?;
                return Ok(());
            };

            let output_dir = data_dir.join("jobs").join(job);
            let source_path = output_dir.join(clip_name);
            if !source_path.is_file() {
                write_json(&mut reader, 404, "{\"error\":\"The selected clip was not found\"}")?;
                return Ok(());
            }
            let source_duration = match probe_duration(&source_path) {
                Ok(value) => value,
                Err(error) => {
                    write_json(&mut reader, 422, &format!(
                        "{{\"error\":\"Could not inspect the selected clip\",\"details\":\"{}\"}}",
                        json_escape(&error.to_string())
                    ))?;
                    return Ok(());
                }
            };
            if split_seconds < 1.0 || source_duration - split_seconds < 1.0 {
                write_json(&mut reader, 422, "{\"error\":\"The split point must leave at least one second in both parts\"}")?;
                return Ok(());
            }
            let has_audio = match probe_has_audio(&source_path) {
                Ok(value) => value,
                Err(error) => {
                    write_json(&mut reader, 422, &format!(
                        "{{\"error\":\"Could not inspect the selected clip audio\",\"details\":\"{}\"}}",
                        json_escape(&error.to_string())
                    ))?;
                    return Ok(());
                }
            };

            let (source_width, source_height) = match probe_dimensions(&source_path) {
                Ok(value) => value,
                Err(error) => {
                    write_json(&mut reader, 422, &format!(
                        "{{\"error\":\"Could not inspect the selected clip dimensions\",\"details\":\"{}\"}}",
                        json_escape(&error.to_string())
                    ))?;
                    return Ok(());
                }
            };
            let aspect_ratio = infer_aspect_ratio(source_width, source_height);
            let mut revision = 1usize;
            let (part_one, part_two, temp_one, temp_two) = loop {
                let first = format!("clip_{index:02}_split_{revision:03}_part_01.mp4");
                let second = format!("clip_{index:02}_split_{revision:03}_part_02.mp4");
                let first_temp = format!("clip_{index:02}_split_{revision:03}_part_01.tmp.mp4");
                let second_temp = format!("clip_{index:02}_split_{revision:03}_part_02.tmp.mp4");
                if !output_dir.join(&first).exists()
                    && !output_dir.join(&second).exists()
                    && !output_dir.join(&first_temp).exists()
                    && !output_dir.join(&second_temp).exists()
                {
                    break (first, second, first_temp, second_temp);
                }
                revision += 1;
                if revision > 999 {
                    write_json(&mut reader, 409, "{\"error\":\"This clip has reached the maximum split revision count\"}")?;
                    return Ok(());
                }
            };

            let first_temp_path = output_dir.join(&temp_one);
            let second_temp_path = output_dir.join(&temp_two);
            if let Err(error) = render_split_part(&source_path, &first_temp_path, 0.0, split_seconds, has_audio) {
                let _ = fs::remove_file(&first_temp_path);
                write_json(&mut reader, 422, &format!(
                    "{{\"error\":\"Could not render the first split part\",\"details\":\"{}\"}}",
                    json_escape(&error)
                ))?;
                return Ok(());
            }
            if let Err(error) = render_split_part(
                &source_path,
                &second_temp_path,
                split_seconds,
                source_duration - split_seconds,
                has_audio,
            ) {
                let _ = fs::remove_file(&first_temp_path);
                let _ = fs::remove_file(&second_temp_path);
                write_json(&mut reader, 422, &format!(
                    "{{\"error\":\"Could not render the second split part\",\"details\":\"{}\"}}",
                    json_escape(&error)
                ))?;
                return Ok(());
            }
            if let Err(error) = fs::rename(&first_temp_path, output_dir.join(&part_one)) {
                let _ = fs::remove_file(&first_temp_path);
                let _ = fs::remove_file(&second_temp_path);
                write_json(&mut reader, 500, &format!(
                    "{{\"error\":\"Could not save the first split part\",\"details\":\"{}\"}}",
                    json_escape(&error.to_string())
                ))?;
                return Ok(());
            }
            if let Err(error) = fs::rename(&second_temp_path, output_dir.join(&part_two)) {
                let _ = fs::remove_file(output_dir.join(&part_one));
                let _ = fs::remove_file(&second_temp_path);
                write_json(&mut reader, 500, &format!(
                    "{{\"error\":\"Could not save the second split part\",\"details\":\"{}\"}}",
                    json_escape(&error.to_string())
                ))?;
                return Ok(());
            }
            let source_caption_name = clip_name
                .replacen("clip_", "captions_", 1)
                .replace(".mp4", ".srt");
            let source_caption_text = fs::read_to_string(output_dir.join(&source_caption_name))
                .unwrap_or_default();
            let source_cues = rustklap::parse_srt(&source_caption_text);
            let first_caption_text = rustklap::slice_srt(&source_cues, 0.0, split_seconds);
            let second_caption_text = rustklap::slice_srt(&source_cues, split_seconds, source_duration);
            let first_caption_name = part_one
                .replacen("clip_", "captions_", 1)
                .replace(".mp4", ".srt");
            let second_caption_name = part_two
                .replacen("clip_", "captions_", 1)
                .replace(".mp4", ".srt");
            if let Err(error) = fs::write(output_dir.join(&first_caption_name), first_caption_text) {
                let _ = fs::remove_file(output_dir.join(&part_one));
                let _ = fs::remove_file(output_dir.join(&part_two));
                write_json(&mut reader, 500, &format!(
                    "{{\"error\":\"Could not save captions for the first split part\",\"details\":\"{}\"}}",
                    json_escape(&error.to_string())
                ))?;
                return Ok(());
            }
            if let Err(error) = fs::write(output_dir.join(&second_caption_name), second_caption_text) {
                let _ = fs::remove_file(output_dir.join(&part_one));
                let _ = fs::remove_file(output_dir.join(&part_two));
                let _ = fs::remove_file(output_dir.join(&first_caption_name));
                write_json(&mut reader, 500, &format!(
                    "{{\"error\":\"Could not save captions for the second split part\",\"details\":\"{}\"}}",
                    json_escape(&error.to_string())
                ))?;
                return Ok(());
            }
            let part_one_duration = split_seconds;
            let part_two_duration = source_duration - split_seconds;
            let response = format!(
                "{{\"ok\":true,\"split_seconds\":{split_seconds:.3},\"aspect_ratio\":\"{aspect_ratio}\",\"clips\":[{{\"name\":\"{}\",\"url\":\"/media/{}/{}\",\"duration_seconds\":{part_one_duration:.3},\"is_revision\":true,\"is_split\":true}},{{\"name\":\"{}\",\"url\":\"/media/{}/{}\",\"duration_seconds\":{part_two_duration:.3},\"is_revision\":true,\"is_split\":true}}]}}",
                part_one, json_escape(job), part_one,
                part_two, json_escape(job), part_two
            );
            write_json(&mut reader, 200, &response)?;
        }
        ("GET", path) if path.starts_with("/media/") => {
            serve_media(&mut reader, data_dir, path)?;
        }
        _ => write_json(&mut reader, 404, "{\"error\":\"Route not found\"}")?,
    }

    Ok(())
}


fn directory_size(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    entries.flatten().fold(0u64, |total, entry| {
        let Ok(file_type) = entry.file_type() else {
            return total;
        };
        if file_type.is_file() {
            total.saturating_add(entry.metadata().map(|metadata| metadata.len()).unwrap_or(0))
        } else if file_type.is_dir() {
            total.saturating_add(directory_size(&entry.path()))
        } else {
            // Do not follow symlinks when calculating storage usage.
            total
        }
    })
}

fn read_manifest(path: &Path) -> HashMap<String, (f64, f64, f64, String)> {
    let Ok(contents) = fs::read_to_string(path) else {
        return HashMap::new();
    };
    let mut rows = HashMap::new();
    for line in contents.lines().skip(1) {
        let mut fields = line.splitn(5, ',');
        let Some(name) = fields.next() else { continue };
        let Some(start) = fields.next().and_then(|value| value.parse::<f64>().ok()) else {
            continue;
        };
        let Some(end) = fields.next().and_then(|value| value.parse::<f64>().ok()) else {
            continue;
        };
        let Some(score) = fields.next().and_then(|value| value.parse::<f64>().ok()) else {
            continue;
        };
        let excerpt = fields
            .next()
            .unwrap_or("")
            .trim()
            .trim_matches('"')
            .to_string();
        if safe_filename(name) && start.is_finite() && end.is_finite() && score.is_finite() {
            rows.insert(name.to_string(), (start, end, score, excerpt));
        }
    }
    rows
}

fn saved_jobs_json(data_dir: &Path) -> io::Result<String> {
    let root = data_dir.join("jobs");
    let mut directories = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        let file_type = match entry.file_type() {
            Ok(file_type) if file_type.is_dir() => file_type,
            _ => continue,
        };
        let _ = file_type;
        let job = entry.file_name().to_string_lossy().to_string();
        if !safe_id(&job) {
            continue;
        }
        let modified = entry
            .metadata()
            .ok()
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        directories.push((modified, job, entry.path()));
    }
    directories.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    directories.truncate(20);

    let mut jobs_json = Vec::new();
    for (_, job, path) in directories {
        let manifest = read_manifest(&path.join("manifest.csv"));
        let mut clip_files = Vec::new();
        let mut sequence_files = Vec::new();
        let entries = match fs::read_dir(&path) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let file_path = entry.path();
            if file_path.extension().and_then(|ext| ext.to_str()) != Some("mp4") {
                continue;
            }
            let Some(name) = file_path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if valid_rendered_clip_filename(name) {
                clip_files.push(name.to_string());
            } else if sequence_revision_from_name(name).is_some() {
                sequence_files.push(name.to_string());
            }
        }
        clip_files.sort_by_key(|name| {
            if let Some(index) = clip_index_from_name(name) {
                (index, 0usize)
            } else if let Some((index, revision)) = clip_revision_from_name(name) {
                (index, revision)
            } else if let Some((index, revision, part)) = split_clip_from_name(name) {
                (index, 1_000 + revision * 2 + part)
            } else {
                (usize::MAX, usize::MAX)
            }
        });
        sequence_files.sort_by_key(|name| sequence_revision_from_name(name).unwrap_or(usize::MAX));
        if clip_files.is_empty() {
            continue;
        }

        let mut clips = Vec::new();
        let mut aspect_ratio = "9:16";
        for name in clip_files {
            let is_split = split_clip_from_name(&name).is_some();
            let is_revision = clip_revision_from_name(&name).is_some() || is_split;
            let clip_index = clip_index_from_name(&name)
                .or_else(|| clip_revision_from_name(&name).map(|(index, _)| index))
                .or_else(|| split_clip_from_name(&name).map(|(index, _, _)| index));
            let (width, height) = probe_dimensions(&path.join(&name)).unwrap_or((720, 1280));
            let clip_ratio = infer_aspect_ratio(width, height);
            let duration_seconds = probe_duration(&path.join(&name)).unwrap_or(0.0);
            if clips.is_empty() {
                aspect_ratio = clip_ratio;
            }
            let metadata = manifest
                .get(&name)
                .map(|(start, end, score, excerpt)| {
                    format!(
                        ",\"start_seconds\":{start:.3},\"end_seconds\":{end:.3},\"score\":{score:.2},\"excerpt\":\"{}\"",
                        json_escape(excerpt)
                    )
                })
                .unwrap_or_default();
            clips.push(format!(
                "{{\"name\":\"{}\",\"url\":\"/media/{}/{}\",\"aspect_ratio\":\"{}\",\"duration_seconds\":{:.3},\"clip_index\":{},\"is_revision\":{},\"is_split\":{}{metadata}}}",
                json_escape(&name),
                json_escape(&job),
                json_escape(&name),
                clip_ratio,
                duration_seconds,
                clip_index.unwrap_or(0),
                is_revision,
                is_split
            ));
        }
        let sequences_json = sequence_files
            .iter()
            .map(|name| {
                let (width, height) = probe_dimensions(&path.join(name)).unwrap_or((0, 0));
                format!(
                    "{{\"name\":\"{}\",\"url\":\"/media/{}/{}\",\"width\":{},\"height\":{}}}",
                    json_escape(name),
                    json_escape(&job),
                    json_escape(name),
                    width,
                    height
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let manifest_url = if path.join("manifest.csv").is_file() {
            format!("\"manifest_url\":\"/media/{}/manifest.csv\",", json_escape(&job))
        } else {
            String::new()
        };
        let storage_bytes = directory_size(&path);
        jobs_json.push(format!(
            "{{\"job\":\"{}\",\"aspect_ratio\":\"{}\",\"bytes\":{},\"sequences\":[{}],{manifest_url}\"clips\":[{}]}}",
            json_escape(&job),
            aspect_ratio,
            storage_bytes,
            sequences_json,
            clips.join(",")
        ));
    }
    Ok(format!("{{\"jobs\":[{}]}}", jobs_json.join(",")))
}

fn replace_feedback_record(existing: &str, record_id: &str, replacement: &str) -> String {
    let mut output = String::new();
    for line in existing.lines() {
        if line.split('\t').next() != Some(record_id) && !line.trim().is_empty() {
            output.push_str(line);
            output.push('\n');
        }
    }
    output.push_str(replacement);
    output.push('\n');
    output
}

fn infer_aspect_ratio(width: u32, height: u32) -> &'static str {
    if height == 0 {
        return "9:16";
    }
    let ratio = width as f64 / height as f64;
    if (ratio - 1.0).abs() < 0.025 {
        "1:1"
    } else if (ratio - 0.8).abs() < 0.025 {
        "4:5"
    } else if (ratio - (16.0 / 9.0)).abs() < 0.025 {
        "16:9"
    } else {
        "9:16"
    }
}

fn clip_index_from_name(value: &str) -> Option<usize> {
    let digits = value.strip_prefix("clip_")?.strip_suffix(".mp4")?;
    if digits.len() != 2 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let index = digits.parse::<usize>().ok()?;
    (1..=30).contains(&index).then_some(index)
}

fn clip_revision_from_name(value: &str) -> Option<(usize, usize)> {
    if !safe_filename(value) {
        return None;
    }
    let stem = value.strip_suffix(".mp4")?;
    let parts: Vec<&str> = stem.split('_').collect();
    let ["clip", index, "edit", revision] = parts.as_slice() else {
        return None;
    };
    if index.len() != 2 || !index.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let clip_index = index.parse::<usize>().ok()?;
    let revision_number = revision.parse::<usize>().ok()?;
    if !(1..=30).contains(&clip_index) || !(1..=999).contains(&revision_number) {
        return None;
    }
    Some((clip_index, revision_number))
}

fn split_clip_from_name(value: &str) -> Option<(usize, usize, usize)> {
    if !safe_filename(value) {
        return None;
    }
    let stem = value.strip_suffix(".mp4")?;
    let parts: Vec<&str> = stem.split('_').collect();
    let ["clip", index, "split", revision, "part", part] = parts.as_slice() else {
        return None;
    };
    if index.len() != 2
        || !index.bytes().all(|byte| byte.is_ascii_digit())
        || revision.len() != 3
        || !revision.bytes().all(|byte| byte.is_ascii_digit())
        || part.len() != 2
        || !part.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let clip_index = index.parse::<usize>().ok()?;
    let revision_number = revision.parse::<usize>().ok()?;
    let part_number = part.parse::<usize>().ok()?;
    if !(1..=30).contains(&clip_index)
        || !(1..=999).contains(&revision_number)
        || !(1..=2).contains(&part_number)
    {
        return None;
    }
    Some((clip_index, revision_number, part_number))
}

fn valid_rendered_clip_filename(value: &str) -> bool {
    clip_index_from_name(value).is_some()
        || clip_revision_from_name(value).is_some()
        || split_clip_from_name(value).is_some()
}

fn sequence_revision_from_name(value: &str) -> Option<usize> {
    if !safe_filename(value) {
        return None;
    }
    let digits = value.strip_prefix("sequence_")?.strip_suffix(".mp4")?;
    if !(2..=3).contains(&digits.len()) || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let revision = digits.parse::<usize>().ok()?;
    (1..=999).contains(&revision).then_some(revision)
}

fn render_split_part(
    input_path: &Path,
    output_path: &Path,
    start_seconds: f64,
    duration_seconds: f64,
    has_audio: bool,
) -> Result<(), String> {
    let (width, _) = probe_dimensions(input_path).map_err(|error| error.to_string())?;
    let video_bitrate = if width >= 1080 { "8M" } else { "5M" };
    let mut command = Command::new("ffmpeg");
    command
        .args(["-hide_banner", "-loglevel", "warning", "-y", "-threads", crate::media::FFMPEG_THREADS, "-filter_threads", crate::media::FFMPEG_FILTER_THREADS, "-i"])
        .arg(input_path)
        .arg("-ss")
        .arg(format!("{start_seconds:.3}"))
        .arg("-t")
        .arg(format!("{duration_seconds:.3}"))
        .args(["-map", "0:v:0"]);
    if has_audio {
        command.args(["-map", "0:a?", "-c:a", "aac", "-b:a", "160k"]);
    } else {
        command.arg("-an");
    }
    let video_args = crate::media::video_encoder_args("20", video_bitrate)
        .map_err(|error| error.to_string())?;
    let output = command
        .args(&video_args)
        .args(["-threads", crate::media::FFMPEG_THREADS, "-pix_fmt", "yuv420p", "-movflags", "+faststart"])
        .arg(output_path)
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).chars().take(1500).collect())
    }
}

fn probe_duration(path: &Path) -> Result<f64, Box<dyn std::error::Error>> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(path)
        .output()?;
    if !output.status.success() {
        return Err("ffprobe could not read the clip duration".into());
    }
    let duration = String::from_utf8(output.stdout)?.trim().parse::<f64>()?;
    if !duration.is_finite() || duration <= 0.0 {
        return Err("Clip duration must be a positive finite number".into());
    }
    Ok(duration)
}

fn build_crossfade_filter(
    durations: &[f64],
    include_audio: bool,
) -> Result<(String, String, Option<String>, f64), &'static str> {
    const CROSSFADE_SECONDS: f64 = 0.5;
    if !(2..=30).contains(&durations.len()) {
        return Err("Choose between 2 and 30 clips");
    }
    if durations
        .iter()
        .any(|duration| !duration.is_finite() || *duration <= CROSSFADE_SECONDS * 2.0)
    {
        return Err("Every clip must be longer than one second for a 0.5-second crossfade");
    }

    // RustKlap-produced clip files are already 30 fps CFR with matching dimensions.
    // Do not insert fps/settb filters here: they reset FFmpeg's frame-rate metadata
    // on some builds, which makes xfade reject otherwise valid constant-rate inputs.
    let mut filters = Vec::with_capacity(durations.len() * 2);
    if include_audio {
        for index in 0..durations.len() {
            filters.push(format!(
                "[{index}:a]aresample=48000,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo,asetpts=PTS-STARTPTS[a{index}]"
            ));
        }
    }

    let mut active_video = "0:v".to_string();
    let mut active_audio = "a0".to_string();
    let mut elapsed = durations[0];
    for (index, duration) in durations.iter().enumerate().skip(1) {
        let offset = elapsed - CROSSFADE_SECONDS;
        let next_video = format!("vx{index}");
        filters.push(format!(
            "[{active_video}][{index}:v]xfade=transition=fade:duration={CROSSFADE_SECONDS:.3}:offset={offset:.3}[{next_video}]"
        ));
        active_video = next_video;

        if include_audio {
            let next_audio = format!("ax{index}");
            filters.push(format!(
                "[{active_audio}][a{index}]acrossfade=d={CROSSFADE_SECONDS:.3}:c1=tri:c2=tri[{next_audio}]"
            ));
            active_audio = next_audio;
        }
        elapsed += *duration - CROSSFADE_SECONDS;
    }

    Ok((
        filters.join(";"),
        active_video,
        include_audio.then_some(active_audio),
        elapsed,
    ))
}

fn probe_has_audio(path: &Path) -> Result<bool, Box<dyn std::error::Error>> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=codec_name",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(path)
        .output()?;
    if !output.status.success() {
        return Err("ffprobe could not read the clip audio stream".into());
    }
    Ok(!String::from_utf8(output.stdout)?.trim().is_empty())
}

fn probe_dimensions(path: &Path) -> Result<(u32, u32), Box<dyn std::error::Error>> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=s=x:p=0",
        ])
        .arg(path)
        .output()?;
    if !output.status.success() {
        return Err("ffprobe could not read the clip dimensions".into());
    }
    let value = String::from_utf8(output.stdout)?;
    let (width, height) = value.trim().split_once('x').ok_or("Invalid video dimensions")?;
    let width = width.parse::<u32>()?;
    let height = height.parse::<u32>()?;
    if width == 0 || height == 0 {
        return Err("Invalid zero-sized video dimensions".into());
    }
    Ok((width, height))
}

fn serve_media(
    reader: &mut BufReader<TcpStream>,
    data_dir: &Path,
    route: &str,
) -> io::Result<()> {
    let parts: Vec<&str> = route.trim_start_matches('/').split('/').collect();
    if parts.len() != 3 || parts[0] != "media" || !safe_id(parts[1]) || !safe_filename(parts[2]) {
        return write_json(reader, 400, "{\"error\":\"Invalid media path\"}");
    }
    let path = data_dir.join("jobs").join(parts[1]).join(parts[2]);
    let metadata = match fs::metadata(&path) {
        Ok(metadata) if metadata.is_file() => metadata,
        _ => return write_json(reader, 404, "{\"error\":\"Media file not found\"}"),
    };
    let content_type = match path.extension().and_then(|ext| ext.to_str()).unwrap_or("") {
        "mp4" => "video/mp4",
        "srt" => "text/plain; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "ass" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    };
    write!(
        reader.get_mut(),
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        metadata.len()
    )?;
    let mut file = File::open(path)?;
    io::copy(&mut file, reader.get_mut())?;
    Ok(())
}

fn command_available(program: &str) -> bool {
    Command::new(program)
        .arg("-version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn parse_query(query: &str) -> HashMap<String, String> {
    query
        .split('&')
        .filter_map(|part| {
            let (key, value) = part.split_once('=').unwrap_or((part, ""));
            let key = url_decode(key)?;
            let value = url_decode(value)?;
            Some((key, value))
        })
        .collect()
}

fn url_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                output.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let high = (bytes[index + 1] as char).to_digit(16)?;
                let low = (bytes[index + 2] as char).to_digit(16)?;
                output.push(((high << 4) | low) as u8);
                index += 3;
            }
            b'%' => return None,
            byte => {
                output.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(output).ok()
}

fn query_number(params: &HashMap<String, String>, key: &str, default: usize, min: usize, max: usize) -> usize {
    params
        .get(key)
        .and_then(|value| value.parse::<usize>().ok())
        .map_or(default, |value| value.clamp(min, max))
}

fn query_float(params: &HashMap<String, String>, key: &str, default: f64, min: f64, max: f64) -> f64 {
    params
        .get(key)
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite())
        .map(|value| value.clamp(min, max))
        .unwrap_or(default)
}

fn safe_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 48
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

fn safe_filename(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value != "."
        && value != ".."
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
}

fn allowed_video_extension(filename: &str) -> Option<&'static str> {
    let extension = Path::new(filename).extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "mp4" => Some("mp4"),
        "mov" => Some("mov"),
        "mkv" => Some("mkv"),
        "webm" => Some("webm"),
        "avi" => Some("avi"),
        "m4v" => Some("m4v"),
        _ => None,
    }
}

fn json_escape(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            ch if ch.is_control() => output.push(' '),
            ch => output.push(ch),
        }
    }
    output
}

fn write_json(
    writer: &mut BufReader<TcpStream>,
    status: u16,
    body: &str,
) -> io::Result<()> {
    write_response(
        writer.get_mut(),
        status,
        "application/json; charset=utf-8",
        body.as_bytes(),
    )
}

fn write_response<W: Write>(writer: &mut W, status: u16, content_type: &str, body: &[u8]) -> io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        422 => "Unprocessable Content",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        _ => "Error",
    };
    write!(
        writer,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    writer.write_all(body)?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ranked_clip_metadata_from_manifest() {
        let path = std::env::temp_dir().join(format!("rustklap-manifest-{}.csv", std::process::id()));
        fs::write(
            &path,
            r#"clip,start_seconds,end_seconds,score,transcript_excerpt
clip_01.mp4,2.000,42.000,18.750,"Why this works"
"#,
        )        .unwrap();
        let rows = read_manifest(&path);
        let _ = fs::remove_file(&path);
        let row = rows.get("clip_01.mp4").unwrap();
        assert_eq!(row.0, 2.0);
        assert_eq!(row.1, 42.0);
        assert_eq!(row.2, 18.75);
        assert_eq!(row.3, "Why this works");
    }

    #[test]
    fn decodes_query_parameters_safely() {
        let query = parse_query("filename=my%20talk.mp4&count=4&job=abc_123");
        assert_eq!(query.get("filename").map(String::as_str), Some("my talk.mp4"));
        assert_eq!(query.get("count").map(String::as_str), Some("4"));
        assert_eq!(query.get("job").map(String::as_str), Some("abc_123"));
    }

    #[test]
    fn rejects_path_traversal_ids_and_names() {
        assert!(!safe_id("../private"));
        assert!(!safe_id(""));
        assert!(safe_id("job_2026-12"));
        assert!(!safe_filename("../clip.mp4"));
        assert!(!safe_filename("folder\\clip.mp4"));
        assert!(safe_filename("clip_01.mp4"));
    }

    #[test]
    fn feedback_replaces_a_clip_rating_instead_of_duplicating_it() {
        let existing = "job-clip-01\tgood\tsolar battery\njob-clip-02\tbad\tfootball scores\n";
        let updated = replace_feedback_record(
            existing,
            "job-clip-01",
            "job-clip-01\tbad\tsolar battery",
        );
        assert_eq!(updated.lines().count(), 2);
        assert_eq!(updated.matches("job-clip-01").count(), 1);
        assert!(updated.contains("job-clip-01\tbad\tsolar battery"));
        assert!(updated.contains("job-clip-02\tbad\tfootball scores"));
    }

    #[test]
    fn aspect_ratio_inference_handles_all_layouts() {
        assert_eq!(infer_aspect_ratio(720, 1280), "9:16");
        assert_eq!(infer_aspect_ratio(720, 720), "1:1");
        assert_eq!(infer_aspect_ratio(720, 900), "4:5");
        assert_eq!(infer_aspect_ratio(1280, 720), "16:9");
    }

    #[test]
    fn only_original_clip_names_are_editable() {
        assert_eq!(clip_index_from_name("clip_01.mp4"), Some(1));
        assert_eq!(clip_index_from_name("clip_30.mp4"), Some(30));
        assert_eq!(clip_index_from_name("clip_00.mp4"), None);
        assert_eq!(clip_index_from_name("clip_31.mp4"), None);
        assert_eq!(clip_index_from_name("../clip_01.mp4"), None);
        assert_eq!(clip_index_from_name("clip_01_edit_01.mp4"), None);
    }

    #[test]
    fn recognizes_original_and_saved_clip_revision_names() {
        assert!(valid_rendered_clip_filename("clip_01.mp4"));
        assert_eq!(clip_revision_from_name("clip_03_edit_12.mp4"), Some((3, 12)));
        assert!(valid_rendered_clip_filename("clip_03_edit_12.mp4"));
        assert_eq!(clip_revision_from_name("clip_00_edit_01.mp4"), None);
        assert_eq!(clip_revision_from_name("clip_31_edit_01.mp4"), None);
        assert_eq!(clip_revision_from_name("clip_03_edit_1000.mp4"), None);
        assert!(!valid_rendered_clip_filename("../clip_03_edit_12.mp4"));
        assert!(!valid_rendered_clip_filename("clip_03_edit_x.mp4"));
    }

    #[test]
    fn recognizes_bounded_split_part_names() {
        assert_eq!(split_clip_from_name("clip_01_split_001_part_01.mp4"), Some((1, 1, 1)));
        assert_eq!(split_clip_from_name("clip_30_split_999_part_02.mp4"), Some((30, 999, 2)));
        assert_eq!(split_clip_from_name("clip_00_split_001_part_01.mp4"), None);
        assert_eq!(split_clip_from_name("clip_31_split_001_part_01.mp4"), None);
        assert_eq!(split_clip_from_name("clip_01_split_000_part_01.mp4"), None);
        assert_eq!(split_clip_from_name("clip_01_split_001_part_03.mp4"), None);
        assert_eq!(split_clip_from_name("../clip_01_split_001_part_01.mp4"), None);
        assert!(valid_rendered_clip_filename("clip_01_split_001_part_02.mp4"));
    }

    #[test]
    fn recognizes_only_bounded_sequence_export_names() {
        assert_eq!(sequence_revision_from_name("sequence_01.mp4"), Some(1));
        assert_eq!(sequence_revision_from_name("sequence_999.mp4"), Some(999));
        assert_eq!(sequence_revision_from_name("sequence_000.mp4"), None);
        assert_eq!(sequence_revision_from_name("sequence_1000.mp4"), None);
        assert_eq!(sequence_revision_from_name("../sequence_01.mp4"), None);
        assert_eq!(sequence_revision_from_name("sequence_x1.mp4"), None);
    }

    #[test]
    fn crossfade_filter_chains_video_and_audio_with_correct_offsets() {
        let (graph, video, audio, duration) =
            build_crossfade_filter(&[6.0, 6.0, 6.0], true).unwrap();
        assert_eq!(video, "vx2");
        assert_eq!(audio.as_deref(), Some("ax2"));
        assert!((duration - 17.0).abs() < 0.001);
        assert!(graph.contains("offset=5.500"));
        assert!(graph.contains("offset=11.000"));
        assert!(graph.contains("acrossfade=d=0.500"));
        assert!(graph.contains("[0:v][1:v]xfade"));
        assert!(!graph.contains("fps="));
        assert!(!graph.contains("settb="));
    }

    #[test]
    fn crossfade_filter_supports_video_without_audio() {
        let (graph, video, audio, duration) =
            build_crossfade_filter(&[4.0, 5.0], false).unwrap();
        assert_eq!(video, "vx1");
        assert_eq!(audio, None);
        assert!((duration - 8.5).abs() < 0.001);
        assert!(!graph.contains("acrossfade"));
    }

    #[test]
    fn crossfade_rejects_too_short_or_invalid_clips() {
        assert!(build_crossfade_filter(&[1.0, 3.0], false).is_err());
        assert!(build_crossfade_filter(&[3.0, f64::NAN], false).is_err());
        assert!(build_crossfade_filter(&[3.0], false).is_err());
    }

    #[test]
    fn only_accepts_known_video_extensions() {
        assert_eq!(allowed_video_extension("movie.MP4"), Some("mp4"));
        assert_eq!(allowed_video_extension("scene.webm"), Some("webm"));
        assert_eq!(allowed_video_extension("payload.exe"), None);
    }
}
