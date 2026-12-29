pub mod capture;
pub mod profile;
pub mod sidecar;

pub use capture::{
    build_ffmpeg_audio_input_args,
    build_ffmpeg_capture_args,
    build_ffmpeg_capture_args_with_audio,
    build_ffmpeg_lossless_trim_args,
    AudioCaptureConfig,
    AudioInput,
    AudioTrack,
};
pub use profile::{CaptureProfile, EncoderKind, HardwareTier};
pub use sidecar::{read_events, CursorEvent, SidecarTimeline, SidecarWriter};

#[cfg(windows)]
pub use sidecar::CursorEventCollector;
