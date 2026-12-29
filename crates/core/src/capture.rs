use crate::CaptureProfile;
#[cfg(target_os = "linux")]
use crate::EncoderKind;
use std::path::Path;

/// Every configured audio source becomes a distinct MKV audio stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioInput {
    /// A native Windows WASAPI producer must write interleaved signed 16-bit PCM
    /// to this pipe. FFmpeg does not expose a built-in "-f wasapi" input.
    WindowsWasapiPcmPipe { pipe_path: String, sample_rate: u32, channels: u16 },
    /// FFmpeg-native Windows fallback. The selected name must be enumerated
    /// from DirectShow before use.
    WindowsDirectShow { device: String },
    LinuxPulseAudio { source: String },
    /// PipeWire's PulseAudio compatibility server exposes PipeWire nodes here.
    LinuxPipeWire { source: String },
    /// AVFoundation audio device index or name (for example "0").
    MacOsAvFoundation { audio_device: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioTrack {
    pub input: AudioInput,
    pub title: Option<String>,
}

impl AudioTrack {
    pub fn new(input: AudioInput) -> Self { Self { input, title: None } }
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
    pub fn new(tracks: Vec<AudioTrack>) -> Self { Self { tracks } }
}

/// Native capture target. Window selectors are supplied by the platform UI:
/// Windows accepts a title or HWND; X11 accepts a validated window id. Region
/// coordinates are relative to the virtual/primary desktop origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureTarget {
    Screen,
    Window {
        title: Option<String>,
        handle: Option<String>,
        window_id: Option<String>,
    },
    Region { x: i32, y: i32, width: u32, height: u32, display: Option<String> },
}
impl Default for CaptureTarget {
    fn default() -> Self { Self::Screen }
}

pub fn validate_capture_target(target: &CaptureTarget) -> Result<(), String> {
    match target {
        CaptureTarget::Screen => Ok(()),
        CaptureTarget::Window { title, handle, window_id } => {
            let has_title = title.as_deref().is_some_and(|value| !value.trim().is_empty());
            let has_handle = handle.as_deref().is_some_and(|value| !value.trim().is_empty());
            let has_window_id = window_id.as_deref().is_some_and(|value| !value.trim().is_empty());
            if !has_title && !has_handle && !has_window_id {
                return Err("Window capture needs a window title, Windows handle, or X11 window id. Select a window again.".to_owned());
            }
            if let Some(value) = handle.as_deref().filter(|v| !v.trim().is_empty()) {
                if !is_valid_native_handle(value) {
                    return Err("The window handle is invalid. Supply a non-zero decimal or 0x-prefixed hexadecimal HWND.".to_owned());
                }
            }
            if let Some(value) = window_id.as_deref().filter(|v| !v.trim().is_empty()) {
                if !is_valid_native_handle(value) {
                    return Err("The X11 window id is invalid. Supply a non-zero decimal or 0x-prefixed hexadecimal id.".to_owned());
                }
            }
            if title.as_deref().is_some_and(|value| value.chars().any(char::is_control)) {
                return Err("The window title contains unsupported control characters.".to_owned());
            }
            if title.as_deref().is_some_and(|value| value.contains(':')) {
                return Err("This FFmpeg gdigrab title selector cannot safely represent ':' in a window title. Use the Windows HWND field instead.".to_owned());
            }
            Ok(())
        }
        CaptureTarget::Region { x, y, width, height, display } => {
            if *width < 16 || *height < 16 || *width > 16_384 || *height > 16_384 {
                return Err("The capture region must be between 16×16 and 16384×16384 pixels.".to_owned());
            }
            if x.unsigned_abs() > 32_768 || y.unsigned_abs() > 32_768 {
                return Err("The capture region offset is outside the supported desktop bounds.".to_owned());
            }
            if display.as_deref().is_some_and(|v| v.trim().is_empty() || v.chars().any(char::is_control)) {
                return Err("The display identifier is invalid.".to_owned());
            }
            Ok(())
        }
    }
}
fn is_valid_native_handle(value: &str) -> bool {
    let value = value.trim();
    let parsed = if let Some(hex) = value.strip_prefix("0x").or_else(|| value.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).ok()
    } else {
        value.parse::<u64>().ok()
    };
    parsed.is_some_and(|number| number != 0)
}

