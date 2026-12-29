use clipforge_core::{
    build_ffmpeg_capture_args, build_ffmpeg_lossless_trim_args, CaptureProfile, HardwareTier,
};
use serde::Serialize;
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::Mutex,
    time::{Instant, SystemTime, UNIX_EPOCH},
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

#[derive(Default)]
struct AppState {
    recording: Mutex<Option<RecordingSession>>,
}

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
}

#[tauri::command]
fn detect_profile() -> CaptureProfile {
    CaptureProfile::detect()
}

#[tauri::command(rename_all = "camelCase")]
fn start_recording(
    app: AppHandle,
    state: State<'_, AppState>,
    target: String,
    system_audio: bool,
    microphone: bool,
    preset: String,
) -> Result<RecordingInfo, String> {
    start_recording_inner(&app, state.inner(), &target, system_audio, microphone, &preset)
}

#[tauri::command]
fn stop_recording(app: AppHandle, state: State<'_, AppState>) -> Result<RecordingInfo, String> {
    stop_recording_inner(&app, state.inner())
}

#[tauri::command]
fn list_recordings() -> Result<Vec<RecordingInfo>, String> {
    let folder = recordings_directory();
    if !folder.exists() {
        return Ok(Vec::new());
    }

    let mut items = Vec::new();
    for entry in fs::read_dir(&folder).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        if !path.is_file()
            || !path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("mkv"))
        {
            continue;
        }

        let metadata = entry.metadata().map_err(|error| error.to_string())?;
        let created_at = metadata
            .modified()
            .ok()
            .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs())
            .unwrap_or_default();
        let file_name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();

        items.push(RecordingInfo {
            path: path.to_string_lossy().into_owned(),
            file_name,
            created_at,
            duration_secs: 0,
            profile_name: "Saved recording".to_owned(),
        });
    }

    items.sort_by(|left, right| right.created_at.cmp(&left.created_at));
    Ok(items)
}

#[tauri::command(rename_all = "camelCase")]
fn lossless_trim(
    input_path: String,
    output_path: String,
    start_secs: u64,
    duration_secs: Option<u32>,
) -> Result<String, String> {
    let input = PathBuf::from(&input_path);
    if !input.is_file() {
        return Err("The source recording could not be found.".to_owned());
    }

    let profile = CaptureProfile::detect();
    let ffmpeg = profile
        .ffmpeg_path
        .ok_or_else(|| "FFmpeg is not available. Add ffmpeg.exe beside FrameLite or to PATH.".to_owned())?;
    let args = build_ffmpeg_lossless_trim_args(
        &input_path,
        &output_path,
        start_secs,
        duration_secs,
    );

    let status = Command::new(ffmpeg)
        .args(&args)
        .status()
        .map_err(|error| format!("Could not start FFmpeg: {error}"))?;

    if !status.success() {
        return Err(format!("FFmpeg could not create the trimmed file (exit status {status})."));
    }

    Ok(output_path)
}

#[tauri::command]
fn delete_recording(path: String) -> Result<(), String> {
    let requested = PathBuf::from(&path);
    if !requested.is_file()
        || !requested.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("mkv"))
    {
        return Err("Only existing FrameLite MKV recordings can be deleted.".to_owned());
    }

    let base = recordings_directory()
        .canonicalize()
        .map_err(|error| format!("Could not resolve the recordings folder: {error}"))?;
    let canonical = requested
        .canonicalize()
        .map_err(|error| format!("Could not resolve the recording: {error}"))?;
    if canonical.parent() != Some(base.as_path()) {
        return Err("The selected file is outside the FrameLite recordings folder.".to_owned());
    }

    fs::remove_file(&canonical).map_err(|error| error.to_string())?;
    let mut sidecar = canonical;
    sidecar.set_extension("sidecar.jsonl");
    let _ = fs::remove_file(sidecar);
    Ok(())
}

