pub mod capture;
pub mod devices;
pub mod export;
pub mod profile;
pub mod sidecar;

pub use capture::{
    build_ffmpeg_audio_input_args,
    build_ffmpeg_capture_args,
    build_ffmpeg_capture_args_with_audio,
    build_ffmpeg_capture_args_with_target_and_audio,
    build_ffmpeg_lossless_trim_args,
    validate_capture_target,
    AudioCaptureConfig,
    AudioInput,
    AudioTrack,
    CaptureTarget,
};
pub use devices::{enumerate_audio_devices, enumerate_audio_devices_for_gui, AudioDevice, AudioDeviceEnumeration};
pub use export::{
    build_ffmpeg_export_args,
    build_ffmpeg_export_args_with_audio_tracks,
    build_ffmpeg_lossless_trim_args_ms,
    discord_video_bitrate_kbps,
    BackgroundPreset,
    ExportPreset,
};
pub use profile::{CaptureProfile, EncoderKind, HardwareTier};
pub use sidecar::{read_events, CursorEvent, SidecarTimeline, SidecarWriter, ZoomKeyframe};

#[cfg(windows)]
pub use sidecar::CursorEventCollector;
