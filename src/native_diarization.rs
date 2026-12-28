use sherpa_onnx::{
    FastClusteringConfig, OfflineSpeakerDiarization, OfflineSpeakerDiarizationConfig,
    OfflineSpeakerSegmentationModelConfig, OfflineSpeakerSegmentationPyannoteModelConfig,
    SpeakerEmbeddingExtractorConfig, Wave,
};
use std::error::Error;
use std::fs;
use std::path::Path;
use std::process::Command;

const SAMPLE_RATE: i32 = 16_000;
const SEGMENTATION_MODEL: &str = "model.int8.onnx";
const EMBEDDING_MODEL: &str =
    "3dspeaker_speech_eres2net_base_sv_zh-cn_3dspeaker_16k.onnx";

pub fn run(
    input: &Path,
    audio_path: &Path,
    output_json: &Path,
    model_dir: &Path,
) -> Result<(), Box<dyn Error>> {
    let segmentation = model_dir.join(SEGMENTATION_MODEL);
    let embedding = model_dir.join(EMBEDDING_MODEL);
    for model in [&segmentation, &embedding] {
        if !model.is_file() {
            return Err(format!("Bundled diarization model is missing: {}", model.display()).into());
        }
    }

    let result = run_inference(input, audio_path, output_json, &segmentation, &embedding);
    let _ = fs::remove_file(audio_path);
    result
}

const DIARIZATION_MEMORY_MULTIPLIER: f64 = 4.0;
const MAX_DIARIZATION_MEMORY_BUDGET: u64 = 512 * 1024 * 1024;
const FALLBACK_AVAILABLE_MEMORY: u64 = 768 * 1024 * 1024;

fn probe_input_duration_seconds(input: &Path) -> Result<f64, Box<dyn Error>> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(input)
        .output()?;
    if !output.status.success() {
        return Err("ffprobe could not read the input duration before diarization.".into());
    }
    let duration = String::from_utf8(output.stdout)?.trim().parse::<f64>()?;
    if !duration.is_finite() || duration <= 0.0 {
        return Err("Diarization input duration must be a positive finite number.".into());
    }
    Ok(duration)
}

fn estimated_peak_memory_bytes(duration_seconds: f64) -> Option<u64> {
    if !duration_seconds.is_finite() || duration_seconds <= 0.0 {
        return None;
    }
    let estimate = duration_seconds
        * SAMPLE_RATE as f64
        * std::mem::size_of::<f32>() as f64
        * DIARIZATION_MEMORY_MULTIPLIER;
    (estimate.is_finite() && estimate <= u64::MAX as f64).then_some(estimate.ceil() as u64)
}

fn diarization_memory_budget(available_bytes: u64) -> u64 {
    (available_bytes / 3).min(MAX_DIARIZATION_MEMORY_BUDGET)
}

#[cfg(windows)]
fn available_physical_memory_bytes() -> Option<u64> {
    #[repr(C)]
    struct MemoryStatusEx {
        dw_length: u32,
        dw_memory_load: u32,
        ull_total_phys: u64,
        ull_avail_phys: u64,
        ull_total_page_file: u64,
        ull_avail_page_file: u64,
        ull_total_virtual: u64,
        ull_avail_virtual: u64,
        ull_avail_extended_virtual: u64,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32;
    }

    let mut status: MemoryStatusEx = unsafe { std::mem::zeroed() };
    status.dw_length = std::mem::size_of::<MemoryStatusEx>() as u32;
    let succeeded = unsafe { GlobalMemoryStatusEx(&mut status) } != 0;
    succeeded.then_some(status.ull_avail_phys)
}

#[cfg(target_os = "linux")]
fn available_physical_memory_bytes() -> Option<u64> {
    let meminfo = fs::read_to_string("/proc/meminfo").ok()?;
    let available_kib = meminfo.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key == "MemAvailable")
            .then(|| value.split_whitespace().next()?.parse::<u64>().ok())
            .flatten()
    })?;
    Some(available_kib.saturating_mul(1024))
}

#[cfg(not(any(windows, target_os = "linux")))]
fn available_physical_memory_bytes() -> Option<u64> {
    None
}

fn ensure_diarization_memory_budget(input: &Path) -> Result<(), Box<dyn Error>> {
    let duration = probe_input_duration_seconds(input)?;
    let estimated = estimated_peak_memory_bytes(duration)
        .ok_or("Could not estimate diarization memory requirements.")?;
    let available = available_physical_memory_bytes().unwrap_or(FALLBACK_AVAILABLE_MEMORY);
    let budget = diarization_memory_budget(available);
    if estimated > budget {
        return Err(format!(
            "Automatic diarization was stopped to protect available system memory. Estimated working memory: {} MiB; safe budget: {} MiB. Use a shorter source segment or disable automatic diarization for this job.",
            estimated / (1024 * 1024),
            budget / (1024 * 1024),
        )
        .into());
    }
    println!(
        "Diarization memory preflight passed (estimated {} MiB; budget {} MiB).",
        estimated / (1024 * 1024),
        budget / (1024 * 1024),
    );
    Ok(())
}

