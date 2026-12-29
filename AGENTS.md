# AGENTS.md

## Project purpose
FrameLite is a modern, user-friendly, low-overhead, cross-platform screen recorder designed to remain responsive on integrated-GPU and no-dedicated-GPU laptops. Prioritize reliability, predictable resource use, accessible UX, and a clean path to a future desktop and Android shell.

## Stack and repository layout
- Rust workspace: crates/core (clipforge-core) and crates/recorder (clipforge-recorder).
- Desktop shell: apps/desktop using Tauri v2, React, TypeScript, Tailwind CSS, and Framer Motion.
- Keep native UI and capture integrations separate from the portable core.

## Encoder and capture policy
- Prefer working fixed-function hardware encoders in order: h264_nvenc, h264_qsv, h264_amf, h264_vaapi, h264_videotoolbox.
- Verify an encoder can initialize before selecting it.
- On no-GPU/software-only systems use libx264 -preset ultrafast -tune zerolatency -crf 26, 1280x720 at 30 fps, with threads capped at half logical CPU count (minimum one).
- iGPU-safe profiles target 720p30.

## Zero-lag rule
- Never run 3D overlays, shader effects, animated GPU scenes, or heavy blur during live recording on iGPU-safe or software-only tiers.
- Capture cursor/click events as lightweight sibling .sidecar.jsonl records and use them for editor-time Auto-Zoom, not live overlays.
- Windows cursor collection uses bounded polling, records position changes/click transitions, and flushes when recording stops.
- When suspend_ui_on_record is true, hide/suspend the Tauri Quick-Pill immediately at recording start and restore it when recording stops. Tray and F9 remain available while the Quick-Pill is hidden.
- Disable backdrop blur, spring animations, and nonessential motion for SoftwareOnly or reduced-motion users.

## Audio capture
- Keep microphone and system audio as separate Matroska tracks when native device capture is available.
- Windows DirectShow is the FFmpeg-native fallback; WASAPI must use a native PCM producer/pipe, never an invented -f wasapi input.
- Linux PulseAudio/PipeWire-compatible sources use -f pulse.
- macOS audio uses AVFoundation device inputs.
- Never silently claim an audio input was captured when no native device source is connected.

## Crash safety and editing
- Record to Matroska .mkv.
- Lossless trims/remuxes use FFmpeg stream copy (-c copy) and are keyframe-boundary accurate.

## Android portability and safety
- Gate sysinfo and desktop FFmpeg process probes behind #[cfg(not(target_os = "android"))].
- Gate desktop device flags behind #[cfg(not(target_os = "android"))].
- The Android core profile is AndroidMediaCodec and must not receive desktop device flags.
- Keep crates/core independently cross-compilable for Android ARM64 and ARMv7.

## UX rules
- Use plain-English profile badges such as "iGPU Safe Mode (720p 30fps)".
- Keep raw codec flags and FFmpeg arguments inside the optional Pro Mode drawer only.
- Main Quick-Pill has four primary control groups: target, audio toggles, preset, record/stop.
- Instant Preview offers Copy Path, Quick Trim, and Delete.
- Keep a dark obsidian glass visual style with customizable --accent CSS variable and respect prefers-reduced-motion.

## Desktop integration boundaries
- The desktop shell currently supports full-screen capture only. Window/Region selectors must return an explicit unavailable message until native selectors exist.
- Native audio-device discovery/capture is not yet connected to the Quick-Pill toggles. Do not ignore selected audio sources or claim they were recorded; return an actionable unavailable message.
- Start/stop must manage the FFmpeg child process, finalize MKV through FFmpeg's quit input, and flush the cursor sidecar on stop.
- Do not close the application when the Quick-Pill is hidden; tray actions and F9 must be available to stop a recording.

## Engineering guidelines
- Keep command construction deterministic and testable. Do not spawn FFmpeg in the core command builder.
- Resolve bundled FFmpeg beside the executable before PATH. Missing FFmpeg must return a clear error, never panic.
- Keep platform-specific behavior behind narrow functions and compile-time target gates.
- Test core/profile/sidecar/capture behavior. Keep the Windows recorder and Android core checks green.
- Routine main pushes must not download optional FFmpeg archives.
- Do not add a heavy CLI framework to clipforge-recorder.
