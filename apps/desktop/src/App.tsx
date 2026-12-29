import { useCallback, useEffect, useMemo, useState } from "react";
import { AnimatePresence, motion, useReducedMotion } from "framer-motion";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  AudioLines, Check, ChevronDown, CircleHelp, Clock3, Copy, Crop, FileVideo,
  Mic2, Monitor, PanelTop, Play, RefreshCw, Scissors, Settings2, Sparkles, Square,
  Trash2, X, WandSparkles
} from "lucide-react";
import EditorView from "./Editor";

type CaptureProfile = {
  tier: "software_only" | "i_gpu_safe" | "dedicated_gpu";
  encoder: string;
  display_name: string;
  width: number;
  height: number;
  fps: number;
  suspend_ui_on_record: boolean;
  ffmpeg_path: string | null;
  ffmpeg_video_args: string[];
};
type RecordingInfo = {
  path: string;
  fileName: string;
  createdAt: number;
  durationSecs: number;
  profileName: string;
  warning?: string | null;
};
type Target = "screen" | "window" | "region";
type AudioDevice = { id: string; name: string; backend: string; isSystemOutput: boolean };
type RuntimeReadiness = {
  profile: CaptureProfile;
  ffmpegAvailable: boolean;
  ffmpegPath: string | null;
  ffprobeAvailable: boolean;
  ffprobePath: string | null;
  audioBackend: string;
  audioDevices: AudioDevice[];
  audioDiagnostics: string[];
  windowClickTrackingAvailable: boolean;
  windowClickTrackingReason: string;
  systemLoopbackAvailable: boolean;
  systemLoopbackReason: string;
};
type Preset = "game" | "tutorial" | "quick_clip";

const springTransition = { type: "spring", stiffness: 330, damping: 28 } as const;
const lowMotionTransition = { type: "tween", duration: 0.12 } as const;

function formatTime(seconds: number) {
  const value = Math.max(0, seconds);
  const hours = Math.floor(value / 3600);
  const minutes = Math.floor((value % 3600) / 60);
  const remainder = value % 60;
  return [hours, minutes, remainder].map((part) => String(part).padStart(2, "0")).join(":");
}

