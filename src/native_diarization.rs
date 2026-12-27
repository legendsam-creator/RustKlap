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

fn run_inference(
    input: &Path,
    audio_path: &Path,
    output_json: &Path,
    segmentation: &Path,
    embedding: &Path,
) -> Result<(), Box<dyn Error>> {
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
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
