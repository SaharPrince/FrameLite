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
- Windows cursor collection uses bounded polling, records position changes/click transitions, maps physical cursor coordinates into encoded-frame dimensions, and flushes when recording stops.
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
- Instant Preview offers Copy Path, Quick Trim, Open Editor, and Delete.
- Keep a dark obsidian glass visual style with customizable --accent CSS variable and respect prefers-reduced-motion.

## Desktop integration boundaries
- Windows capture uses FFmpeg gdigrab. Screen, selected window (title or HWND), and rectangular region capture are supported by the argument builder; a selected HWND/title must still identify a live, capturable window at runtime.
- Linux capture uses x11grab. Screen, X11 window ID, and rectangular region targets are supported. Wayland/portal/PipeWire video capture is not yet integrated; return a clear actionable message instead of silently switching to a different display path.
- macOS currently uses AVFoundation screen capture. Window/Region selection still requires a native ScreenCaptureKit selector and must fail with an explicit message.
- Audio devices are enumerated using the selected FFmpeg backend. Windows DirectShow captures selected devices; actual system loopback availability depends on driver-exposed devices such as Stereo Mix. WASAPI is not an FFmpeg input: it remains an explicit s16le named-pipe contract and cannot be selected until a native PCM producer and its lifecycle are implemented.
- Linux PulseAudio/PipeWire-compatible source IDs are selected from pactl and passed to FFmpeg's pulse demuxer. macOS uses AVFoundation audio-device indices/names. Keep microphone and system audio as separate MKV tracks.
- The recorder CLI exposes --list-audio-devices and the desktop exposes audio-device enumeration. Both must return actionable errors when the backend is unavailable or no devices are found. Never silently ignore an enabled audio input.
- Window/Region targets must pass a one-frame FFmpeg input preflight before the Quick-Pill is hidden; a failed preflight must explain that the title/handle/window ID or crop is unavailable.
- The separate Editor reads sibling .sidecar.jsonl files through SidecarTimeline, generates normalized click-centered zoom keyframes, provides recent-recording selection, I-frame trim snapping, and one-click export. The preview panel is currently status/timeline-only (decoded video playback and a rendered motion preview are not included); animation remains bypassed for SoftwareOnly/reduced-motion preview preferences, while Auto-Zoom is available only as an explicit offline export effect.
- Windows cursor collection creates the sidecar for Screen and Region targets. Region events are translated into crop-local coordinates and events outside the crop are ignored. Window-target click tracking is deferred until native window-origin mapping is available. Other desktop platforms can parse/import an existing sidecar but do not yet collect native cursor events.
- Region capture currently uses explicit coordinates; an interactive drag-to-select overlay is not part of this phase.
- Original export and editor trims use FFmpeg stream copy (-c copy). Editor trim snapping uses ffprobe-indexed video I-frames; cuts remain packet/keyframe-boundary accurate, not frame-exact.
- Discord size presets calculate video bitrate from ffprobe duration, reserve 96 kbps per retained audio stream, use decimal MB targets, and keep a 10% muxing/size safety allowance; actual file size still varies with source content and rate control.
- Start/stop must manage the FFmpeg child process, finalize MKV through FFmpeg's quit input, and flush the cursor sidecar on stop.
- Do not close the application when the Quick-Pill is hidden; tray actions and F9 must be available to stop a recording.

## Engineering guidelines
- Keep command construction deterministic and testable. Do not spawn FFmpeg in the core command builder.
- Resolve bundled FFmpeg beside the executable before PATH. Missing FFmpeg must return a clear error, never panic.
- Keep platform-specific behavior behind narrow functions and compile-time target gates.
- Test core/profile/sidecar/capture behavior. Keep the Windows recorder and Android core checks green.
- Routine main pushes must not download optional FFmpeg archives.
- Do not add a heavy CLI framework to clipforge-recorder.
