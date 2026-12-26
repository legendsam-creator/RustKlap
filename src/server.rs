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
                .arg(quality);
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
                        "{{\"ok\":true,\"job\":\"{}\",\"manifest_url\":\"/media/{}/manifest.csv\",\"clips\":[{}],\"message\":\"Rendered {} clips\"}}",
                        job,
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
        ("GET", path) if path.starts_with("/media/") => {
            serve_media(&mut reader, data_dir, path)?;
        }
        _ => write_json(&mut reader, 404, "{\"error\":\"Route not found\"}")?,
    }

    Ok(())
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
            "clip,start_seconds,end_seconds,score,transcript_excerpt\\nclip_01.mp4,2.000,42.000,18.750,\\"Why this works\\"\\n",
        )
        .unwrap();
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
    fn only_accepts_known_video_extensions() {
        assert_eq!(allowed_video_extension("movie.MP4"), Some("mp4"));
        assert_eq!(allowed_video_extension("scene.webm"), Some("webm"));
        assert_eq!(allowed_video_extension("payload.exe"), None);
    }
}
