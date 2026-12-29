use clipforge_core::{
    build_ffmpeg_capture_args_with_target_and_audio,
    build_ffmpeg_export_args_with_audio_tracks,
    build_ffmpeg_lossless_trim_args,
    build_ffmpeg_lossless_trim_args_ms,
    enumerate_audio_devices_for_gui,
    AudioCaptureConfig, AudioDevice, AudioInput, AudioTrack, BackgroundPreset,
    CaptureProfile, CaptureTarget, ExportPreset, HardwareTier, SidecarTimeline, ZoomKeyframe,
};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    sync::Mutex,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::{
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
    AppHandle, Emitter, Manager, State, WindowEvent,
};
use tauri_plugin_global_shortcut::ShortcutState;

#[cfg(windows)]
use clipforge_core::{CursorEventCollector, SidecarWriter};

const QUICK_PILL: &str = "quick-pill";
const EDITOR_WINDOW: &str = "editor";
const FFMPEG_GRACEFUL_STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// Build a media-tool command that cannot create a visible Windows console.
/// This helper is only used by the Tauri process; the recorder CLI keeps its
/// normal terminal-attached FFmpeg behavior.
fn media_tool_command(program: impl AsRef<OsStr>) -> Command {
    let mut command = media_tool_command(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    command
}

/// Send FFmpeg its interactive quit command, then wait for it to finalize the
/// Matroska file. If it does not exit promptly, terminate and reap the process.
fn stop_ffmpeg_child(child: &mut Child, stdin: Option<ChildStdin>) -> std::io::Result<ExitStatus> {
    if let Some(mut stdin) = stdin {
        // FFmpeg's interactive quit command finalizes the Matroska index.
        let _ = stdin.write_all(b"q\n");
    } // Closing stdin also signals EOF if FFmpeg cannot read the quit command.

    let deadline = Instant::now() + FFMPEG_GRACEFUL_STOP_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(25)),
            Ok(None) => {
                // A stuck encoder must not outlive the application.
                let _ = child.kill();
                return child.wait();
            }
            Err(error) => {
                // Best-effort cleanup even if status polling itself fails.
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        }
    }
}

#[derive(Default)]
struct AppState { recording: Mutex<Option<RecordingSession>> }

