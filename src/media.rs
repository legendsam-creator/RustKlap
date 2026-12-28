use std::error::Error;
use std::io;
use std::process::Command;
use std::sync::OnceLock;

static VIDEO_ENCODER: OnceLock<Result<&'static str, String>> = OnceLock::new();

/// Keep the default runtime predictable on low-memory, low-core laptops.
pub(crate) const FFMPEG_THREADS: &str = "1";
pub(crate) const FFMPEG_FILTER_THREADS: &str = "1";

fn has_encoder(encoder_list: &str, encoder: &str) -> bool {
    encoder_list.lines().any(|line| {
        let mut fields = line.split_whitespace();
        let _flags = fields.next();
        fields.next() == Some(encoder)
    })
}

fn detect_video_encoder(encoder_list: &str) -> Result<&'static str, String> {
    for name in ["libx264", "h264_mf", "libopenh264", "mpeg4"] {
        if has_encoder(encoder_list, name) {
            return Ok(name);
        }
    }
    Err("FFmpeg has no supported video encoder (libx264, h264_mf, libopenh264 or mpeg4).".to_string())
}

fn selected_video_encoder() -> Result<&'static str, Box<dyn Error>> {
    let selected = VIDEO_ENCODER.get_or_init(|| {
        let output = Command::new("ffmpeg")
            .args(["-hide_banner", "-encoders"])
            .output()
            .map_err(|error| format!("Could not inspect FFmpeg video encoders: {error}"))?;
        if !output.status.success() {
            return Err("FFmpeg could not list its available encoders.".to_string());
        }
        let listing = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        detect_video_encoder(&listing)
    });
    selected
        .as_ref()
        .copied()
        .map_err(|message| io::Error::other(message.clone()).into())
}

fn video_encoder_args_for(
    encoder: &str,
    crf: &str,
    bitrate: &str,
) -> Result<Vec<String>, String> {
    let args = match encoder {
        "libx264" => vec!["-c:v", "libx264", "-preset", "veryfast", "-crf", crf],
        "h264_mf" => vec!["-c:v", "h264_mf", "-b:v", bitrate],
        "libopenh264" => vec!["-c:v", "libopenh264", "-b:v", bitrate],
        "mpeg4" => vec!["-c:v", "mpeg4", "-q:v", "4"],
        _ => return Err(format!("Unsupported FFmpeg video encoder: {encoder}")),
    };
    Ok(args.into_iter().map(str::to_string).collect())
}

pub(crate) fn video_encoder_args(
    crf: &str,
    bitrate: &str,
) -> Result<Vec<String>, Box<dyn Error>> {
    let encoder = selected_video_encoder()?;
    video_encoder_args_for(encoder, crf, bitrate).map_err(|message| io::Error::other(message).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_resource_thread_budget_is_single_threaded() {
        assert_eq!(FFMPEG_THREADS, "1");
        assert_eq!(FFMPEG_FILTER_THREADS, "1");
    }

    #[test]
    fn prefers_h264_when_available() {
        let listing = " V..... mpeg4 MPEG-4 part 2\n V..... libx264 H.264 / AVC";
        assert_eq!(detect_video_encoder(listing).unwrap(), "libx264");
    }

    #[test]
    fn selects_windows_media_foundation_h264_before_mpeg4() {
        let listing = " V..... mpeg4 MPEG-4 part 2\n V..... h264_mf H.264 via MediaFoundation";
        assert_eq!(detect_video_encoder(listing).unwrap(), "h264_mf");
    }

    #[test]
    fn builds_h264_mf_and_openh264_argument_sets() {
        assert_eq!(
            video_encoder_args_for("h264_mf", "24", "8M").unwrap(),
            vec!["-c:v".to_string(), "h264_mf".to_string(), "-b:v".to_string(), "8M".to_string()]
        );
        assert_eq!(
            video_encoder_args_for("libopenh264", "24", "5M").unwrap(),
            vec!["-c:v".to_string(), "libopenh264".to_string(), "-b:v".to_string(), "5M".to_string()]
        );
    }

    #[test]
    fn falls_back_to_mpeg4_for_lgpl_builds_without_gpl_encoders() {
        let listing = " V..... mpeg4 MPEG-4 part 2\n A..... aac AAC";
        assert_eq!(detect_video_encoder(listing).unwrap(), "mpeg4");
        assert_eq!(
            video_encoder_args_for("mpeg4", "24", "5M").unwrap(),
            vec![
                "-c:v".to_string(),
                "mpeg4".to_string(),
                "-q:v".to_string(),
                "4".to_string(),
            ]
        );
    }

    #[test]
    fn rejects_builds_without_a_supported_video_encoder() {
        assert!(detect_video_encoder(" A..... aac AAC").is_err());
    }
}
