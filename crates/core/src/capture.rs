use crate::CaptureProfile;
#[cfg(target_os = "linux")]
use crate::EncoderKind;
use std::path::Path;

/// Build an FFmpeg capture argument vector without spawning a process.
/// All desktop backends write Matroska so interrupted recordings remain recoverable.
pub fn build_ffmpeg_capture_args(
    profile: &CaptureProfile,
    output_mkv: &str,
    duration_secs: Option<u32>,
) -> Vec<String> {
    #[cfg(target_os = "windows")]
    let mut args = {
        let values = vec![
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
        ];
        values
    };

    #[cfg(target_os = "linux")]
    let mut args = {
        let mut values = vec![
            "-hide_banner".to_owned(),
            "-y".to_owned(),
        ];
        if profile.encoder == EncoderKind::VaapiH264 {
            values.extend([
                "-vaapi_device".to_owned(),
                "/dev/dri/renderD128".to_owned(),
            ]);
        }
        values.extend([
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
        values
    };

    #[cfg(target_os = "macos")]
    let mut args = {
        vec![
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
        ]
    };

    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    let args: Vec<String> = Vec::new();

    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    {
        args.extend(profile.ffmpeg_video_args.iter().cloned());

        if let Some(seconds) = duration_secs.filter(|seconds| *seconds > 0) {
            args.push("-t".to_owned());
            args.push(seconds.to_string());
        }

        args.extend([
            "-f".to_owned(),
            "matroska".to_owned(),
            normalized_mkv_path(output_mkv),
        ]);
    }

    args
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
    use super::normalized_mkv_path;

    #[test]
    fn capture_output_always_uses_mkv() {
        assert_eq!(normalized_mkv_path("capture.mp4"), "capture.mkv");
        assert_eq!(normalized_mkv_path("capture.mkv"), "capture.mkv");
        assert_eq!(normalized_mkv_path("capture"), "capture.mkv");
    }
}
