# AGENTS.md

## Project purpose

FrameLite is a modern, user-friendly, low-overhead, cross-platform screen recorder designed to remain responsive on integrated-GPU and no-dedicated-GPU laptops. Prioritize reliability, predictable resource use, accessible UX, and a clean path to a future desktop and Android shell.

## Stack and repository layout

- Rust workspace with `crates/core` (package `clipforge-core`) and `crates/recorder` (package `clipforge-recorder`).
- The future desktop and Android application shell belongs in `apps/desktop` and will use Tauri v2. Keep platform-specific UI and capture integrations out of the portable core where practical.
- Keep the core API usable by the recorder CLI and the future Tauri shell.

## Encoder and capture policy

- Prefer working fixed-function hardware encoders in this exact order: `h264_nvenc`, `h264_qsv`, `h264_amf`, `h264_vaapi`, then `h264_videotoolbox`.
- Verify an encoder can actually initialize before selecting it; a codec merely being compiled into FFmpeg is not proof that the machine has usable hardware.
- On no-GPU / software-only systems, use the safe fallback: `libx264 -preset ultrafast -tune zerolatency -crf 26`, 1280x720 at 30 fps, with encoder threads capped at half the logical CPU count (minimum one).
- Keep profile selection conservative. An iGPU-safe profile targets 720p30 and should avoid competing with the desktop compositor.

## Zero-lag rule

- Never run 3D overlays, shader effects, animated GPU scenes, or heavy blur while live recording on iGPU-safe or software-only tiers.
- Capture cursor position and click events as lightweight records in a sibling `.sidecar.jsonl` file. Use those records for editor-time Auto-Zoom; do not render Auto-Zoom or click effects into the live capture.
- Keep real-time work bounded and avoid unnecessary frame copies or UI redraw loops.

## Crash safety and editing

- Record captures to Matroska `.mkv` files so interrupted recordings are more recoverable.
- Instant, lossless trim operations must use FFmpeg stream copy (`-c copy`) rather than decoding and re-encoding.
- Do not silently switch to a fragile container or perform a full encode for a simple trim.

## Android portability and safety

- Gate `sysinfo` usage and desktop FFmpeg CLI probing / `std::process::Command::new(ffmpeg)` behind `#[cfg(not(target_os = "android"))]`.
- Android uses the native `AndroidMediaCodec` profile; do not assume the desktop FFmpeg executable exists on Android.
- Keep Android-specific code buildable without the desktop probing dependency.

## UX rules

- Show plain-English profile names and badges, for example: “iGPU Safe Mode (720p 30fps)” and “Software Safe Mode (720p 30fps)”.
- Hide raw codec names, FFmpeg arguments, and tuning flags in normal mode. Expose those details only in an explicitly enabled Pro Mode.
- Prefer clear status, safe defaults, and explanations over unexplained technical codes.

## Engineering guidelines

- Keep command construction deterministic and testable; do not spawn FFmpeg from the core command builder.
- Resolve a bundled FFmpeg executable beside the application before checking PATH. Missing FFmpeg must produce a safe profile and a clear CLI error, never a panic.
- Keep platform-specific behavior behind narrow functions and compile-time target gates.
- Add tests for pure profile, path, sidecar, and command-building logic when changing those areas.
- Do not add a heavy CLI framework for the recorder executable.