struct RecordingSession {
    child: Child,
    stdin: Option<ChildStdin>,
    output_path: PathBuf,
    started_at: Instant,
    profile_name: String,
    suspend_ui_on_record: bool,
    #[cfg(windows)]
    cursor_collector: Option<CursorEventCollector>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RecordingInfo {
    path: String,
    file_name: String,
    created_at: u64,
    duration_secs: u64,
    profile_name: String,
    warning: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CaptureRegion { x: i32, y: i32, width: u32, height: u32 }

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct EditorTimeline {
    has_sidecar: bool,
    event_count: usize,
    duration_secs: f64,
    video_keyframes_ms: Vec<u64>,
    keyframes: Vec<ZoomKeyframe>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RuntimeReadiness {
    profile: CaptureProfile,
    ffmpeg_available: bool,
    ffmpeg_path: Option<String>,
    ffprobe_available: bool,
    ffprobe_path: Option<String>,
    audio_backend: String,
    audio_devices: Vec<AudioDevice>,
    audio_diagnostics: Vec<String>,
    window_click_tracking_available: bool,
    window_click_tracking_reason: String,
    system_loopback_available: bool,
    system_loopback_reason: String,
}

#[tauri::command]
fn detect_profile() -> CaptureProfile { CaptureProfile::detect_for_gui() }


#[tauri::command]
fn runtime_readiness() -> RuntimeReadiness {
    let profile = CaptureProfile::detect_for_gui();
    let ffmpeg_path = profile.ffmpeg_path.clone();
    let ffprobe_path = resolve_ffprobe_path(ffmpeg_path.as_deref());

    let ffmpeg_available = ffmpeg_path.as_deref()
        .is_some_and(|path| executable_responds(Path::new(path)));
    let ffprobe_available = ffprobe_path.as_deref()
        .is_some_and(executable_responds);

    let (audio_backend, audio_devices, audio_diagnostics, audio_enumeration_succeeded) =
        match enumerate_audio_devices_for_gui(ffmpeg_path.as_deref()) {
            Ok(enumeration) => (enumeration.backend, enumeration.devices, enumeration.diagnostics, true),
            Err(error) => (default_audio_backend().to_owned(), Vec::new(), vec![error], false),
        };
    let system_loopback_available = audio_devices.iter().any(|device| device.is_system_output);
    let loopback_reason = if audio_enumeration_succeeded {
        system_loopback_reason(system_loopback_available)
    } else {
        format!(
            "Loopback availability could not be confirmed because audio-source enumeration failed: {}",
            audio_diagnostics.join(" ")
        )
    };

    RuntimeReadiness {
        profile,
        ffmpeg_available,
        ffmpeg_path,
        ffprobe_available,
        ffprobe_path: ffprobe_path.map(|path| path.to_string_lossy().into_owned()),
        audio_backend,
        audio_devices,
        audio_diagnostics,
        window_click_tracking_available: false,
        window_click_tracking_reason: window_click_tracking_reason(),
        system_loopback_available,
        system_loopback_reason: loopback_reason,
    }
}

#[tauri::command]
fn enumerate_audio_sources() -> Result<clipforge_core::AudioDeviceEnumeration, String> {
    let profile = CaptureProfile::detect_for_gui();
    enumerate_audio_devices_for_gui(profile.ffmpeg_path.as_deref())
}

#[tauri::command(rename_all = "camelCase")]
fn start_recording(
    app: AppHandle,
    state: State<'_, AppState>,
    target: String,
    system_audio: bool,
    microphone: bool,
    preset: String,
    system_audio_device: Option<String>,
    microphone_device: Option<String>,
    window_title: Option<String>,
    window_handle: Option<String>,
    window_id: Option<String>,
    region: Option<CaptureRegion>,
) -> Result<RecordingInfo, String> {
    start_recording_inner(
        &app, state.inner(), &target, system_audio, microphone, &preset,
        system_audio_device.as_deref(), microphone_device.as_deref(),
        window_title.as_deref(), window_handle.as_deref(), window_id.as_deref(), region,
    )
}

#[tauri::command]
fn stop_recording(app: AppHandle, state: State<'_, AppState>) -> Result<RecordingInfo, String> {
    stop_recording_inner(&app, state.inner())
}

#[tauri::command]
fn list_recordings() -> Result<Vec<RecordingInfo>, String> {
    let folder = recordings_directory();
    if !folder.exists() { return Ok(Vec::new()); }
    let mut items = Vec::new();
    for entry in fs::read_dir(&folder).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        if !path.is_file() || !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("mkv")) { continue; }
        let metadata = entry.metadata().map_err(|error| error.to_string())?;
        let created_at = metadata.modified().ok().and_then(|m| m.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs()).unwrap_or_default();
        items.push(RecordingInfo {
            path: path.to_string_lossy().into_owned(),
            file_name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            created_at, duration_secs: 0, profile_name: "Saved recording".to_owned(), warning: None,
        });
    }
    items.sort_by(|left, right| right.created_at.cmp(&left.created_at));
    Ok(items)
}

#[tauri::command(rename_all = "camelCase")]
fn lossless_trim(input_path: String, output_path: String, start_secs: u64, duration_secs: Option<u32>) -> Result<String, String> {
    let input = validate_recording_file(&input_path)?;
    let output = validate_output_file(&output_path, "mkv")?;
    let profile = CaptureProfile::detect_for_gui();
    let ffmpeg = profile.ffmpeg_path.ok_or_else(|| "FFmpeg is not available. Bundle FFmpeg with the installer or place ffmpeg.exe beside FrameLite.exe (or add it to PATH).".to_owned())?;
    let args = build_ffmpeg_lossless_trim_args(&input.to_string_lossy(), &output.to_string_lossy(), start_secs, duration_secs);
    let status = media_tool_command(ffmpeg).args(&args).status().map_err(|error| format!("Could not start FFmpeg: {error}"))?;
    if !status.success() { return Err(format!("FFmpeg could not create the trimmed file (exit status {status}).")); }
    Ok(output.to_string_lossy().into_owned())
}
#[tauri::command(rename_all = "camelCase")]
fn lossless_trim_ms(input_path: String, output_path: String, start_ms: u64, duration_ms: u64) -> Result<String, String> {
    if duration_ms == 0 {
        return Err("Trim duration must be greater than zero.".to_owned());
    }
    let input = validate_recording_file(&input_path)?;
    let output = validate_output_file(&output_path, "mkv")?;
    let profile = CaptureProfile::detect_for_gui();
    let ffmpeg = profile.ffmpeg_path.ok_or_else(|| "FFmpeg is not available. Bundle FFmpeg with the installer or place ffmpeg.exe beside FrameLite.exe (or add it to PATH).".to_owned())?;
    let total_ms = (probe_duration(&ffmpeg, &input)? * 1000.0).floor() as u64;
    if start_ms >= total_ms || start_ms.saturating_add(duration_ms) > total_ms {
        return Err("Trim range extends beyond the source recording duration.".to_owned());
    }
    let args = build_ffmpeg_lossless_trim_args_ms(&input.to_string_lossy(), &output.to_string_lossy(), start_ms, duration_ms);
    let status = media_tool_command(&ffmpeg).args(&args).status().map_err(|error| format!("Could not start FFmpeg: {error}"))?;
    if !status.success() { return Err(format!("FFmpeg could not create the trimmed file (exit status {status}).")); }
    if let Err(error) = preserve_trimmed_sidecar(&input, &output, start_ms, duration_ms) {
        eprintln!("The trimmed video was saved, but its Auto-Zoom sidecar could not be preserved: {error}");
    }
    Ok(output.to_string_lossy().into_owned())
}

fn preserve_trimmed_sidecar(input: &Path, output: &Path, start_ms: u64, duration_ms: u64) -> Result<(), String> {
    let mut source_sidecar = input.to_path_buf();
    source_sidecar.set_extension("sidecar.jsonl");
    if !source_sidecar.is_file() {
        return Ok(());
    }
    let timeline = SidecarTimeline::from_path(&source_sidecar)
        .map_err(|error| format!("could not parse {}: {error}", source_sidecar.display()))?;
    let end_ms = start_ms.saturating_add(duration_ms);
    let lines = timeline.events().iter()
        .filter(|event| event.t_ms >= start_ms && event.t_ms <= end_ms)
        .map(|event| {
            let mut rebased = *event;
            rebased.t_ms -= start_ms;
            serde_json::to_string(&rebased).map_err(|error| error.to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut destination_sidecar = output.to_path_buf();
    destination_sidecar.set_extension("sidecar.jsonl");
    let contents = if lines.is_empty() { String::new() } else { format!("{}\n", lines.join("\n")) };
    fs::write(&destination_sidecar, contents)
        .map_err(|error| format!("could not write {}: {error}", destination_sidecar.display()))
}


#[tauri::command]
fn open_editor(app: AppHandle, path: String) -> Result<(), String> {
    validate_recording_file(&path)?;
    let window = app.get_webview_window(EDITOR_WINDOW).ok_or_else(|| "The FrameLite Editor window is not configured.".to_owned())?;
    window.show().map_err(|error| format!("Could not show the Editor: {error}"))?;
    window.set_focus().map_err(|error| format!("Could not focus the Editor: {error}"))?;
    let _ = app.emit_to(EDITOR_WINDOW, "editor-open-recording", path);
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
fn load_editor_timeline(input_path: String) -> Result<EditorTimeline, String> {
    let recording = validate_recording_file(&input_path)?;
    let mut sidecar = recording.clone();
    sidecar.set_extension("sidecar.jsonl");
    let profile = CaptureProfile::detect_for_gui();
    let ffmpeg = profile.ffmpeg_path.as_deref().ok_or_else(|| "FFmpeg is not available. Bundle FFmpeg with the installer or place ffmpeg.exe beside FrameLite.exe (or add it to PATH).".to_owned())?;
    let duration_secs = probe_duration(ffmpeg, &recording)?;
    let video_keyframes_ms = probe_video_keyframes_ms(ffmpeg, &recording)?;
    if !sidecar.exists() {
        return Ok(EditorTimeline {
            has_sidecar: false, event_count: 0, duration_secs, video_keyframes_ms, keyframes: Vec::new(),
        });
    }
    let (source_width, source_height) = probe_video_dimensions(ffmpeg, &recording)?;
    let timeline = SidecarTimeline::from_path(&sidecar).map_err(|error| format!("Could not parse the cursor sidecar: {error}"))?;
    let event_count = timeline.events().len();
    let keyframes = timeline.auto_zoom_keyframes(source_width, source_height);
    Ok(EditorTimeline { has_sidecar: true, event_count, duration_secs, video_keyframes_ms, keyframes })
}

#[tauri::command(rename_all = "camelCase")]
fn export_recording(
    input_path: String,
    preset: String,
    background: String,
    wallpaper_path: Option<String>,
    auto_zoom: bool,
) -> Result<String, String> {
    let input = validate_recording_file(&input_path)?;
    let profile = CaptureProfile::detect_for_gui();
    let ffmpeg = profile.ffmpeg_path.clone().ok_or_else(|| "FFmpeg is not available. Bundle FFmpeg with the installer or place ffmpeg.exe beside FrameLite.exe (or add it to PATH).".to_owned())?;
    let export_preset = match preset.as_str() {
        "original" => ExportPreset::Original,
        "youtube_1080p" => ExportPreset::YouTube1080p,
        "discord_25mb" => ExportPreset::Discord25Mb,
        "discord_10mb" => ExportPreset::Discord10Mb,
        _ => return Err("Unknown export preset. Choose Original, YouTube 1080p, Discord 25 MB, or Discord 10 MB.".to_owned()),
    };
    let duration = if matches!(export_preset, ExportPreset::Discord25Mb | ExportPreset::Discord10Mb) {
        probe_duration(&ffmpeg, &input)?
    } else {
        1.0
    };
    let background_preset = if matches!(export_preset, ExportPreset::Original) {
        BackgroundPreset::None
    } else {
        match background.as_str() {
            "none" => BackgroundPreset::None,
            "blur" => BackgroundPreset::Blur,
            "gradient" => BackgroundPreset::Gradient,
            "wallpaper" => {
                let path = wallpaper_path.as_deref().filter(|path| !path.trim().is_empty())
                    .ok_or_else(|| "Choose a wallpaper image before exporting.".to_owned())?;
                let path = PathBuf::from(path).canonicalize().map_err(|error| format!("Could not open the wallpaper image: {error}"))?;
                if !path.is_file() { return Err("The selected wallpaper is not a file.".to_owned()); }
                BackgroundPreset::Wallpaper(path.to_string_lossy().into_owned())
            }
            _ => return Err("Unknown background preset. Choose Blur, Gradient, Wallpaper, or None.".to_owned()),
        }
    };
    let mut sidecar = input.clone();
    sidecar.set_extension("sidecar.jsonl");
    let keyframes = if auto_zoom && !matches!(export_preset, ExportPreset::Original) && sidecar.is_file() {
        let (source_width, source_height) = probe_video_dimensions(&ffmpeg, &input)?;
        SidecarTimeline::from_path(&sidecar).map_err(|error| format!("Could not parse the cursor sidecar: {error}"))?
            .auto_zoom_keyframes(source_width, source_height)
    } else { Vec::<ZoomKeyframe>::new() };

    let stem = input.file_stem().unwrap_or_default().to_string_lossy();
    let suffix = match export_preset {
        ExportPreset::Original => "original",
        ExportPreset::YouTube1080p => "youtube-1080p",
        ExportPreset::Discord25Mb => "discord-25mb",
        ExportPreset::Discord10Mb => "discord-10mb",
    };
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|error| error.to_string())?.as_millis();
    let extension = if matches!(export_preset, ExportPreset::Original) { "mkv" } else { "mp4" };
    let output = recordings_directory().join(format!("{stem}.{suffix}-{now}.{extension}"));
    let audio_track_count = if matches!(export_preset, ExportPreset::Discord25Mb | ExportPreset::Discord10Mb) {
        probe_audio_stream_count(&ffmpeg, &input)?
    } else { 1 };
    let args = build_ffmpeg_export_args_with_audio_tracks(
        &input.to_string_lossy(), &output.to_string_lossy(), duration, profile.fps,
        export_preset, &background_preset, auto_zoom, &keyframes, audio_track_count,
    )?;
    let status = media_tool_command(ffmpeg).args(&args).status().map_err(|error| format!("Could not start the export: {error}"))?;
    if !status.success() { return Err(format!("FFmpeg export failed with status {status}. The source recording was not changed.")); }
    Ok(output.to_string_lossy().into_owned())
}

#[tauri::command]
fn delete_recording(path: String) -> Result<(), String> {
    let canonical = validate_recording_file(&path)?;
    fs::remove_file(&canonical).map_err(|error| error.to_string())?;
    let mut sidecar = canonical;
    sidecar.set_extension("sidecar.jsonl");
    let _ = fs::remove_file(sidecar);
    Ok(())
}

fn capture_target_from_request(
    target: &str, title: Option<&str>, handle: Option<&str>, window_id: Option<&str>, region: Option<CaptureRegion>,
) -> Result<CaptureTarget, String> {
    match target {
        "screen" => Ok(CaptureTarget::Screen),
        "window" => Ok(CaptureTarget::Window {
            title: title.map(str::to_owned), handle: handle.map(str::to_owned), window_id: window_id.map(str::to_owned),
        }),
        "region" => {
            let region = region.ok_or_else(|| "Region capture needs x, y, width, and height. Set a valid crop rectangle.".to_owned())?;
            Ok(CaptureTarget::Region { x: region.x, y: region.y, width: region.width, height: region.height, display: None })
        }
        _ => Err("Unknown capture target. Choose Screen, Window, or Region.".to_owned()),
    }
}

fn audio_config_for_selection(
    profile: &CaptureProfile, system_audio: bool, microphone: bool,
    system_device: Option<&str>, microphone_device: Option<&str>,
) -> Result<Option<AudioCaptureConfig>, String> {
    if !system_audio && !microphone { return Ok(None); }
    let enumeration = enumerate_audio_devices_for_gui(profile.ffmpeg_path.as_deref())?;
    let mut tracks = Vec::new();
    if system_audio {
        let selected = system_device.ok_or_else(|| "System Audio is enabled. Select an available system-output/loopback source first.".to_owned())?;
        tracks.push(audio_track(&enumeration.devices, selected, "System Audio")?);
    }
    if microphone {
        let selected = microphone_device.ok_or_else(|| "Microphone is enabled. Select an available microphone first.".to_owned())?;
        tracks.push(audio_track(&enumeration.devices, selected, "Microphone")?);
    }
    if tracks.len() == 2 && tracks[0].input == tracks[1].input {
        return Err("System Audio and Microphone must use different devices to keep separate MKV tracks.".to_owned());
    }
    Ok(Some(AudioCaptureConfig::new(tracks)))
}

fn audio_track(devices: &[AudioDevice], selected_id: &str, title: &str) -> Result<AudioTrack, String> {
    let device = devices.iter().find(|device| device.id == selected_id)
        .ok_or_else(|| format!("The selected {title} device is no longer available. Refresh the device list and select it again."))?;
    if title == "System Audio" && !device.is_system_output {
        return Err(format!("'{}' is not identified as an output-monitor/loopback device. Select a system monitor source (for example a .monitor source on Linux or Stereo Mix on Windows). WASAPI loopback is not wired without a native PCM producer.", device.name));
    }
    if title == "Microphone" && device.is_system_output {
        return Err(format!("'{}' is an output-monitor source, not a microphone. Choose a microphone input.", device.name));
    }
    #[cfg(target_os = "windows")]
    let input = AudioInput::WindowsDirectShow { device: device.id.clone() };
    #[cfg(target_os = "linux")]
    let input = AudioInput::LinuxPulseAudio { source: device.id.clone() };
    #[cfg(target_os = "macos")]
    let input = AudioInput::MacOsAvFoundation { audio_device: device.id.clone() };
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    return Err(format!("Audio input '{}' is not supported by this desktop build.", device.name));
    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    Ok(AudioTrack::new(input).with_title(title))
}

fn start_recording_inner(
    app: &AppHandle, state: &AppState, target_name: &str, system_audio: bool, microphone: bool, preset: &str,
    system_device: Option<&str>, microphone_device: Option<&str>,
    window_title: Option<&str>, window_handle: Option<&str>, window_id: Option<&str>, region: Option<CaptureRegion>,
) -> Result<RecordingInfo, String> {
    let target = capture_target_from_request(target_name, window_title, window_handle, window_id, region)?;
    let mut active = state.recording.lock().map_err(|_| "Recording state is unavailable.".to_owned())?;
    if active.is_some() { return Err("A recording is already running.".to_owned()); }

    let mut profile = CaptureProfile::detect_for_gui();
    apply_preset(&mut profile, preset);
    let suspend_ui_on_record = should_suspend_quick_pill(&profile);
    let ffmpeg = profile.ffmpeg_path.as_deref()
        .ok_or_else(|| "FFmpeg is not available. Bundle FFmpeg with the installer or place ffmpeg.exe beside FrameLite.exe (or add it to PATH).".to_owned())?;
    let audio = audio_config_for_selection(&profile, system_audio, microphone, system_device, microphone_device)?;
    let folder = recordings_directory();
    fs::create_dir_all(&folder).map_err(|error| format!("Could not create the recordings folder: {error}"))?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|error| error.to_string())?.as_millis() as u64;
    let output_path = folder.join(format!("FrameLite-{now}.mkv"));
    let output_string = output_path.to_string_lossy().into_owned();
    let args = build_ffmpeg_capture_args_with_target_and_audio(&profile, &output_string, None, &target, audio.as_ref())?;
    if !matches!(&target, CaptureTarget::Screen) || audio.is_some() {
        preflight_capture_setup(ffmpeg, &profile, &target, audio.as_ref())?;
    }

    let mut child = media_tool_command(ffmpeg).args(&args).stdin(Stdio::piped()).stdout(Stdio::null())
        .stderr(Stdio::inherit()).spawn().map_err(|error| format!("Could not start FFmpeg: {error}"))?;
    let mut stdin = child.stdin.take();

    #[cfg(windows)]
    let (cursor_collector, sidecar_warning) = if matches!(&target, CaptureTarget::Window { .. }) {
        (None, Some("Click tracking for Window capture is not available yet; Auto-Zoom will be disabled for this clip.".to_owned()))
    } else {
        match SidecarWriter::for_recording(&output_path) {
            Ok(writer) => {
                let collector_result = match &target {
                    CaptureTarget::Region { x, y, width, height, .. } => CursorEventCollector::start_with_region_and_output_size(
                        writer, *x, *y, *width, *height, profile.width, profile.height,
                    ),
                    _ => CursorEventCollector::start_with_output_size(writer, profile.width, profile.height),
                };
                match collector_result {
                    Ok(collector) => (Some(collector), None),
                    Err(error) => (None, Some(format!("Cursor sidecar unavailable: {error}"))),
                }
            }
            Err(error) => (None, Some(format!("Could not create the cursor sidecar: {error}"))),
        }
    };
    #[cfg(not(windows))]
    let sidecar_warning: Option<String> = None;

    if suspend_ui_on_record {
        if let Some(window) = app.get_webview_window(QUICK_PILL) {
            if let Err(error) = window.hide() {
                let _ = stop_ffmpeg_child(&mut child, stdin.take());
                #[cfg(windows)]
                if let Some(collector) = cursor_collector { let _ = collector.stop(); }
                return Err(format!("Could not suspend the Quick-Pill for low-overhead recording: {error}"));
            }
        }
    }

    let info = RecordingInfo {
        path: output_string,
        file_name: output_path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        created_at: now, duration_secs: 0, profile_name: profile.display_name.clone(), warning: sidecar_warning,
    };
    *active = Some(RecordingSession {
        child, stdin, output_path, started_at: Instant::now(), profile_name: profile.display_name,
        suspend_ui_on_record,
        #[cfg(windows)]
        cursor_collector,
    });
    let _ = app.emit("recording-started", &info);
    Ok(info)
}

fn stop_recording_inner(app: &AppHandle, state: &AppState) -> Result<RecordingInfo, String> {
    stop_recording_inner_with_ui(app, state, true)
}

fn stop_recording_inner_with_ui(
    app: &AppHandle,
    state: &AppState,
    restore_quick_pill: bool,
) -> Result<RecordingInfo, String> {
    let mut session = {
        let mut active = state.recording.lock().map_err(|_| "Recording state is unavailable.".to_owned())?;
        active.take().ok_or_else(|| "There is no active recording.".to_owned())?
    };
    let status_result = stop_ffmpeg_child(&mut session.child, session.stdin.take());
    #[cfg(windows)]
    let cursor_result = match session.cursor_collector.take() { Some(collector) => collector.stop(), None => Ok(()) };

    // Restore regardless of process or sidecar errors, but preserve the original
    // low-overhead behavior throughout the active recording.
    if restore_quick_pill {
        if let Some(window) = app.get_webview_window(QUICK_PILL) {
            let _ = window.show();
            let _ = window.set_focus();
        }
    }
    let status = status_result.map_err(|error| format!("Could not wait for FFmpeg: {error}"))?;
    #[cfg(windows)]
    let sidecar_warning = cursor_result.err().map(|error| format!("Recording saved, but cursor sidecar finalization failed: {error}"));
    #[cfg(not(windows))]
    let sidecar_warning: Option<String> = None;

    let info = RecordingInfo {
        path: session.output_path.to_string_lossy().into_owned(),
        file_name: session.output_path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        created_at: fs::metadata(&session.output_path).ok().and_then(|m| m.modified().ok())
            .and_then(|m| m.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or_default(),
        duration_secs: session.started_at.elapsed().as_secs(),
        profile_name: session.profile_name, warning: sidecar_warning,
    };
    let _ = app.emit("recording-stopped", &info);
    if !status.success() { return Err(format!("FFmpeg stopped with exit status {status}. The output file may still be recoverable.")); }
    Ok(info)
}

fn preflight_capture_setup(
    ffmpeg_path: &str, profile: &CaptureProfile, target: &CaptureTarget, audio: Option<&AudioCaptureConfig>,
) -> Result<(), String> {
    // Build the same validated input pipeline, then replace the output with a
    // single null frame. This catches stale window titles/handles before the
    // live recording starts and before suspend_ui_on_record hides the Quick-Pill.
    let mut args = build_ffmpeg_capture_args_with_target_and_audio(profile, "framelite-setup-probe.mkv", Some(1), target, audio)?;
    if args.len() < 3 || args[args.len() - 3] != "-f" || args[args.len() - 2] != "matroska" {
        return Err("Could not construct a safe capture setup validation command.".to_owned());
    }
    args.truncate(args.len() - 3);
    args.extend(["-frames:v".to_owned(), "1".to_owned(), "-f".to_owned(), "null".to_owned(), "-".to_owned()]);
    let output = media_tool_command(ffmpeg_path).args(["-loglevel", "error"]).args(&args).output()
        .map_err(|error| format!("Could not validate the selected video/audio capture inputs: {error}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(format!("The selected capture input could not be opened. Check the window title/handle/X11 id or crop rectangle, and verify the selected audio devices are still connected. FFmpeg: {detail}"));
    }
    Ok(())
}


fn should_suspend_quick_pill(profile: &CaptureProfile) -> bool {
    profile.suspend_ui_on_record
        || matches!(profile.tier, HardwareTier::SoftwareOnly | HardwareTier::IGpuSafe)
}

fn resolve_ffprobe_path(ffmpeg_path: Option<&str>) -> Option<PathBuf> {
    let executable_name = if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" };

    if let Some(ffmpeg_path) = ffmpeg_path {
        if let Some(ffmpeg_dir) = Path::new(ffmpeg_path).parent() {
            let sibling = ffmpeg_dir.join(executable_name);
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    }

    if let Some(executable_dir) = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
    {
        let bundled = executable_dir.join(executable_name);
        if bundled.is_file() {
            return Some(bundled);
        }
    }

    let path_value = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&path_value) {
        let candidate = directory.join(executable_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn executable_responds(path: &Path) -> bool {
    path.is_file()
        && media_tool_command(path)
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
}

fn default_audio_backend() -> &'static str {
    #[cfg(target_os = "windows")]
    { "windows_directshow" }
    #[cfg(target_os = "linux")]
    { "linux_pulse" }
    #[cfg(target_os = "macos")]
    { "macos_avfoundation" }
    #[cfg(target_os = "android")]
    { "android_native" }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos", target_os = "android")))]
    { "unsupported" }
}

fn window_click_tracking_reason() -> String {
    #[cfg(target_os = "windows")]
    {
        "Window click-tracking is not available yet: FrameLite does not map window-origin coordinates into the recorded frame. Screen and Region click sidecars are supported.".to_owned()
    }
    #[cfg(not(target_os = "windows"))]
    {
        "Native click sidecars are currently collected for Windows Screen and Region capture only. Window tracking and native collection on this platform are not implemented yet.".to_owned()
    }
}

fn system_loopback_reason(available: bool) -> String {
    if available {
        return "A driver/server-exposed loopback or monitor source was detected. Select that source under System Audio.".to_owned();
    }

    #[cfg(target_os = "windows")]
    {
        "No DirectShow loopback source is exposed by this driver. WASAPI loopback still needs a native PCM-to-pipe producer and is not silently substituted.".to_owned()
    }
    #[cfg(target_os = "linux")]
    {
        "No PulseAudio/PipeWire .monitor source was listed. Check the Pulse-compatible server and whether a monitor source is exposed.".to_owned()
    }
    #[cfg(target_os = "macos")]
    {
        "No virtual loopback input was detected. macOS system audio normally needs a virtual device such as BlackHole.".to_owned()
    }
    #[cfg(target_os = "android")]
    {
        "Desktop loopback enumeration is unavailable on Android; system capture uses the Android MediaProjection flow.".to_owned()
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos", target_os = "android")))]
    {
        "System loopback capture is not supported on this platform.".to_owned()
    }
}

fn probe_duration(ffmpeg_path: &str, input: &Path) -> Result<f64, String> {
    let probe = resolve_ffprobe_path(Some(ffmpeg_path))
        .ok_or_else(|| "ffprobe is not available. Place ffprobe.exe beside ffmpeg.exe or add it to PATH.".to_owned())?;
    let output = media_tool_command(&probe).args(["-v", "error", "-show_format", "-show_entries", "format=duration",
        "-of", "default=noprint_wrappers=1:nokey=1"]).arg(input).output()
        .map_err(|error| format!("Could not run ffprobe ({}) to read the clip duration: {error}", probe.display()))?;
    if !output.status.success() { return Err(format!("ffprobe could not read the recording: {}", String::from_utf8_lossy(&output.stderr).trim())); }
    String::from_utf8_lossy(&output.stdout).trim().parse::<f64>()
        .map_err(|_| "ffprobe returned an invalid media duration; try reopening the clip after recording finishes.".to_owned())
}

fn probe_video_keyframes_ms(ffmpeg_path: &str, input: &Path) -> Result<Vec<u64>, String> {
    let probe = resolve_ffprobe_path(Some(ffmpeg_path))
        .ok_or_else(|| "ffprobe is not available. Place ffprobe.exe beside ffmpeg.exe or add it to PATH.".to_owned())?;
    let output = media_tool_command(&probe)
        .args(["-v", "error", "-select_streams", "v:0", "-skip_frame", "nokey", "-show_frames",
            "-show_entries", "frame=best_effort_timestamp_time", "-of", "csv=p=0"])
        .arg(input)
        .output()
        .map_err(|error| format!("Could not run ffprobe ({}) to index video keyframes: {error}", probe.display()))?;
    if !output.status.success() {
        return Err(format!("ffprobe could not index video keyframes: {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    let mut timestamps = String::from_utf8_lossy(&output.stdout).lines()
        .filter_map(|line| line.trim().parse::<f64>().ok())
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
        .map(|seconds| (seconds * 1000.0).round() as u64)
        .collect::<Vec<_>>();
    timestamps.sort_unstable();
    timestamps.dedup();
    Ok(timestamps)
}

fn probe_audio_stream_count(ffmpeg_path: &str, input: &Path) -> Result<u32, String> {
    let probe = resolve_ffprobe_path(Some(ffmpeg_path))
        .ok_or_else(|| "ffprobe is not available. Place ffprobe.exe beside ffmpeg.exe or add it to PATH.".to_owned())?;
    let output = media_tool_command(&probe)
        .args(["-v", "error", "-select_streams", "a", "-show_entries", "stream=index", "-of", "csv=p=0"])
        .arg(input).output()
        .map_err(|error| format!("Could not run ffprobe ({}) to count audio streams: {error}", probe.display()))?;
    if !output.status.success() {
        return Err(format!("ffprobe could not count audio streams: {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).lines().filter(|line| !line.trim().is_empty()).count() as u32)
}

fn probe_video_dimensions(ffmpeg_path: &str, input: &Path) -> Result<(u32, u32), String> {
    let probe = resolve_ffprobe_path(Some(ffmpeg_path))
        .ok_or_else(|| "ffprobe is not available. Place ffprobe.exe beside ffmpeg.exe or add it to PATH.".to_owned())?;
    let output = media_tool_command(&probe)
        .args(["-v", "error", "-select_streams", "v:0", "-show_streams", "-show_entries", "stream=width,height", "-of", "csv=s=x:p=0"])
        .arg(input)
        .output()
        .map_err(|error| format!("Could not run ffprobe ({}) to read the video dimensions: {error}", probe.display()))?;
    if !output.status.success() {
        return Err(format!("ffprobe could not read the recording dimensions: {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    let dimensions = String::from_utf8_lossy(&output.stdout);
    let (width, height) = dimensions.trim().split_once('x')
        .ok_or_else(|| "ffprobe returned invalid video dimensions.".to_owned())?;
    let width = width.parse::<u32>().map_err(|_| "ffprobe returned an invalid video width.".to_owned())?;
    let height = height.parse::<u32>().map_err(|_| "ffprobe returned an invalid video height.".to_owned())?;
    if width == 0 || height == 0 { return Err("ffprobe returned zero-sized video dimensions.".to_owned()); }
    Ok((width, height))
}

fn validate_recording_file(path: &str) -> Result<PathBuf, String> {
    let requested = PathBuf::from(path);
    if !requested.is_file() || !requested.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("mkv")) {
        return Err("Only existing FrameLite MKV recordings can be edited.".to_owned());
    }
    let base = recordings_directory().canonicalize().map_err(|error| format!("Could not resolve the recordings folder: {error}"))?;
    let canonical = requested.canonicalize().map_err(|error| format!("Could not resolve the recording: {error}"))?;
    if canonical.parent() != Some(base.as_path()) { return Err("The selected file is outside the FrameLite recordings folder.".to_owned()); }
    Ok(canonical)
}

fn validate_output_file(path: &str, extension: &str) -> Result<PathBuf, String> {
    let requested = PathBuf::from(path);
    if !requested.extension().is_some_and(|ext| ext.eq_ignore_ascii_case(extension)) {
        return Err(format!("The output file must use the .{extension} extension."));
    }
    let base = recordings_directory().canonicalize().map_err(|error| format!("Could not resolve the recordings folder: {error}"))?;
    let parent = requested.parent().unwrap_or_else(|| Path::new(".")).canonicalize()
        .map_err(|error| format!("Could not resolve the output folder: {error}"))?;
    if parent != base { return Err("The output file must stay inside the FrameLite recordings folder.".to_owned()); }
    Ok(requested)
}

fn recordings_directory() -> PathBuf {
    let base = std::env::var_os("USERPROFILE").map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    base.join("Videos").join("FrameLite")
}

fn apply_preset(profile: &mut CaptureProfile, preset: &str) {
    if profile.tier == HardwareTier::SoftwareOnly || profile.tier == HardwareTier::IGpuSafe {
        profile.width = 1280; profile.height = 720; profile.fps = 30; return;
    }
    match preset {
        "game" => { profile.width = 1920; profile.height = 1080; profile.fps = 60; }
        "tutorial" => { profile.width = 1920; profile.height = 1080; profile.fps = 30; }
        _ => { profile.width = 1280; profile.height = 720; profile.fps = 30; }
    }
}

fn toggle_recording(app: &AppHandle) {
    let state = app.state::<AppState>();
    let is_recording = state.recording.lock().map(|active| active.is_some()).unwrap_or(false);
    if is_recording {
        if let Err(error) = stop_recording_inner(app, state.inner()) { eprintln!("FrameLite stop recording failed: {error}"); }
    } else if let Err(error) = start_recording_inner(app, state.inner(), "screen", false, false, "quick_clip",
        None, None, None, None, None, None) {
        eprintln!("FrameLite start recording failed: {error}");
    }
}

fn create_tray(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let start = MenuItem::with_id(app, "start-recording", "Start Recording", true, None::<&str>)?;
    let stop = MenuItem::with_id(app, "stop-recording", "Stop Recording", true, None::<&str>)?;
    let show = MenuItem::with_id(app, "show-quick-pill", "Show Quick-Pill", true, None::<&str>)?;
    let edit = MenuItem::with_id(app, "open-editor", "Open Editor", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit FrameLite", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&start, &stop, &show, &edit, &quit])?;
    let icon = app.default_window_icon().cloned().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "FrameLite tray icon is missing"))?;

    TrayIconBuilder::new().icon(icon).tooltip("FrameLite Screen Recorder").menu(&menu).show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "start-recording" => {
                let state = app.state::<AppState>();
                if let Err(error) = start_recording_inner(app, state.inner(), "screen", false, false, "quick_clip", None, None, None, None, None, None) {
                    eprintln!("FrameLite start recording failed: {error}");
                }
            }
            "stop-recording" => {
                let state = app.state::<AppState>();
                if let Err(error) = stop_recording_inner(app, state.inner()) { eprintln!("FrameLite stop recording failed: {error}"); }
            }
            "show-quick-pill" => {
                let state = app.state::<AppState>();
                let suspended = state.recording.lock().map(|active| active.as_ref().is_some_and(|s| s.suspend_ui_on_record)).unwrap_or(true);
                if !suspended {
                    if let Some(window) = app.get_webview_window(QUICK_PILL) { let _ = window.show(); let _ = window.set_focus(); }
                }
            }
            "open-editor" => {
                if let Some(window) = app.get_webview_window(EDITOR_WINDOW) { let _ = window.show(); let _ = window.set_focus(); }
            }
            "quit" => {
                let state = app.state::<AppState>();
                if state.recording.lock().map(|active| active.is_some()).unwrap_or(false) { let _ = stop_recording_inner(app, state.inner()); }
                app.exit(0);
            }
            _ => {}
        }).build(app)?;
    Ok(())
}

fn main() {
    let shortcut_plugin = tauri_plugin_global_shortcut::Builder::new()
        .with_shortcuts(["F9"]).expect("F9 global shortcut configuration should be valid")
        .with_handler(|app, _shortcut, event| if event.state == ShortcutState::Pressed { toggle_recording(app); })
        .build();

    let app = tauri::Builder::default()
        .manage(AppState::default())
        .plugin(shortcut_plugin)
        .setup(|app| {
            create_tray(app)?;
            if let Some(window) = app.get_webview_window(QUICK_PILL) { let _ = window.set_always_on_top(true); }
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == QUICK_PILL || window.label() == EDITOR_WINDOW {
                if let WindowEvent::CloseRequested { api, .. } = event { api.prevent_close(); let _ = window.hide(); }
            }
        })
        .invoke_handler(tauri::generate_handler![
            detect_profile, runtime_readiness, enumerate_audio_sources, start_recording, stop_recording, list_recordings,
            lossless_trim, lossless_trim_ms, open_editor, load_editor_timeline, export_recording, delete_recording
        ])
        .build(tauri::generate_context!())
        .expect("error while building FrameLite");

    app.run(|app_handle, event| {
        if matches!(event, tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit) {
            let state = app_handle.state::<AppState>();
            let recording_active = state.recording.lock()
                .map(|active| active.is_some())
                .unwrap_or(false);
            if recording_active {
                if let Err(error) = stop_recording_inner_with_ui(app_handle, state.inner(), false) {
                    eprintln!("FrameLite shutdown could not finalize recording cleanly: {error}");
                }
            }
        }
    });
}

#[cfg(test)]
mod phase5_tests {
    use super::should_suspend_quick_pill;
    use clipforge_core::{CaptureProfile, HardwareTier};

    #[test]
    fn low_overhead_profiles_always_suspend_the_quick_pill_during_capture() {
        let mut profile = CaptureProfile::software_safe_default(4, None);
        assert!(should_suspend_quick_pill(&profile));

        profile.tier = HardwareTier::IGpuSafe;
        profile.suspend_ui_on_record = false;
        assert!(should_suspend_quick_pill(&profile));
    }

    #[test]
    fn dedicated_gpu_profile_keeps_the_quick_pill_visible_by_default() {
        let mut profile = CaptureProfile::software_safe_default(4, None);
        profile.tier = HardwareTier::DedicatedGpu;
        profile.suspend_ui_on_record = false;
        assert!(!should_suspend_quick_pill(&profile));
    }
}