/// Construct only platform audio input flags. Android never receives desktop
/// device arguments and reports that audio capture belongs to Android's native API.
pub fn build_ffmpeg_audio_input_args(config: &AudioCaptureConfig) -> Result<Vec<String>, String> {
    #[cfg(target_os = "android")]
    { let _ = config; return Err("Desktop FFmpeg audio inputs are not available on Android; use Android AudioRecord/MediaProjection.".to_owned()); }
    #[cfg(not(target_os = "android"))]
    {
        let mut args = Vec::new();
        for track in &config.tracks { push_audio_input_args(&mut args, &track.input)?; }
        Ok(args)
    }
}

/// Backward-compatible full-screen command builder.
pub fn build_ffmpeg_capture_args(profile: &CaptureProfile, output_mkv: &str, duration_secs: Option<u32>) -> Vec<String> {
    build_ffmpeg_capture_args_with_target_and_audio(profile, output_mkv, duration_secs, &CaptureTarget::Screen, None)
        .unwrap_or_default()
}

/// Backward-compatible full-screen command builder with independent audio tracks.
pub fn build_ffmpeg_capture_args_with_audio(
    profile: &CaptureProfile, output_mkv: &str, duration_secs: Option<u32>, audio: Option<&AudioCaptureConfig>,
) -> Result<Vec<String>, String> {
    build_ffmpeg_capture_args_with_target_and_audio(profile, output_mkv, duration_secs, &CaptureTarget::Screen, audio)
}

/// Build deterministic FFmpeg input and output arguments for the requested capture target.
pub fn build_ffmpeg_capture_args_with_target_and_audio(
    profile: &CaptureProfile,
    output_mkv: &str,
    duration_secs: Option<u32>,
    target: &CaptureTarget,
    audio: Option<&AudioCaptureConfig>,
) -> Result<Vec<String>, String> {
    #[cfg(target_os = "android")]
    { let _ = (profile, output_mkv, duration_secs, target, audio); return Err("Desktop FFmpeg capture is not available on Android.".to_owned()); }
    #[cfg(not(target_os = "android"))]
    {
        validate_capture_target(target)?;
        let mut args = build_video_input_args(profile, target)?;
        if let Some(audio_config) = audio { args.extend(build_ffmpeg_audio_input_args(audio_config)?); }
        args.extend(profile.ffmpeg_video_args.iter().cloned());
        append_profile_scale_filter(&mut args, profile.width, profile.height);

        if let Some(audio_config) = audio.filter(|config| !config.tracks.is_empty()) {
            args.extend(["-map".to_owned(), "0:v:0".to_owned()]);
            for track_index in 0..audio_config.tracks.len() {
                args.extend(["-map".to_owned(), format!("{}:a:0", track_index + 1)]);
            }
            args.extend(["-c:a".to_owned(), "aac".to_owned(), "-b:a".to_owned(), "160k".to_owned()]);
            for (track_index, track) in audio_config.tracks.iter().enumerate() {
                if let Some(title) = track.title.as_deref().filter(|title| !title.trim().is_empty()) {
                    args.push(format!("-metadata:s:a:{track_index}"));
                    args.push(format!("title={}", title.replace('\r', " ").replace('\n', " ")));
                }
            }
        }
        if let Some(seconds) = duration_secs.filter(|seconds| *seconds > 0) {
            args.extend(["-t".to_owned(), seconds.to_string()]);
        }
        args.extend(["-f".to_owned(), "matroska".to_owned(), normalized_mkv_path(output_mkv)]);
        Ok(args)
    }
}