function QuickPillView() {
  const prefersReducedMotion = useReducedMotion();
  const [profile, setProfile] = useState<CaptureProfile | null>(null);
  const [target, setTarget] = useState<Target>("screen");
  const [systemAudio, setSystemAudio] = useState(false);
  const [microphone, setMicrophone] = useState(false);
  const [audioDevices, setAudioDevices] = useState<AudioDevice[]>([]);
  const [audioDiagnostic, setAudioDiagnostic] = useState("");
  const [readiness, setReadiness] = useState<RuntimeReadiness | null>(null);
  const [audioLoading, setAudioLoading] = useState(false);
  const [systemAudioDevice, setSystemAudioDevice] = useState("");
  const [microphoneDevice, setMicrophoneDevice] = useState("");
  const [windowTitle, setWindowTitle] = useState("");
  const [windowHandle, setWindowHandle] = useState("");
  const [windowId, setWindowId] = useState("");
  const [regionX, setRegionX] = useState("0");
  const [regionY, setRegionY] = useState("0");
  const [regionWidth, setRegionWidth] = useState("1280");
  const [regionHeight, setRegionHeight] = useState("720");
  const [preset, setPreset] = useState<Preset>("tutorial");
  const [recording, setRecording] = useState(false);
  const [recordingStartedAt, setRecordingStartedAt] = useState<number | null>(null);
  const [elapsed, setElapsed] = useState(0);
  const [lastRecording, setLastRecording] = useState<RecordingInfo | null>(null);
  const [trimOpen, setTrimOpen] = useState(false);
  const [trimStart, setTrimStart] = useState("0");
  const [trimDuration, setTrimDuration] = useState("20");
  const [trimBusy, setTrimBusy] = useState(false);
  const [proOpen, setProOpen] = useState(false);
  const [toast, setToast] = useState("");

  const liteTier = profile?.tier === "software_only";
  const reduced = Boolean(prefersReducedMotion || liteTier);
  const motionTransition = reduced ? lowMotionTransition : springTransition;

  const notify = useCallback((message: string) => {
    setToast(message);
    window.setTimeout(() => setToast(""), 3200);
  }, []);

  const refreshRecordings = useCallback(async () => {
    try {
      await invoke<RecordingInfo[]>("list_recordings");
    } catch (error) {
      notify(String(error));
    }
  }, [notify]);

  const refreshAudioDevices = useCallback(async () => {
    setAudioLoading(true);
    try {
      const result = await invoke<RuntimeReadiness>("runtime_readiness");
      setReadiness(result);
      setProfile(result.profile);
      setAudioDevices(result.audioDevices);
      setAudioDiagnostic(result.audioDiagnostics.join(" "));
      setSystemAudioDevice((current) => result.audioDevices.some((device) => device.id === current)
        ? current : result.audioDevices.find((device) => device.isSystemOutput)?.id || "");
      setMicrophoneDevice((current) => result.audioDevices.some((device) => device.id === current)
        ? current : result.audioDevices.find((device) => !device.isSystemOutput)?.id || result.audioDevices[0]?.id || "");
    } catch (error) {
      setAudioDiagnostic(String(error));
    } finally {
      setAudioLoading(false);
    }
  }, []);

  useEffect(() => {
    refreshRecordings();
    void refreshAudioDevices();
  }, [refreshAudioDevices, refreshRecordings]);

  useEffect(() => {
    let cancelled = false;
    let unlistenStarted: (() => void) | undefined;
    let unlistenStopped: (() => void) | undefined;

    listen<RecordingInfo>("recording-started", (event) => {
      setRecording(true);
      setRecordingStartedAt(Date.now());
      notify(event.payload.warning || (event.payload.profileName + " recording started."));
    }).then((unlisten) => {
      if (cancelled) unlisten();
      else unlistenStarted = unlisten;
    }).catch((error) => notify(String(error)));

    listen<RecordingInfo>("recording-stopped", (event) => {
      setRecording(false);
      setRecordingStartedAt(null);
      setLastRecording(event.payload);
      setTrimOpen(false);
      refreshRecordings();
      notify(event.payload.warning || "Recording saved. Your preview is ready.");
    }).then((unlisten) => {
      if (cancelled) unlisten();
      else unlistenStopped = unlisten;
    }).catch((error) => notify(String(error)));

    return () => {
      cancelled = true;
      unlistenStarted?.();
      unlistenStopped?.();
    };
  }, [notify, refreshRecordings]);

  useEffect(() => {
    if (!recordingStartedAt) {
      setElapsed(0);
      return;
    }
    const update = () => setElapsed(Math.floor((Date.now() - recordingStartedAt) / 1000));
    update();
    const interval = window.setInterval(update, 250);
    return () => window.clearInterval(interval);
  }, [recordingStartedAt]);

  const onStart = useCallback(async () => {
    if (!profile) return;
    if (!readiness?.ffmpegAvailable) {
      notify("FFmpeg is not available. Bundle it with the installer or place ffmpeg.exe beside FrameLite.exe, then select Check now in Pro Mode.");
      return;
    }
    try {
      const region = target === "region" ? {
        x: Number.parseInt(regionX, 10), y: Number.parseInt(regionY, 10),
        width: Number.parseInt(regionWidth, 10), height: Number.parseInt(regionHeight, 10)
      } : null;
      const started = await invoke<RecordingInfo>("start_recording", {
        target, systemAudio, microphone, preset,
        systemAudioDevice: systemAudio ? systemAudioDevice : null,
        microphoneDevice: microphone ? microphoneDevice : null,
        windowTitle: target === "window" ? windowTitle : null,
        windowHandle: target === "window" ? (windowHandle.trim() || null) : null,
        windowId: target === "window" ? (windowId.trim() || null) : null, region
      });
      setRecording(true);
      setRecordingStartedAt(Date.now());
      notify(started.warning || (profile.suspend_ui_on_record
        ? "Recording started. Quick-Pill suspended for a smoother capture."
        : "Recording started."));
    } catch (error) {
      notify(String(error));
    }
  }, [microphone, microphoneDevice, notify, preset, profile, readiness, regionHeight, regionWidth, regionX, regionY, systemAudio, systemAudioDevice, target, windowHandle, windowId, windowTitle]);

  const onStop = useCallback(async () => {
    try {
      const finished = await invoke<RecordingInfo>("stop_recording");
      setRecording(false);
      setRecordingStartedAt(null);
      setLastRecording(finished);
      setTrimOpen(false);
      refreshRecordings();
      notify(finished.warning || "Recording saved. Your preview is ready.");
    } catch (error) {
      notify(String(error));
    }
  }, [notify, refreshRecordings]);

  const copyPath = useCallback(async (path: string) => {
    try {
      await navigator.clipboard.writeText(path);
      notify("Recording path copied.");
    } catch {
      notify("Clipboard access is unavailable.");
    }
  }, [notify]);

  const quickTrim = useCallback(async () => {
    if (!lastRecording) return;
    setTrimBusy(true);
    try {
      const duration = Number.parseInt(trimDuration, 10);
      const start = Number.parseInt(trimStart, 10);
      const outputPath = lastRecording.path.replace(/\.mkv$/i, ".trimmed.mkv");
      const result = await invoke<string>("lossless_trim", {
        inputPath: lastRecording.path,
        outputPath,
        startSecs: Number.isFinite(start) ? Math.max(0, start) : 0,
        durationSecs: Number.isFinite(duration) && duration > 0 ? duration : null
      });
      notify("Lossless trim saved: " + result);
      setTrimOpen(false);
      refreshRecordings();
    } catch (error) {
      notify(String(error));
    } finally {
      setTrimBusy(false);
    }
  }, [lastRecording, notify, refreshRecordings, trimDuration, trimStart]);

  const deleteRecording = useCallback(async () => {
    if (!lastRecording) return;
    try {
      await invoke("delete_recording", { path: lastRecording.path });
      setLastRecording(null);
      refreshRecordings();
      notify("Recording deleted.");
    } catch (error) {
      notify(String(error));
    }
  }, [lastRecording, notify, refreshRecordings]);

  const openEditor = useCallback(async (path: string) => {
    try { await invoke("open_editor", { path }); }
    catch (error) { notify(String(error)); }
  }, [notify]);

  const dragWindow = useCallback(() => {
    getCurrentWindow().startDragging().catch(() => undefined);
  }, []);

  const toggleWindowMaximize = useCallback(() => {
    getCurrentWindow().toggleMaximize().catch(() => undefined);
  }, []);

  const presetLabel = useMemo(() => ({
    game: "Game", tutorial: "Tutorial", quick_clip: "Quick Clip"
  }[preset]), [preset]);

  const targets: { id: Target; label: string; icon: typeof Monitor }[] = [
    { id: "screen", label: "Screen", icon: Monitor },
    { id: "window", label: "Window", icon: PanelTop },
    { id: "region", label: "Region", icon: Crop }
  ];

  return (
    <main className={"app-shell min-w-0 overflow-x-clip " + (liteTier ? "lite-tier" : "")}>
      <motion.section
        className={"pill-frame min-w-0 " + (liteTier ? "no-glass" : "")}
        initial={reduced ? false : { opacity: 0, y: 12, scale: 0.985 }}
        animate={{ opacity: 1, y: 0, scale: 1 }}
        transition={motionTransition}
      >
        <header
          className="topline min-w-0"
          onMouseDown={dragWindow}
          onDoubleClick={toggleWindowMaximize}
          title="Drag to move · double-click to maximize or restore"
        >
          <div className="brand-lockup">
            <div className="brand-mark"><AudioLines size={16} strokeWidth={2.2} /></div>
            <div>
              <div className="brand-name">FrameLite</div>
              <div className="brand-subtitle">QUICK CAPTURE</div>
            </div>
          </div>
          <div className="topline-right">
            <span className={"profile-badge " + (liteTier ? "safe-badge" : "")}>
              <span className="status-dot" />
              {profile?.display_name ?? "Detecting capture mode…"}
            </span>
            <button className={"icon-button shrink-0 " + (proOpen ? "active" : "")} title="Pro Mode"
              onMouseDown={(event) => event.stopPropagation()}
              onDoubleClick={(event) => event.stopPropagation()}
              onClick={() => setProOpen((open) => !open)}>
              <Settings2 size={16} />
            </button>
          </div>
        </header>

        <div className="control-grid min-w-0">
          <section className="control-group target-group">
            <div className="control-label">CAPTURE TARGET</div>
            <div className="segmented target-segmented">
              {targets.map(({ id, label, icon: Icon }) => (
                <button key={id} className={target === id ? "segment active" : "segment"}
                  onClick={() => setTarget(id)} disabled={recording}
                  title={id === "screen" ? "Capture the full screen" : label + " capture options"}>
                  <Icon size={14} /><span>{label}</span>
                </button>
              ))}
            </div>
          </section>

          <section className="control-group audio-group">
            <div className="audio-heading">
              <div className="control-label">AUDIO INPUTS</div>
              <button className="device-refresh" type="button" onClick={() => void refreshAudioDevices()}
                disabled={recording || audioLoading} title="Refresh audio devices" aria-label="Refresh audio devices">
                <RefreshCw size={11} className={audioLoading ? "refresh-spinning" : ""} />
              </button>
            </div>
            <div className="audio-toggles">
              <button className={"audio-toggle " + (systemAudio ? "enabled" : "")}
                onClick={() => setSystemAudio((value) => !value)} disabled={recording}>
                <AudioLines size={14} /><span>System</span>
                <span className="toggle-track"><span /></span>
              </button>
              <button className={"audio-toggle " + (microphone ? "enabled" : "")}
                onClick={() => setMicrophone((value) => !value)} disabled={recording}>
                <Mic2 size={14} /><span>Mic</span>
                <span className="toggle-track"><span /></span>
              </button>
            </div>
            {systemAudio && (
              <label className="device-select-label">System source
                <select className="device-select" value={systemAudioDevice} onChange={(event) => setSystemAudioDevice(event.target.value)}>
                  <option value="">Select system output…</option>
                  {audioDevices.filter((device) => device.isSystemOutput).map((device) => <option key={device.id} value={device.id}>{device.name}</option>)}
                </select>
              </label>
            )}
            {microphone && (
              <label className="device-select-label">Microphone
                <select className="device-select" value={microphoneDevice} onChange={(event) => setMicrophoneDevice(event.target.value)}>
                  <option value="">Select microphone…</option>
                  {audioDevices.filter((device) => !device.isSystemOutput).map((device) => <option key={device.id} value={device.id}>{device.name}</option>)}
                </select>
              </label>
            )}
          </section>

          <section className="control-group preset-group">
            <div className="control-label">RECORDING PRESET</div>
            <div className="preset-select-wrap">
              <select value={preset} onChange={(event) => setPreset(event.target.value as Preset)}
                disabled={recording} className="preset-select">
                <option value="game">Game</option>
                <option value="tutorial">Tutorial</option>
                <option value="quick_clip">Quick Clip</option>
              </select>
              <ChevronDown size={14} className="select-chevron" />
            </div>
            <div className="preset-note">{presetLabel} profile</div>
          </section>

          <section className="record-group">
            {recording ? (
              <button className="record-button stop-button" onClick={onStop}>
                <span className="record-icon stop-icon"><Square size={12} fill="currentColor" /></span>
                <span className="record-copy"><strong>Stop</strong><small><span className="live-dot" /> {formatTime(elapsed)} · F9</small></span>
              </button>
            ) : (
              <button
                className="record-button min-w-0"
                onClick={onStart}
                disabled={!profile}
                title={readiness && !readiness.ffmpegAvailable
                  ? "FFmpeg is missing. Open Pro Mode for the install hint and Check now."
                  : "Start capture · F9"}
              >
                <span className="record-icon"><Play size={15} fill="currentColor" /></span>
                <span className="record-copy"><strong>Record</strong><small>Start capture · F9</small></span>
              </button>
            )}
          </section>
        </div>

        {target === "window" && (
          <div className="capture-options">
            <label>Window title<input value={windowTitle} onChange={(event) => setWindowTitle(event.target.value)} placeholder="Enter exact window title" disabled={recording} /></label>
            <label>Windows HWND (optional)<input value={windowHandle} onChange={(event) => setWindowHandle(event.target.value)} placeholder="0x000A1234" disabled={recording} /></label>
            <label>X11 window ID<input value={windowId} onChange={(event) => setWindowId(event.target.value)} placeholder="0x02A00007" disabled={recording} /></label>
            <span>Choose a title or HWND on Windows, or an X11 window ID on Linux (obtain it with xwininfo).</span>
          </div>
        )}
        {target === "region" && (
          <div className="capture-options region-options">
            <label>X<input type="number" min="-32768" max="32768" value={regionX} onChange={(event) => setRegionX(event.target.value)} disabled={recording} /></label>
            <label>Y<input type="number" min="-32768" max="32768" value={regionY} onChange={(event) => setRegionY(event.target.value)} disabled={recording} /></label>
            <label>Width<input type="number" min="16" max="16384" value={regionWidth} onChange={(event) => setRegionWidth(event.target.value)} disabled={recording} /></label>
            <label>Height<input type="number" min="16" max="16384" value={regionHeight} onChange={(event) => setRegionHeight(event.target.value)} disabled={recording} /></label>
            <span>Coordinates are relative to the desktop origin; invalid crop rectangles are rejected before capture.</span>
          </div>
        )}
        {audioDiagnostic && <div className="capture-diagnostic">{audioDiagnostic}</div>}

        <footer className="footline min-w-0">
          <span className="footline-status min-w-0">
            <Sparkles size={12} className="shrink-0" />
            {liteTier ? "Low-overhead mode · effects disabled" : "Ready when you are"}
          </span>
          <span className="footline-right shrink-0"><Clock3 size={12} className="shrink-0" /> Local recordings · MKV</span>
        </footer>

        <AnimatePresence>
          {lastRecording && !recording && (
            <motion.section className="preview-card"
              initial={reduced ? false : { opacity: 0, y: 8 }}
              animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0, y: 5 }}
              transition={motionTransition}>
              <div className="preview-icon"><FileVideo size={18} /></div>
              <div className="preview-content">
                <div className="preview-title">Instant Preview</div>
                <div className="preview-filename">{lastRecording.fileName}</div>
                <div className="preview-meta">{lastRecording.profileName} · {formatTime(lastRecording.durationSecs)}</div>
              </div>
              <div className="preview-actions">
                <button className="mini-action" onClick={() => copyPath(lastRecording.path)}><Copy size={13} /> Copy Path</button>
                <button className="mini-action trim-action" onClick={() => setTrimOpen((open) => !open)}><Scissors size={13} /> Quick Trim</button>
                <button className="mini-action trim-action" onClick={() => openEditor(lastRecording.path)}><WandSparkles size={13} /> Open Editor</button>
                <button className="mini-action danger-action" onClick={deleteRecording}><Trash2 size={13} /> Delete</button>
              </div>
              <button className="dismiss-button" title="Dismiss preview" onClick={() => setLastRecording(null)}><X size={14} /></button>
            </motion.section>
          )}
        </AnimatePresence>

        <AnimatePresence>
          {trimOpen && lastRecording && (
            <motion.div className="trim-panel"
              initial={reduced ? false : { opacity: 0, height: 0 }}
              animate={{ opacity: 1, height: "auto" }} exit={{ opacity: 0, height: 0 }}
              transition={motionTransition}>
              <div className="trim-heading"><Scissors size={14} /> Instant lossless trim <span>· stream copy</span></div>
              <div className="trim-fields">
                <label>Start (seconds)<input inputMode="numeric" value={trimStart} onChange={(event) => setTrimStart(event.target.value)} /></label>
                <label>Duration (seconds)<input inputMode="numeric" value={trimDuration} onChange={(event) => setTrimDuration(event.target.value)} /></label>
                <button className="trim-run" onClick={quickTrim} disabled={trimBusy}>{trimBusy ? "Trimming…" : "Create Trim"}</button>
              </div>
              <p className="trim-footnote">Stream-copy cuts are aligned to nearby keyframes, not frame-exact.</p>
            </motion.div>
          )}
        </AnimatePresence>

        <AnimatePresence>
          {proOpen && (
            <motion.aside className="pro-drawer"
              initial={reduced ? false : { opacity: 0, y: -6 }}
              animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0, y: -6 }}
              transition={motionTransition}>
              <div className="pro-heading">
                <div><Settings2 size={14} /> Pro Mode <span>Advanced capture details</span></div>
                <button className="close-pro" onClick={() => setProOpen(false)}><X size={14} /></button>
              </div>
              <div className="pro-stats">
                <span>{profile?.width ?? "—"} × {profile?.height ?? "—"}</span>
                <span>{profile?.fps ?? "—"} FPS</span>
                <span>{profile?.encoder ?? "Detecting encoder"}</span>
              </div>
              <section className="readiness-section" aria-label="Runtime readiness">
                <div className="readiness-heading">
                  <div className="flags-label">RUNTIME READINESS</div>
                  <button
                    className="readiness-check shrink-0"
                    type="button"
                    onClick={() => void refreshAudioDevices()}
                    disabled={audioLoading || recording}
                    title="Recheck FFmpeg, FFprobe and audio devices"
                    aria-label="Check runtime readiness"
                  >
                    <RefreshCw size={11} className={audioLoading ? "refresh-spinning" : ""} />
                    {audioLoading ? "Checking…" : "Check now"}
                  </button>
                </div>
                <div className="readiness-statuses">
                  <span className={"readiness-chip " + (readiness ? (readiness.ffmpegAvailable ? "ready" : "missing") : "checking")}>
                    <i /> FFmpeg {readiness ? (readiness.ffmpegAvailable ? "ready" : "missing") : "checking"}
                  </span>
                  <span className={"readiness-chip " + (readiness ? (readiness.ffprobeAvailable ? "ready" : "missing") : "checking")}>
                    <i /> FFprobe {readiness ? (readiness.ffprobeAvailable ? "ready" : "missing") : "checking"}
                  </span>
                </div>
                {readiness && !readiness.ffmpegAvailable && (
                  <div className="readiness-hint missing" role="status">
                    <strong>{readiness.ffmpegPath ? "ffmpeg.exe was found but could not be started." : "ffmpeg.exe was not found."}</strong>
                    <span>Bundle FFmpeg with the installer, or place ffmpeg.exe next to FrameLite.exe. Keep ffprobe.exe beside it for Editor indexing and export details, then choose Check now.</span>
                    {readiness.ffmpegPath && <code>{readiness.ffmpegPath}</code>}
                  </div>
                )}
                {readiness?.ffmpegAvailable && !readiness.ffprobeAvailable && (
                  <div className="readiness-hint missing" role="status">
                    <strong>FFmpeg is ready, but ffprobe.exe is missing or cannot start.</strong>
                    <span>Place ffprobe.exe next to ffmpeg.exe or add it to PATH, then choose Check now.</span>
                  </div>
                )}
                <div className="readiness-device-heading">Audio devices · {readiness?.audioBackend ?? "checking"}</div>
                <div className="readiness-active-audio">
                  <span>System: {systemAudio ? (audioDevices.find((device) => device.id === systemAudioDevice)?.name ?? "not selected") : "off"}</span>
                  <span>Mic: {microphone ? (audioDevices.find((device) => device.id === microphoneDevice)?.name ?? "not selected") : "off"}</span>
                </div>
                <div className="readiness-device-list">
                  {audioDevices.length > 0
                    ? audioDevices.map((device) => (
                      <span key={device.id}>{device.isSystemOutput ? "Loopback" : "Input"} · {device.name}</span>
                    ))
                    : <span>No audio devices detected.</span>}
                </div>
                <div className="readiness-explanation">
                  <p><strong>Window click-tracking:</strong> {readiness?.windowClickTrackingAvailable ? "Available." : (readiness?.windowClickTrackingReason ?? "Checking platform support…")}</p>
                  <p><strong>System loopback:</strong> {readiness?.systemLoopbackAvailable ? "Available. " : "Unavailable. "}{readiness?.systemLoopbackReason ?? "Checking audio backend…"}</p>
                </div>
                <div className="readiness-lock">
                  {!profile
                    ? "Detecting capture profile and recording suspension policy…"
                    : (profile.suspend_ui_on_record || profile.tier === "software_only" || profile.tier === "i_gpu_safe")
                      ? "Quick-Pill suspension is locked for SoftwareOnly and iGPU Safe capture until recording stops. F9 and the tray remain available to stop."
                      : "Quick-Pill remains visible during Dedicated GPU capture."}
                </div>
              </section>
              <div className="flags-label">FFMPEG VIDEO ARGUMENTS</div>
              <code className="flags-code">{profile?.ffmpeg_video_args.join(" ") || "No encoder arguments available."}</code>
            </motion.aside>
          )}
        </AnimatePresence>
      </motion.section>

      <div className="bottom-hint min-w-0">
        <span className="keycap shrink-0">F9</span>
        <span>Start / stop from anywhere</span>
        <span className="hint-separator shrink-0">·</span>
        <CircleHelp size={12} className="shrink-0" />
        <span>Right-click the tray for quick actions</span>
      </div>
      <AnimatePresence>
        {toast && <motion.div className="toast" initial={reduced ? false : { opacity: 0, y: 8 }}
          animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0, y: 8 }} transition={motionTransition}>
          <Check size={14} /> {toast}
        </motion.div>}
      </AnimatePresence>
      <div className="sr-only" aria-live="polite">{toast}</div>
    </main>
  );
}


export default function App() {
  const isEditor = new URLSearchParams(window.location.search).get("view") === "editor";
  return isEditor ? <EditorView /> : <QuickPillView />;
}