fn start_recording_inner(
    app: &AppHandle,
    state: &AppState,
    target: &str,
    system_audio: bool,
    microphone: bool,
    preset: &str,
) -> Result<RecordingInfo, String> {
    if target != "screen" {
        return Err("Window and Region capture need OS-specific selectors and are not enabled yet. Choose Screen for this build.".to_owned());
    }
    if system_audio || microphone {
        return Err("Audio toggles are scaffolded, but native device discovery/capture is not connected yet. Turn off audio inputs for screen-only recording.".to_owned());
    }

    let mut active = state
        .recording
        .lock()
        .map_err(|_| "Recording state is unavailable.".to_owned())?;
    if active.is_some() {
        return Err("A recording is already running.".to_owned());
    }

    let mut profile = CaptureProfile::detect();
    apply_preset(&mut profile, preset);
    let ffmpeg = profile
        .ffmpeg_path
        .as_deref()
        .ok_or_else(|| "FFmpeg is not available. Add ffmpeg.exe beside FrameLite or to PATH.".to_owned())?;

    let folder = recordings_directory();
    fs::create_dir_all(&folder)
        .map_err(|error| format!("Could not create the recordings folder: {error}"))?;

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_millis() as u64;
    let output_path = folder.join(format!("FrameLite-{now}.mkv"));
    let output_string = output_path.to_string_lossy().into_owned();
    let args = build_ffmpeg_capture_args(&profile, &output_string, None);
    if args.is_empty() {
        return Err("Screen capture is not supported on this desktop platform.".to_owned());
    }

    let mut child = Command::new(ffmpeg)
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|error| format!("Could not start FFmpeg: {error}"))?;
    let stdin = child.stdin.take();

    #[cfg(windows)]
    let cursor_collector = match SidecarWriter::for_recording(&output_path) {
        Ok(writer) => match CursorEventCollector::start(writer) {
            Ok(collector) => Some(collector),
            Err(error) => {
                eprintln!("FrameLite cursor collection unavailable: {error}");
                None
            }
        },
        Err(error) => {
            eprintln!("Could not create the cursor sidecar: {error}");
            None
        }
    };

    if profile.suspend_ui_on_record {
        if let Some(window) = app.get_webview_window(QUICK_PILL) {
            if let Err(error) = window.hide() {
                let _ = child.kill();
                let _ = child.wait();
                #[cfg(windows)]
                if let Some(collector) = cursor_collector {
                    let _ = collector.stop();
                }
                return Err(format!("Could not suspend the Quick-Pill for low-overhead recording: {error}"));
            }
        }
    }

    let file_name = output_path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let info = RecordingInfo {
        path: output_string,
        file_name,
        created_at: now,
        duration_secs: 0,
        profile_name: profile.display_name.clone(),
    };

    *active = Some(RecordingSession {
        child,
        stdin,
        output_path,
        started_at: Instant::now(),
        profile_name: profile.display_name,
        suspend_ui_on_record: profile.suspend_ui_on_record,
        #[cfg(windows)]
        cursor_collector,
    });
    let _ = app.emit("recording-started", &info);

    Ok(info)
}

fn stop_recording_inner(app: &AppHandle, state: &AppState) -> Result<RecordingInfo, String> {
    let mut session = {
        let mut active = state
            .recording
            .lock()
            .map_err(|_| "Recording state is unavailable.".to_owned())?;
        active.take().ok_or_else(|| "There is no active recording.".to_owned())?
    };

    if let Some(mut stdin) = session.stdin.take() {
        // FFmpeg's interactive quit command finalizes the Matroska index.
        let _ = stdin.write_all(b"q\\n");
    }

    let status_result = session.child.wait();

    #[cfg(windows)]
    let cursor_result = match session.cursor_collector.take() {
        Some(collector) => collector.stop(),
        None => Ok(()),
    };

    // Always restore the Quick-Pill, including when FFmpeg or sidecar finalization fails.
    if let Some(window) = app.get_webview_window(QUICK_PILL) {
        let _ = window.show();
        let _ = window.set_focus();
    }

    let status = status_result
        .map_err(|error| format!("Could not wait for FFmpeg: {error}"))?;
    #[cfg(windows)]
    cursor_result.map_err(|error| format!("Could not flush cursor events: {error}"))?;

    let file_name = session.output_path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let created_at = fs::metadata(&session.output_path)
        .ok()
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs())
        .unwrap_or_default();

    let info = RecordingInfo {
        path: session.output_path.to_string_lossy().into_owned(),
        file_name,
        created_at,
        duration_secs: session.started_at.elapsed().as_secs(),
        profile_name: session.profile_name,
    };
    let _ = app.emit("recording-stopped", &info);

    if !status.success() {
        return Err(format!("FFmpeg stopped with exit status {status}. The output file may still be recoverable."));
    }

    Ok(info)
}