fn append_profile_scale_filter(args: &mut Vec<String>, width: u32, height: u32) {
    if width == 0 || height == 0 { return; }
    let scale = format!("scale={width}:{height}:force_original_aspect_ratio=decrease:flags=fast_bilinear,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1");
    if let Some(index) = args.iter().position(|arg| arg == "-vf") {
        if let Some(existing) = args.get_mut(index + 1) {
            *existing = format!("{scale},{existing}");
            return;
        }
    }
    args.extend(["-vf".to_owned(), scale]);
}

/// Fast lossless remux/trim. With "-c copy", FFmpeg seeks to packet/keyframe
/// boundaries; cuts are not frame-exact and no media is re-encoded.
pub fn build_ffmpeg_lossless_trim_args(input_mkv: &str, output_mkv: &str, start_secs: u64, duration_secs: Option<u32>) -> Vec<String> {
    let mut args = vec!["-hide_banner".to_owned(), "-y".to_owned()];
    if start_secs > 0 { args.extend(["-ss".to_owned(), start_secs.to_string()]); }
    args.extend(["-i".to_owned(), input_mkv.to_owned(), "-map".to_owned(), "0".to_owned(), "-c".to_owned(), "copy".to_owned()]);
    if let Some(seconds) = duration_secs.filter(|seconds| *seconds > 0) {
        args.extend(["-t".to_owned(), seconds.to_string()]);
    }
    args.extend(["-avoid_negative_ts".to_owned(), "make_zero".to_owned(), "-f".to_owned(), "matroska".to_owned(), normalized_mkv_path(output_mkv)]);
    args
}

#[cfg(target_os = "windows")]
fn build_video_input_args(profile: &CaptureProfile, target: &CaptureTarget) -> Result<Vec<String>, String> {
    let mut args = vec!["-hide_banner".to_owned(), "-y".to_owned(), "-f".to_owned(), "gdigrab".to_owned(),
        "-draw_mouse".to_owned(), "1".to_owned(), "-framerate".to_owned(), profile.fps.to_string()];
    match target {
        CaptureTarget::Screen => {
            // gdigrab defaults to native desktop dimensions; -video_size would crop.
            args.extend(["-i".to_owned(), "desktop".to_owned()]);
        }
        CaptureTarget::Window { title, handle, .. } => {
            let input = if let Some(hwnd) = handle.as_deref().filter(|v| !v.trim().is_empty()) {
                format!("hwnd={}", hwnd.trim())
            } else {
                let title = title.as_deref().map(str::trim).filter(|v| !v.is_empty())
                    .ok_or_else(|| "Windows window capture needs a selected title or HWND.".to_owned())?;
                format!("title={title}")
            };
            args.extend(["-i".to_owned(), input]);
        }
        CaptureTarget::Region { x, y, width, height, .. } => {
            args.extend(["-offset_x".to_owned(), x.to_string(), "-offset_y".to_owned(), y.to_string(),
                "-video_size".to_owned(), format!("{width}x{height}"), "-i".to_owned(), "desktop".to_owned()]);
        }
    }
    Ok(args)
}

#[cfg(target_os = "linux")]
fn build_video_input_args(profile: &CaptureProfile, target: &CaptureTarget) -> Result<Vec<String>, String> {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        return Err("This build uses X11 x11grab. A Wayland session needs the desktop portal/PipeWire video-capture backend, which is not connected yet; log into an X11 session or use a supported Windows/macOS build.".to_owned());
    }
    let mut args = vec!["-hide_banner".to_owned(), "-y".to_owned()];
    if profile.encoder == EncoderKind::VaapiH264 { args.extend(["-vaapi_device".to_owned(), "/dev/dri/renderD128".to_owned()]); }
    args.extend(["-f".to_owned(), "x11grab".to_owned(), "-draw_mouse".to_owned(), "1".to_owned(),
        "-framerate".to_owned(), profile.fps.to_string()]);
    match target {
        CaptureTarget::Screen => args.extend(["-i".to_owned(),
            std::env::var("DISPLAY").unwrap_or_else(|_| ":0.0".to_owned())]),
        CaptureTarget::Window { window_id, .. } => {
            let id = window_id.as_deref().filter(|v| is_valid_native_handle(v))
                .ok_or_else(|| "X11 window capture needs a valid selected window id (obtain it with xwininfo).".to_owned())?;
            // Use the selected window's native bounds; the output filter scales later.
            args.extend(["-window_id".to_owned(), id.to_owned(), "-i".to_owned(),
                std::env::var("DISPLAY").unwrap_or_else(|_| ":0.0".to_owned())]);
        }
        CaptureTarget::Region { x, y, width, height, display } => {
            let display = display.as_deref().unwrap_or(":0.0");
            args.extend(["-video_size".to_owned(), format!("{width}x{height}"), "-i".to_owned(),
                format!("{display}+{x},{y}")]);
        }
    }
    Ok(args)
}