fn run_inference(
    input: &Path,
    audio_path: &Path,
    output_json: &Path,
    segmentation: &Path,
    embedding: &Path,
) -> Result<(), Box<dyn Error>> {
    ensure_diarization_memory_budget(input)?;

    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-threads", crate::media::FFMPEG_THREADS, "-filter_threads", crate::media::FFMPEG_FILTER_THREADS, "-i"])
        .arg(input)
        .args(["-vn", "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le"])
        .arg(audio_path)
        .status()?;
    if !status.success() {
        return Err(format!("FFmpeg could not extract mono 16 kHz audio (exit {status}).").into());
    }

    let audio_name = audio_path
        .to_str()
        .ok_or("Audio temporary path is not valid UTF-8.")?;
    let wave = Wave::read(audio_name)
        .ok_or("The extracted WAV could not be decoded by the diarization runtime.")?;
    if wave.sample_rate() != SAMPLE_RATE {
        return Err(format!(
            "Diarization requires {SAMPLE_RATE} Hz audio; received {} Hz.",
            wave.sample_rate()
        )
        .into());
    }

    let config = OfflineSpeakerDiarizationConfig {
        segmentation: OfflineSpeakerSegmentationModelConfig {
            pyannote: OfflineSpeakerSegmentationPyannoteModelConfig {
                model: Some(segmentation.to_string_lossy().into_owned()),
                window_shift_ratio: 0.1,
            },
            ..Default::default()
        },
        embedding: SpeakerEmbeddingExtractorConfig {
            model: Some(embedding.to_string_lossy().into_owned()),
            num_threads: 1,
            provider: Some("cpu".into()),
            ..Default::default()
        },
        clustering: FastClusteringConfig {
            num_clusters: -1,
            threshold: 0.5,
            compute_confidence: true,
        },
        min_duration_on: 0.3,
        min_duration_off: 0.5,
    };

    let diarizer = OfflineSpeakerDiarization::create(&config)
        .ok_or("Could not initialize the bundled speaker diarization models.")?;
    if diarizer.sample_rate() != wave.sample_rate() {
        return Err(format!(
            "Diarization model expects {} Hz, but extracted audio is {} Hz.",
            diarizer.sample_rate(),
            wave.sample_rate()
        )
        .into());
    }

    let result = diarizer
        .process(wave.samples())
        .ok_or("Native speaker diarization failed to process the audio.")?;
    let segments = result
        .sort_by_start_time()
        .into_iter()
        .filter(|segment| {
            segment.start.is_finite()
                && segment.end.is_finite()
                && segment.start >= 0.0
                && segment.end > segment.start
                && segment.speaker >= 0
        })
        .map(|segment| {
            serde_json::json!({
                "start": segment.start,
                "end": segment.end,
                "speaker": format!("speaker_{:02}", segment.speaker),
            })
        })
        .collect::<Vec<_>>();

    if segments.is_empty() {
        return Err("No speech segments were detected for speaker diarization.".into());
    }
    fs::write(output_json, serde_json::to_vec_pretty(&serde_json::json!({
        "segments": segments
    }))?)?;
    Ok(())
}


#[cfg(test)]
mod resource_tests {
    use super::*;

    #[test]
    fn diarization_memory_estimate_grows_with_audio_duration() {
        let one_minute = estimated_peak_memory_bytes(60.0).unwrap();
        let ten_minutes = estimated_peak_memory_bytes(600.0).unwrap();
        assert!(ten_minutes > one_minute);
        assert_eq!(one_minute, 15_360_000);
    }

    #[test]
    fn diarization_budget_is_one_third_of_available_ram_capped_at_512_mib() {
        assert_eq!(
            diarization_memory_budget(900 * 1024 * 1024),
            300 * 1024 * 1024
        );
        assert_eq!(
            diarization_memory_budget(4 * 1024 * 1024 * 1024),
            MAX_DIARIZATION_MEMORY_BUDGET
        );
    }

    #[test]
    fn invalid_audio_duration_has_no_memory_estimate() {
        assert!(estimated_peak_memory_bytes(0.0).is_none());
        assert!(estimated_peak_memory_bytes(f64::NAN).is_none());
    }
}
