use crate::CaptureProfile;
#[cfg(target_os = "linux")]
use crate::EncoderKind;
use std::path::Path;

/// Every configured audio source becomes a distinct MKV audio stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioInput {
    /// Native WASAPI capture adapter supplies 16-bit PCM through this pipe.
    /// FFmpeg itself does not currently have a built-in WASAPI input device.
    WindowsWasapiPcmPipe { pipe_path: String, sample_rate: u32, channels: u16 },
    /// Native FFmpeg DirectShow audio input; use as the Windows fallback.
    WindowsDirectShow { device: String },
    LinuxPulseAudio { source: String },
    /// PipeWire's PulseAudio-compatible source, read using FFmpeg's pulse demuxer.
    LinuxPipeWire { source: String },
    /// AVFoundation audio device index or name, for example "0" or "default".
    MacOsAvFoundation { audio_device: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioTrack {
    pub input: AudioInput,
    pub title: Option<String>,
}

impl AudioTrack {
    pub fn new(input: AudioInput) -> Self {
        Self { input, title: None }
    }

    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AudioCaptureConfig {
    pub tracks: Vec<AudioTrack>,
}

impl AudioCaptureConfig {
    pub fn new(tracks: Vec<AudioTrack>) -> Self {
        Self { tracks }
    }
}

/// Construct only platform audio input flags. Android deliberately returns
/// an empty vector and never receives desktop device arguments.
pub fn build_ffmpeg_audio_input_args(config: &AudioCaptureConfig) -> Result<Vec<String>, String> {
    #[cfg(target_os = "android")]
    {
        let _ = config;
        Ok(Vec::new())
    }

    #[cfg(not(target_os = "android"))]
    {
        let mut args = Vec::new();
        for track in &config.tracks {
            push_audio_input_args(&mut args, &track.input)?;
        }
        Ok(args)
    }
}

/// Build an FFmpeg capture command without spawning a process.
pub fn build_ffmpeg_capture_args(
    profile: &CaptureProfile,
    output_mkv: &str,
    duration_secs: Option<u32>,
) -> Vec<String> {
    build_ffmpeg_capture_args_with_audio(profile, output_mkv, duration_secs, None)
        .unwrap_or_default()
}

/// Build a capture command with independent audio streams. On Windows the
/// WASAPI producer writes PCM to a pipe; DirectShow is the FFmpeg-native fallback.
/// PipeWire sources use the PulseAudio compatibility server.
pub fn build_ffmpeg_capture_args_with_audio(
    profile: &CaptureProfile,
    output_mkv: &str,
    duration_secs: Option<u32>,
    audio: Option<&AudioCaptureConfig>,
) -> Result<Vec<String>, String> {
    #[cfg(target_os = "android")]
    {
        let _ = (profile, output_mkv, duration_secs, audio);
        Ok(Vec::new())
    }

    #[cfg(not(target_os = "android"))]
    {
        let mut args = build_video_input_args(profile)?;

        if let Some(audio_config) = audio {
            args.extend(build_ffmpeg_audio_input_args(audio_config)?);
        }

        // FFmpeg output options follow every input declaration.
        args.extend(profile.ffmpeg_video_args.iter().cloned());

        if let Some(audio_config) = audio.filter(|config| !config.tracks.is_empty()) {
            args.extend(["-map".to_owned(), "0:v:0".to_owned()]);
            for track_index in 0..audio_config.tracks.len() {
                args.extend([
                    "-map".to_owned(),
                    format!("{}:a:0", track_index + 1),
                ]);
            }

            // Keep microphone/system audio independently editable in the MKV.
            args.extend([
                "-c:a".to_owned(),
                "aac".to_owned(),
                "-b:a".to_owned(),
                "160k".to_owned(),
            ]);

            for (track_index, track) in audio_config.tracks.iter().enumerate() {
                if let Some(title) = track.title.as_deref().filter(|title| !title.is_empty()) {
                    args.push(format!("-metadata:s:a:{track_index}"));
                    args.push(format!("title={title}"));
                }
            }
        }

        if let Some(seconds) = duration_secs.filter(|seconds| *seconds > 0) {
            args.extend(["-t".to_owned(), seconds.to_string()]);
        }

        args.extend([
            "-f".to_owned(),
            "matroska".to_owned(),
            normalized_mkv_path(output_mkv),
        ]);

        Ok(args)
    }
}

/// Fast lossless remux/trim. Stream-copy cuts are bounded by keyframe
/// positions and do not decode or re-encode the media.
pub fn build_ffmpeg_lossless_trim_args(
    input_mkv: &str,
    output_mkv: &str,
    start_secs: u64,
    duration_secs: Option<u32>,
) -> Vec<String> {
    let mut args = vec!["-hide_banner".to_owned(), "-y".to_owned()];

    if start_secs > 0 {
        args.extend(["-ss".to_owned(), start_secs.to_string()]);
    }

    args.extend([
        "-i".to_owned(),
        input_mkv.to_owned(),
        "-map".to_owned(),
        "0".to_owned(),
        "-c".to_owned(),
        "copy".to_owned(),
    ]);

    if let Some(seconds) = duration_secs.filter(|seconds| *seconds > 0) {
        args.extend(["-t".to_owned(), seconds.to_string()]);
    }

    args.extend([
        "-avoid_negative_ts".to_owned(),
        "make_zero".to_owned(),
        "-f".to_owned(),
        "matroska".to_owned(),
        normalized_mkv_path(output_mkv),
    ]);
    args
}

#[cfg(target_os = "windows")]
fn build_video_input_args(profile: &CaptureProfile) -> Result<Vec<String>, String> {
    Ok(vec![
        "-hide_banner".to_owned(),
        "-y".to_owned(),
        "-f".to_owned(),
        "gdigrab".to_owned(),
        "-draw_mouse".to_owned(),
        "1".to_owned(),
        "-framerate".to_owned(),
        profile.fps.to_string(),
        "-video_size".to_owned(),
        format!("{}x{}", profile.width, profile.height),
        "-i".to_owned(),
        "desktop".to_owned(),
    ])
}

#[cfg(target_os = "linux")]
fn build_video_input_args(profile: &CaptureProfile) -> Result<Vec<String>, String> {
    let mut args = vec!["-hide_banner".to_owned(), "-y".to_owned()];

    if profile.encoder == EncoderKind::VaapiH264 {
        args.extend([
            "-vaapi_device".to_owned(),
            "/dev/dri/renderD128".to_owned(),
        ]);
    }

    args.extend([
        "-f".to_owned(),
        "x11grab".to_owned(),
        "-draw_mouse".to_owned(),
        "1".to_owned(),
        "-framerate".to_owned(),
        profile.fps.to_string(),
        "-video_size".to_owned(),
        format!("{}x{}", profile.width, profile.height),
        "-i".to_owned(),
        ":0.0".to_owned(),
    ]);
    Ok(args)
}

#[cfg(target_os = "macos")]
fn build_video_input_args(profile: &CaptureProfile) -> Result<Vec<String>, String> {
    Ok(vec![
        "-hide_banner".to_owned(),
        "-y".to_owned(),
        "-f".to_owned(),
        "avfoundation".to_owned(),
        "-framerate".to_owned(),
        profile.fps.to_string(),
        "-capture_cursor".to_owned(),
        "1".to_owned(),
        "-i".to_owned(),
        "1:none".to_owned(),
    ])
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
fn build_video_input_args(_profile: &CaptureProfile) -> Result<Vec<String>, String> {
    Err("Screen capture is not supported on this target platform.".to_owned())
}

#[cfg(target_os = "windows")]
fn push_audio_input_args(args: &mut Vec<String>, input: &AudioInput) -> Result<(), String> {
    match input {
        AudioInput::WindowsWasapiPcmPipe { pipe_path, sample_rate, channels } => {
            if pipe_path.is_empty() || *sample_rate == 0 || *channels == 0 {
                return Err("WASAPI PCM pipe path, sample rate, and channels must be valid.".to_owned());
            }
            args.extend([
                "-thread_queue_size".to_owned(),
                "512".to_owned(),
                "-f".to_owned(),
                "s16le".to_owned(),
                "-ar".to_owned(),
                sample_rate.to_string(),
                "-ac".to_owned(),
                channels.to_string(),
                "-i".to_owned(),
                pipe_path.clone(),
            ]);
            Ok(())
        }
        AudioInput::WindowsDirectShow { device } => {
            if device.is_empty() {
                return Err("DirectShow audio device name cannot be empty.".to_owned());
            }
            args.extend([
                "-thread_queue_size".to_owned(),
                "512".to_owned(),
                "-f".to_owned(),
                "dshow".to_owned(),
                "-i".to_owned(),
                format!("audio={device}"),
            ]);
            Ok(())
        }
        _ => Err("Selected audio input is not a Windows audio backend.".to_owned()),
    }
}

#[cfg(target_os = "linux")]
fn push_audio_input_args(args: &mut Vec<String>, input: &AudioInput) -> Result<(), String> {
    let source = match input {
        AudioInput::LinuxPulseAudio { source } | AudioInput::LinuxPipeWire { source } => source,
        _ => return Err("Selected audio input is not a Linux audio backend.".to_owned()),
    };
    if source.is_empty() {
        return Err("PulseAudio/PipeWire source name cannot be empty.".to_owned());
    }
    args.extend([
        "-thread_queue_size".to_owned(),
        "512".to_owned(),
        "-f".to_owned(),
        "pulse".to_owned(),
        "-i".to_owned(),
        source.clone(),
    ]);
    Ok(())
}

#[cfg(target_os = "macos")]
fn push_audio_input_args(args: &mut Vec<String>, input: &AudioInput) -> Result<(), String> {
    let device = match input {
        AudioInput::MacOsAvFoundation { audio_device } => audio_device,
        _ => return Err("Selected audio input is not a macOS audio backend.".to_owned()),
    };
    if device.is_empty() {
        return Err("AVFoundation audio device cannot be empty.".to_owned());
    }
    args.extend([
        "-thread_queue_size".to_owned(),
        "512".to_owned(),
        "-f".to_owned(),
        "avfoundation".to_owned(),
        "-i".to_owned(),
        format!("none:{device}"),
    ]);
    Ok(())
}

fn normalized_mkv_path(output: &str) -> String {
    let path = Path::new(output);
    if path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("mkv"))
    {
        return output.to_owned();
    }
    let mut normalized = path.to_path_buf();
    normalized.set_extension("mkv");
    normalized.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::{
        build_ffmpeg_lossless_trim_args, normalized_mkv_path, AudioCaptureConfig, AudioInput,
        AudioTrack,
    };
    use crate::CaptureProfile;

    fn has_pair(args: &[String], first: &str, second: &str) -> bool {
        args.windows(2).any(|pair| pair[0] == first && pair[1] == second)
    }

    #[test]
    fn capture_output_always_uses_mkv() {
        assert_eq!(normalized_mkv_path("capture.mp4"), "capture.mkv");
        assert_eq!(normalized_mkv_path("capture.mkv"), "capture.mkv");
        assert_eq!(normalized_mkv_path("capture"), "capture.mkv");
    }

    #[test]
    fn lossless_trim_uses_stream_copy_and_preserves_all_tracks() {
        let args = build_ffmpeg_lossless_trim_args("input.mkv", "trimmed.mp4", 12, Some(25));
        assert!(has_pair(&args, "-ss", "12"));
        assert!(has_pair(&args, "-map", "0"));
        assert!(has_pair(&args, "-c", "copy"));
        assert!(has_pair(&args, "-t", "25"));
        assert_eq!(args.last().map(String::as_str), Some("trimmed.mkv"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_audio_supports_wasapi_pcm_and_directshow_fallback() {
        use super::build_ffmpeg_audio_input_args;

        let wasapi = AudioCaptureConfig::new(vec![AudioTrack::new(
            AudioInput::WindowsWasapiPcmPipe {
                pipe_path: r"\\.\pipe\framelite-audio".to_owned(),
                sample_rate: 48_000,
                channels: 2,
            },
        )]);
        let wasapi_args = build_ffmpeg_audio_input_args(&wasapi).expect("WASAPI PCM args");
        assert!(has_pair(&wasapi_args, "-f", "s16le"));
        assert!(has_pair(&wasapi_args, "-ar", "48000"));
        assert!(wasapi_args.iter().any(|arg| arg == r"\\.\pipe\framelite-audio"));

        let dshow = AudioCaptureConfig::new(vec![AudioTrack::new(
            AudioInput::WindowsDirectShow {
                device: "Microphone (USB Audio)".to_owned(),
            },
        )]);
        let dshow_args = build_ffmpeg_audio_input_args(&dshow).expect("DirectShow fallback args");
        assert!(has_pair(&dshow_args, "-f", "dshow"));
        assert!(dshow_args.iter().any(|arg| arg == "audio=Microphone (USB Audio)"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_capture_maps_each_audio_source_to_a_separate_mkv_track() {
        use super::build_ffmpeg_capture_args_with_audio;

        let profile = CaptureProfile::software_safe_default(4, None);
        let audio = AudioCaptureConfig::new(vec![
            AudioTrack::new(AudioInput::WindowsDirectShow {
                device: "Microphone".to_owned(),
            }).with_title("Microphone"),
            AudioTrack::new(AudioInput::WindowsWasapiPcmPipe {
                pipe_path: r"\\.\pipe\framelite-system-audio".to_owned(),
                sample_rate: 48_000,
                channels: 2,
            }).with_title("System Audio"),
        ]);
        let args = build_ffmpeg_capture_args_with_audio(&profile, "recording.mkv", Some(10), Some(&audio))
            .expect("audio capture args");

        assert!(has_pair(&args, "-map", "0:v:0"));
        assert!(args.iter().any(|arg| arg == "1:a:0"));
        assert!(args.iter().any(|arg| arg == "2:a:0"));
        assert!(args.iter().any(|arg| arg == "title=Microphone"));
        assert!(args.iter().any(|arg| arg == "title=System Audio"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_supports_pulse_and_pipewire_compatibility_sources() {
        use super::build_ffmpeg_audio_input_args;

        let config = AudioCaptureConfig::new(vec![
            AudioTrack::new(AudioInput::LinuxPulseAudio { source: "alsa_input.usb-mic".to_owned() }),
            AudioTrack::new(AudioInput::LinuxPipeWire { source: "alsa_output.pci.monitor".to_owned() }),
        ]);
        let args = build_ffmpeg_audio_input_args(&config).expect("Linux audio args");

        assert_eq!(args.iter().filter(|arg| arg.as_str() == "-f").count(), 2);
        assert_eq!(args.iter().filter(|arg| arg.as_str() == "pulse").count(), 2);
        assert!(args.iter().any(|arg| arg == "alsa_input.usb-mic"));
        assert!(args.iter().any(|arg| arg == "alsa_output.pci.monitor"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_capture_maps_audio_as_independent_tracks() {
        use super::build_ffmpeg_capture_args_with_audio;

        let profile = CaptureProfile::software_safe_default(4, None);
        let audio = AudioCaptureConfig::new(vec![
            AudioTrack::new(AudioInput::LinuxPulseAudio { source: "mic".to_owned() }),
            AudioTrack::new(AudioInput::LinuxPipeWire { source: "monitor".to_owned() }),
        ]);
        let args = build_ffmpeg_capture_args_with_audio(&profile, "recording.mkv", None, Some(&audio))
            .expect("multi-track args");

        assert!(has_pair(&args, "-map", "0:v:0"));
        assert!(args.iter().any(|arg| arg == "1:a:0"));
        assert!(args.iter().any(|arg| arg == "2:a:0"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_supports_avfoundation_audio_tracks() {
        use super::build_ffmpeg_audio_input_args;

        let config = AudioCaptureConfig::new(vec![AudioTrack::new(
            AudioInput::MacOsAvFoundation { audio_device: "0".to_owned() },
        )]);
        let args = build_ffmpeg_audio_input_args(&config).expect("AVFoundation audio args");
        assert!(has_pair(&args, "-f", "avfoundation"));
        assert!(args.iter().any(|arg| arg == "none:0"));
    }
}