fn apply_preset(profile: &mut CaptureProfile, preset: &str) {
    // Never raise software-only or iGPU-safe captures above the safe 720p30 tier.
    if profile.tier == HardwareTier::SoftwareOnly || profile.tier == HardwareTier::IGpuSafe {
        profile.width = 1280;
        profile.height = 720;
        profile.fps = 30;
        return;
    }

    match preset {
        "game" => {
            profile.width = 1920;
            profile.height = 1080;
            profile.fps = 60;
        }
        "tutorial" => {
            profile.width = 1920;
            profile.height = 1080;
            profile.fps = 30;
        }
        _ => {
            profile.width = 1280;
            profile.height = 720;
            profile.fps = 30;
        }
    }
}

fn recordings_directory() -> PathBuf {
    let base = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    base.join("Videos").join("FrameLite")
}

fn toggle_recording(app: &AppHandle) {
    let state = app.state::<AppState>();
    let is_recording = state
        .recording
        .lock()
        .map(|active| active.is_some())
        .unwrap_or(false);

    if is_recording {
        if let Err(error) = stop_recording_inner(app, state.inner()) {
            eprintln!("FrameLite stop recording failed: {error}");
        }
    } else if let Err(error) = start_recording_inner(app, state.inner(), "screen", false, false, "quick_clip") {
        eprintln!("FrameLite start recording failed: {error}");
    }
}

fn create_tray(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let start = MenuItem::with_id(app, "start-recording", "Start Recording", true, None::<&str>)?;
    let stop = MenuItem::with_id(app, "stop-recording", "Stop Recording", true, None::<&str>)?;
    let show = MenuItem::with_id(app, "show-quick-pill", "Show Quick-Pill", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit FrameLite", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&start, &stop, &show, &quit])?;
    let icon = app.default_window_icon().cloned().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::NotFound, "FrameLite tray icon is missing")
    })?;

    TrayIconBuilder::new()
        .icon(icon)
        .tooltip("FrameLite Screen Recorder")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "start-recording" => {
                let state = app.state::<AppState>();
                if let Err(error) = start_recording_inner(app, state.inner(), "screen", false, false, "quick_clip") {
                    eprintln!("FrameLite start recording failed: {error}");
                }
            }
            "stop-recording" => {
                let state = app.state::<AppState>();
                if let Err(error) = stop_recording_inner(app, state.inner()) {
                    eprintln!("FrameLite stop recording failed: {error}");
                }
            }
            "show-quick-pill" => {
                let state = app.state::<AppState>();
                let suspended_for_capture = state
                    .recording
                    .lock()
                    .map(|active| active.as_ref().is_some_and(|session| session.suspend_ui_on_record))
                    .unwrap_or(true);

                // Do not override automatic Quick-Pill suspension on low-overhead profiles.
                if !suspended_for_capture {
                    if let Some(window) = app.get_webview_window(QUICK_PILL) {
                        let _ = window.show();
                        let _ = window.set_focus();
                    }
                }
            }
            "quit" => {
                let state = app.state::<AppState>();
                let is_recording = state.recording.lock().map(|active| active.is_some()).unwrap_or(false);
                if is_recording {
                    let _ = stop_recording_inner(app, state.inner());
                }
                app.exit(0);
            }
            _ => {}
        })
        .build(app)?;

    Ok(())
}

fn main() {
    let shortcut_plugin = tauri_plugin_global_shortcut::Builder::new()
        .with_shortcuts(["F9"])
        .expect("F9 global shortcut configuration should be valid")
        .with_handler(|app, _shortcut, event| {
            if event.state == ShortcutState::Pressed {
                toggle_recording(app);
            }
        })
        .build();

    tauri::Builder::default()
        .manage(AppState::default())
        .plugin(shortcut_plugin)
        .setup(|app| {
            create_tray(app)?;
            if let Some(window) = app.get_webview_window(QUICK_PILL) {
                let _ = window.set_always_on_top(true);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == QUICK_PILL {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            detect_profile,
            start_recording,
            stop_recording,
            list_recordings,
            lossless_trim,
            delete_recording
        ])
        .run(tauri::generate_context!())
        .expect("error while running FrameLite");
}
