pub mod capture;
pub mod profile;
pub mod sidecar;

pub use capture::build_ffmpeg_capture_args;
pub use profile::{CaptureProfile, EncoderKind, HardwareTier};
pub use sidecar::{CursorEvent, SidecarWriter};
