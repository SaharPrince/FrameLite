import { useCallback, useEffect, useMemo, useState } from "react";
import { AnimatePresence, motion, useReducedMotion } from "framer-motion";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  AudioLines, Check, ChevronDown, CircleHelp, Clock3, Copy, Crop, FileVideo,
  Mic2, Monitor, PanelTop, Play, Scissors, Settings2, Sparkles, Square,
  Trash2, X
} from "lucide-react";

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
};
type Target = "screen" | "window" | "region";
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

export default function App() {
  const prefersReducedMotion = useReducedMotion();
  const [profile, setProfile] = useState<CaptureProfile | null>(null);
  const [target, setTarget] = useState<Target>("screen");
  const [systemAudio, setSystemAudio] = useState(false);
  const [microphone, setMicrophone] = useState(false);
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

  useEffect(() => {
    let mounted = true;
    invoke<CaptureProfile>("detect_profile")
      .then((detected) => { if (mounted) setProfile(detected); })
      .catch((error) => notify("Profile detection failed: " + String(error)));
    refreshRecordings();
    return () => { mounted = false; };
  }, [notify, refreshRecordings]);

  useEffect(() => {
    let cancelled = false;
    let unlistenStarted: (() => void) | undefined;
    let unlistenStopped: (() => void) | undefined;

    listen<RecordingInfo>("recording-started", (event) => {
      setRecording(true);
      setRecordingStartedAt(Date.now());
      notify(event.payload.profileName + " recording started.");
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
      notify("Recording saved. Your preview is ready.");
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
    try {
      await invoke<RecordingInfo>("start_recording", {
        target, systemAudio, microphone, preset
      });
      setRecording(true);
      setRecordingStartedAt(Date.now());
      notify(profile.suspend_ui_on_record
        ? "Recording started. Quick-Pill suspended for a smoother capture."
        : "Recording started.");
    } catch (error) {
      notify(String(error));
    }
  }, [microphone, notify, preset, profile, systemAudio, target]);

  const onStop = useCallback(async () => {
    try {
      const finished = await invoke<RecordingInfo>("stop_recording");
      setRecording(false);
      setRecordingStartedAt(null);
      setLastRecording(finished);
      setTrimOpen(false);
      refreshRecordings();
      notify("Recording saved. Your preview is ready.");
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

  const dragWindow = useCallback(() => {
    getCurrentWindow().startDragging().catch(() => undefined);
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
    <main className={"app-shell " + (liteTier ? "lite-tier" : "")}>
      <motion.section
        className={"pill-frame " + (liteTier ? "no-glass" : "")}
        initial={reduced ? false : { opacity: 0, y: 12, scale: 0.985 }}
        animate={{ opacity: 1, y: 0, scale: 1 }}
        transition={motionTransition}
      >
        <header className="topline" onMouseDown={dragWindow}>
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
            <button className={"icon-button " + (proOpen ? "active" : "")} title="Pro Mode"
              onMouseDown={(event) => event.stopPropagation()}
              onClick={() => setProOpen((open) => !open)}>
              <Settings2 size={16} />
            </button>
          </div>
        </header>

        <div className="control-grid">
          <section className="control-group target-group">
            <div className="control-label">CAPTURE TARGET</div>
            <div className="segmented target-segmented">
              {targets.map(({ id, label, icon: Icon }) => (
                <button key={id} className={target === id ? "segment active" : "segment"}
                  onClick={() => setTarget(id)} disabled={recording}
                  title={id === "screen" ? "Capture the full screen" : label + " capture is not connected yet"}>
                  <Icon size={14} /><span>{label}</span>
                </button>
              ))}
            </div>
          </section>

          <section className="control-group audio-group">
            <div className="control-label">AUDIO INPUTS</div>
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
              <button className="record-button" onClick={onStart} disabled={!profile}>
                <span className="record-icon"><Play size={15} fill="currentColor" /></span>
                <span className="record-copy"><strong>Record</strong><small>Start capture · F9</small></span>
              </button>
            )}
          </section>
        </div>

        <footer className="footline">
          <span><Sparkles size={12} /> {liteTier ? "Low-overhead mode · effects disabled" : "Ready when you are"}</span>
          <span className="footline-right"><Clock3 size={12} /> Local recordings · MKV</span>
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
              <div className="flags-label">FFMPEG VIDEO ARGUMENTS</div>
              <code className="flags-code">{profile?.ffmpeg_video_args.join(" ") || "No encoder arguments available."}</code>
            </motion.aside>
          )}
        </AnimatePresence>
      </motion.section>

      <div className="bottom-hint"><span className="keycap">F9</span> Start / stop from anywhere <span className="hint-separator">·</span> <CircleHelp size={12} /> Right-click the tray for quick actions</div>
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
