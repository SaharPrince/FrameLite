use serde::Serialize;

#[cfg(not(target_os = "android"))]
use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[cfg(not(target_os = "android"))]
use sysinfo::{CpuRefreshKind, RefreshKind, System};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HardwareTier {
    SoftwareOnly,
    IGpuSafe,
    DedicatedGpu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EncoderKind {
    NvencH264,
    QsvH264,
    AmfH264,
    VaapiH264,
    VideoToolboxH264,
    LibX264Ultrafast,
    AndroidMediaCodec,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CaptureProfile {
    pub tier: HardwareTier,
    pub encoder: EncoderKind,
    pub display_name: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub suspend_ui_on_record: bool,
    pub ffmpeg_path: Option<String>,
    pub ffmpeg_video_args: Vec<String>,
}

impl CaptureProfile {
    /// Detect a usable fixed-function encoder and otherwise select the bounded
    /// 720p30 software profile. CLI callers retain normal terminal behavior.
    pub fn detect() -> Self {
        Self::detect_with_console_visibility(false)
    }

    /// Detect a profile for a GUI process without creating Windows console windows
    /// for the short-lived FFmpeg encoder-initialization probes.
    pub fn detect_for_gui() -> Self {
        Self::detect_with_console_visibility(true)
    }

    fn detect_with_console_visibility(suppress_console_window: bool) -> Self {
        #[cfg(target_os = "android")]
        {
            let _ = suppress_console_window;
            android_default_profile()
        }

        #[cfg(not(target_os = "android"))]
        {
            detect_desktop_profile(suppress_console_window)
        }
    }

    pub fn software_safe_default(logical_threads: usize, ffmpeg_path: Option<String>) -> Self {
        let threads = (logical_threads / 2).max(1);
        Self {
            tier: HardwareTier::SoftwareOnly,
            encoder: EncoderKind::LibX264Ultrafast,
            display_name: "Software Safe Mode (720p 30fps)".to_owned(),
            width: 1280,
            height: 720,
            fps: 30,
            suspend_ui_on_record: true,
            ffmpeg_path,
            ffmpeg_video_args: vec![
                "-c:v".to_owned(),
                "libx264".to_owned(),
                "-preset".to_owned(),
                "ultrafast".to_owned(),
                "-tune".to_owned(),
                "zerolatency".to_owned(),
                "-crf".to_owned(),
                "26".to_owned(),
                "-threads".to_owned(),
                threads.to_string(),
            ],
        }
    }
}

#[cfg(target_os = "android")]
fn android_default_profile() -> CaptureProfile {
    CaptureProfile {
        tier: HardwareTier::SoftwareOnly,
        encoder: EncoderKind::AndroidMediaCodec,
        display_name: "Android Native Capture (720p 30fps)".to_owned(),
        width: 1280,
        height: 720,
        fps: 30,
        suspend_ui_on_record: false,
        ffmpeg_path: None,
        ffmpeg_video_args: Vec::new(),
    }
}

#[cfg(not(target_os = "android"))]
fn detect_desktop_profile(suppress_console_window: bool) -> CaptureProfile {
    let logical_threads = logical_cpu_count();

    let Some(ffmpeg_path) = resolve_ffmpeg() else {
        return CaptureProfile::software_safe_default(logical_threads, None);
    };

    let encoders = [
        ("h264_nvenc", EncoderKind::NvencH264),
        ("h264_qsv", EncoderKind::QsvH264),
        ("h264_amf", EncoderKind::AmfH264),
        ("h264_vaapi", EncoderKind::VaapiH264),
        ("h264_videotoolbox", EncoderKind::VideoToolboxH264),
    ];

    for (codec_name, encoder) in encoders {
        if probe_encoder(&ffmpeg_path, codec_name, encoder, suppress_console_window) {
            return hardware_profile(encoder, ffmpeg_path);
        }
    }

    CaptureProfile::software_safe_default(logical_threads, Some(ffmpeg_path))
}

#[cfg(not(target_os = "android"))]
fn logical_cpu_count() -> usize {
    // Request CPU information only; do not enumerate every process and memory resource.
    let system = System::new_with_specifics(
        RefreshKind::nothing().with_cpu(CpuRefreshKind::everything()),
    );
    let detected = system.cpus().len();
    if detected > 0 {
        detected
    } else {
        std::thread::available_parallelism()
            .map(usize::from)
            .unwrap_or(2)
    }
}

#[cfg(not(target_os = "android"))]
fn resolve_ffmpeg() -> Option<String> {
    let executable_name = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };

    if let Some(executable_dir) = env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
    {
        let bundled = executable_dir.join(executable_name);
        if bundled.is_file() {
            return Some(normalized_path(bundled));
        }
    }

    let path_value = env::var_os("PATH")?;
    for directory in env::split_paths(&path_value) {
        let candidate = directory.join(executable_name);
        if candidate.is_file() {
            return Some(normalized_path(candidate));
        }
    }

    None
}

#[cfg(not(target_os = "android"))]
fn normalized_path(path: PathBuf) -> String {
    path.canonicalize()
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

#[cfg(not(target_os = "android"))]
fn probe_encoder(
    ffmpeg_path: &str,
    codec_name: &str,
    encoder: EncoderKind,
    suppress_console_window: bool,
) -> bool {
    let mut command = Command::new(ffmpeg_path);
    #[cfg(windows)]
    if suppress_console_window {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    #[cfg(not(windows))]
    let _ = suppress_console_window;
    command.args(["-hide_banner", "-loglevel", "error"]);

    if encoder == EncoderKind::VaapiH264 {
        command.args(["-vaapi_device", "/dev/dri/renderD128"]);
    }

    command.args([
        "-f",
        "lavfi",
        "-i",
        "color=c=black:s=64x64:d=0.1",
        "-frames:v",
        "1",
    ]);

    if encoder == EncoderKind::VaapiH264 {
        command.args(["-vf", "format=nv12,hwupload"]);
    }

    let output = command
        .args(["-an", "-c:v", codec_name, "-f", "null", "-"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    matches!(output, Ok(status) if status.success())
}

#[cfg(not(target_os = "android"))]
fn hardware_profile(encoder: EncoderKind, ffmpeg_path: String) -> CaptureProfile {
    let (tier, display_name, width, height, fps, suspend_ui_on_record) = match encoder {
        EncoderKind::NvencH264 => (
            HardwareTier::DedicatedGpu,
            "Dedicated GPU Mode (1080p 60fps)",
            1920,
            1080,
            60,
            false,
        ),
        EncoderKind::AmfH264 | EncoderKind::QsvH264 | EncoderKind::VaapiH264 | EncoderKind::VideoToolboxH264 => (
            HardwareTier::IGpuSafe,
            "iGPU Safe Mode (720p 30fps)",
            1280,
            720,
            30,
            true,
        ),
        EncoderKind::LibX264Ultrafast | EncoderKind::AndroidMediaCodec => {
            return CaptureProfile::software_safe_default(2, Some(ffmpeg_path));
        }
    };

    let ffmpeg_video_args = match encoder {
        EncoderKind::NvencH264 => vec![
            "-c:v", "h264_nvenc", "-preset", "p1", "-tune", "ll", "-rc", "vbr", "-cq", "26",
        ],
        EncoderKind::QsvH264 => vec![
            "-c:v", "h264_qsv", "-preset", "veryfast", "-global_quality", "26",
        ],
        EncoderKind::AmfH264 => vec![
            "-c:v", "h264_amf", "-quality", "speed", "-qp_i", "26", "-qp_p", "26",
        ],
        EncoderKind::VaapiH264 => vec![
            "-vf", "format=nv12,hwupload", "-c:v", "h264_vaapi", "-qp", "26",
        ],
        EncoderKind::VideoToolboxH264 => vec![
            "-c:v", "h264_videotoolbox", "-b:v", "5M", "-realtime", "1",
        ],
        EncoderKind::LibX264Ultrafast | EncoderKind::AndroidMediaCodec => Vec::new(),
    }
    .into_iter()
    .map(str::to_owned)
    .collect();

    CaptureProfile {
        tier,
        encoder,
        display_name: display_name.to_owned(),
        width,
        height,
        fps,
        suspend_ui_on_record,
        ffmpeg_path: Some(ffmpeg_path),
        ffmpeg_video_args,
    }
}

#[cfg(test)]
mod tests {
    use super::{CaptureProfile, EncoderKind, HardwareTier};

    #[test]
    fn software_profile_is_bounded_to_half_the_threads() {
        let profile = CaptureProfile::software_safe_default(8, None);
        assert_eq!(profile.tier, HardwareTier::SoftwareOnly);
        assert_eq!(profile.encoder, EncoderKind::LibX264Ultrafast);
        assert_eq!((profile.width, profile.height, profile.fps), (1280, 720, 30));
        assert!(profile.ffmpeg_video_args.windows(2).any(|pair| pair[0] == "-threads" && pair[1] == "4"));
    }

    #[test]
    fn software_profile_uses_at_least_one_thread() {
        let profile = CaptureProfile::software_safe_default(1, None);
        assert!(profile.ffmpeg_video_args.windows(2).any(|pair| pair[0] == "-threads" && pair[1] == "1"));
    }
}