#[cfg(target_os = "macos")]
fn build_video_input_args(profile: &CaptureProfile, target: &CaptureTarget) -> Result<Vec<String>, String> {
    if !matches!(target, CaptureTarget::Screen) {
        return Err("This FFmpeg AVFoundation path currently supports full-screen capture only. Window and region selection require the macOS ScreenCaptureKit selector.".to_owned());
    }
    Ok(vec!["-hide_banner".to_owned(), "-y".to_owned(), "-f".to_owned(), "avfoundation".to_owned(),
        "-framerate".to_owned(), profile.fps.to_string(), "-capture_cursor".to_owned(), "1".to_owned(),
        "-i".to_owned(), "1:none".to_owned()])
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos", target_os = "android")))]
fn build_video_input_args(_profile: &CaptureProfile, _target: &CaptureTarget) -> Result<Vec<String>, String> {
    Err("Screen capture is not supported on this target platform.".to_owned())
}

#[cfg(target_os = "android")]
fn build_video_input_args(_profile: &CaptureProfile, _target: &CaptureTarget) -> Result<Vec<String>, String> {
    Err("Desktop FFmpeg capture is not available on Android.".to_owned())
}

#[cfg(target_os = "windows")]
fn push_audio_input_args(args: &mut Vec<String>, input: &AudioInput) -> Result<(), String> {
    match input {
        AudioInput::WindowsWasapiPcmPipe { pipe_path, sample_rate, channels } => {
            if pipe_path.trim().is_empty() || *sample_rate == 0 || *channels == 0 || *channels > 8 {
                return Err("WASAPI PCM requires a named pipe, sample rate, and 1–8 channels. A native PCM producer must be running before FFmpeg starts.".to_owned());
            }
            args.extend(["-thread_queue_size".to_owned(), "512".to_owned(), "-f".to_owned(), "s16le".to_owned(),
                "-ar".to_owned(), sample_rate.to_string(), "-ac".to_owned(), channels.to_string(), "-i".to_owned(), pipe_path.clone()]);
            Ok(())
        }
        AudioInput::WindowsDirectShow { device } => {
            if device.trim().is_empty() { return Err("DirectShow audio device name cannot be empty. Refresh the device list and select an input.".to_owned()); }
            args.extend(["-thread_queue_size".to_owned(), "512".to_owned(), "-f".to_owned(), "dshow".to_owned(),
                "-i".to_owned(), format!("audio={device}")]);
            Ok(())
        }
        _ => Err("Selected audio input is not a Windows audio backend.".to_owned()),
    }
}
#[cfg(target_os = "linux")]
fn push_audio_input_args(args: &mut Vec<String>, input: &AudioInput) -> Result<(), String> {
    let source = match input { AudioInput::LinuxPulseAudio { source } | AudioInput::LinuxPipeWire { source } => source,
        _ => return Err("Selected audio input is not a Linux audio backend.".to_owned()) };
    if source.trim().is_empty() { return Err("PulseAudio/PipeWire source name cannot be empty.".to_owned()); }
    args.extend(["-thread_queue_size".to_owned(), "512".to_owned(), "-f".to_owned(), "pulse".to_owned(), "-i".to_owned(), source.clone()]);
    Ok(())
}
#[cfg(target_os = "macos")]
fn push_audio_input_args(args: &mut Vec<String>, input: &AudioInput) -> Result<(), String> {
    let device = match input { AudioInput::MacOsAvFoundation { audio_device } => audio_device,
        _ => return Err("Selected audio input is not a macOS audio backend.".to_owned()) };
    if device.trim().is_empty() { return Err("AVFoundation audio device cannot be empty.".to_owned()); }
    args.extend(["-thread_queue_size".to_owned(), "512".to_owned(), "-f".to_owned(), "avfoundation".to_owned(), "-i".to_owned(), format!("none:{device}")]);
    Ok(())
}
#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos", target_os = "android")))]
fn push_audio_input_args(_args: &mut Vec<String>, _input: &AudioInput) -> Result<(), String> {
    Err("Audio capture is not supported on this platform.".to_owned())
}
#[cfg(target_os = "android")]
fn push_audio_input_args(_args: &mut Vec<String>, _input: &AudioInput) -> Result<(), String> {
    Err("Desktop audio capture is not available on Android.".to_owned())
}

fn normalized_mkv_path(output: &str) -> String {
    let path = Path::new(output);
    if path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| extension.eq_ignore_ascii_case("mkv")) {
        return output.to_owned();
    }
    let mut normalized = path.to_path_buf();
    normalized.set_extension("mkv");
    normalized.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::{build_ffmpeg_capture_args_with_target_and_audio, build_ffmpeg_lossless_trim_args, validate_capture_target, AudioCaptureConfig, AudioInput, AudioTrack, CaptureTarget};
    use crate::CaptureProfile;
    fn has_pair(args: &[String], first: &str, second: &str) -> bool { args.windows(2).any(|pair| pair[0] == first && pair[1] == second) }

    #[test]
    fn lossless_trim_uses_stream_copy_and_preserves_all_tracks() {
        let args = build_ffmpeg_lossless_trim_args("input.mkv", "trimmed.mkv", 12, Some(25));
        assert!(has_pair(&args, "-ss", "12")); assert!(has_pair(&args, "-map", "0"));
        assert!(has_pair(&args, "-c", "copy")); assert!(has_pair(&args, "-t", "25"));
    }
    #[test]
    fn invalid_window_and_region_targets_are_rejected() {
        assert!(validate_capture_target(&CaptureTarget::Window { title: None, handle: None, window_id: None }).is_err());
        assert!(validate_capture_target(&CaptureTarget::Window { title: None, handle: Some("0".into()), window_id: None }).is_err());
        assert!(validate_capture_target(&CaptureTarget::Window { title: Some("Project: Browser".into()), handle: None, window_id: None }).is_err());
        assert!(validate_capture_target(&CaptureTarget::Region { x: 0, y: 0, width: 1, height: 20, display: None }).is_err());
        assert!(validate_capture_target(&CaptureTarget::Region { x: 0, y: 0, width: 640, height: 480, display: None }).is_ok());
    }
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_window_handle_and_region_build_gdigrab_arguments() {
        let profile = CaptureProfile::software_safe_default(4, None);
        let window = build_ffmpeg_capture_args_with_target_and_audio(&profile, "w.mkv", None,
            &CaptureTarget::Window { title: None, handle: Some("0x1234".into()), window_id: None }, None).unwrap();
        assert!(window.iter().any(|v| v == "hwnd=0x1234"));
        let screen = build_ffmpeg_capture_args_with_target_and_audio(&profile, "s.mkv", None,
            &CaptureTarget::Screen, None).unwrap();
        assert!(!has_pair(&screen, "-video_size", "1280x720"));
        let screen_filter = screen.iter().position(|v| v == "-vf").and_then(|i| screen.get(i + 1)).unwrap();
        assert!(screen_filter.contains("scale=1280:720"));

        let region = build_ffmpeg_capture_args_with_target_and_audio(&profile, "r.mkv", None,
            &CaptureTarget::Region { x: 15, y: 25, width: 800, height: 600, display: None }, None).unwrap();
        assert!(has_pair(&region, "-offset_x", "15")); assert!(has_pair(&region, "-offset_y", "25"));
        assert!(has_pair(&region, "-video_size", "800x600"));
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_window_and_region_use_x11grab_selector_arguments() {
        let profile = CaptureProfile::software_safe_default(4, None);
        let screen = build_ffmpeg_capture_args_with_target_and_audio(&profile, "s.mkv", None,
            &CaptureTarget::Screen, None).unwrap();
        assert!(!has_pair(&screen, "-video_size", "1280x720"));
        let screen_filter = screen.iter().position(|v| v == "-vf").and_then(|i| screen.get(i + 1)).unwrap();
        assert!(screen_filter.contains("scale=1280:720"));
        assert!(screen_filter.contains("pad=1280:720"));

        let window = build_ffmpeg_capture_args_with_target_and_audio(&profile, "w.mkv", None,
            &CaptureTarget::Window { title: None, handle: None, window_id: Some("0x123".into()) }, None).unwrap();
        assert!(has_pair(&window, "-window_id", "0x123"));
        assert!(!has_pair(&window, "-video_size", "1280x720"));

        let region = build_ffmpeg_capture_args_with_target_and_audio(&profile, "r.mkv", None,
            &CaptureTarget::Region { x: 10, y: 20, width: 640, height: 480, display: Some(":1.0".into()) }, None).unwrap();
        assert!(region.iter().any(|v| v == ":1.0+10,20"));
        assert!(has_pair(&region, "-video_size", "640x480"));
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_reports_non_screen_target_limitation() {
        let profile = CaptureProfile::software_safe_default(4, None);
        let error = build_ffmpeg_capture_args_with_target_and_audio(&profile, "w.mkv", None,
            &CaptureTarget::Window { title: Some("Browser".into()), handle: None, window_id: None }, None).unwrap_err();
        assert!(error.contains("ScreenCaptureKit"));
    }
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_directshow_and_wasapi_pcm_contracts_are_distinct() {
        let profile = CaptureProfile::software_safe_default(4, None);
        let dshow = AudioCaptureConfig::new(vec![AudioTrack::new(AudioInput::WindowsDirectShow { device: "Microphone (USB)".into() }).with_title("Mic")]);
        let args = build_ffmpeg_capture_args_with_target_and_audio(&profile, "a.mkv", None, &CaptureTarget::Screen, Some(&dshow)).unwrap();
        assert!(has_pair(&args, "-f", "dshow")); assert!(args.iter().any(|v| v == "audio=Microphone (USB)"));
        assert!(has_pair(&args, "-map", "1:a:0")); assert!(args.iter().any(|v| v == "title=Mic"));
        let wasapi = AudioCaptureConfig::new(vec![AudioTrack::new(AudioInput::WindowsWasapiPcmPipe { pipe_path: r"\\.\pipe\framelite".into(), sample_rate: 48000, channels: 2 })]);
        let args = crate::build_ffmpeg_audio_input_args(&wasapi).unwrap();
        assert!(has_pair(&args, "-f", "s16le")); assert!(has_pair(&args, "-ar", "48000"));
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_audio_sources_are_separate_mkv_tracks() {
        let profile = CaptureProfile::software_safe_default(4, None);
        let audio = AudioCaptureConfig::new(vec![AudioTrack::new(AudioInput::LinuxPulseAudio { source: "mic".into() }), AudioTrack::new(AudioInput::LinuxPipeWire { source: "monitor".into() })]);
        let args = build_ffmpeg_capture_args_with_target_and_audio(&profile, "a.mkv", None, &CaptureTarget::Screen, Some(&audio)).unwrap();
        assert!(has_pair(&args, "-f", "pulse")); assert!(has_pair(&args, "-map", "1:a:0")); assert!(has_pair(&args, "-map", "2:a:0"));
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_audio_uses_avfoundation() {
        let config = AudioCaptureConfig::new(vec![AudioTrack::new(AudioInput::MacOsAvFoundation { audio_device: "0".into() })]);
        let args = crate::build_ffmpeg_audio_input_args(&config).unwrap();
        assert!(has_pair(&args, "-f", "avfoundation")); assert!(args.iter().any(|v| v == "none:0"));
    }
}
