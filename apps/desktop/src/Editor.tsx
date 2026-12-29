import { useCallback, useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useReducedMotion } from "framer-motion";
import { Check, FileVideo, Image, Scissors, WandSparkles } from "lucide-react";

type CaptureProfile = {
  tier: "software_only" | "i_gpu_safe" | "dedicated_gpu";
};
type RecordingInfo = {
  path: string;
  fileName: string;
  createdAt: number;
  durationSecs: number;
  profileName: string;
};
type ZoomKeyframe = { group: number; tMs: number; x: number; y: number; zoom: number };
type EditorTimeline = {
  hasSidecar: boolean;
  eventCount: number;
  durationSecs: number;
  videoKeyframesMs: number[];
  keyframes: ZoomKeyframe[];
};

function formatTime(seconds: number) {
  const value = Math.max(0, Math.floor(seconds));
  const hours = Math.floor(value / 3600);
  const minutes = Math.floor((value % 3600) / 60);
  const remainder = value % 60;
  return [hours, minutes, remainder].map((part) => String(part).padStart(2, "0")).join(":");
}

export default function EditorView() {
  const prefersReducedMotion = useReducedMotion();
  const [profile, setProfile] = useState<CaptureProfile | null>(null);
  const [inputPath, setInputPath] = useState("");
  const [recordings, setRecordings] = useState<RecordingInfo[]>([]);
  const [timeline, setTimeline] = useState<EditorTimeline | null>(null);
  const [startSeconds, setStartSeconds] = useState(0);
  const [endSeconds, setEndSeconds] = useState(0);
  const [exportPreset, setExportPreset] = useState("youtube_1080p");
  const [background, setBackground] = useState("blur");
  const [wallpaperPath, setWallpaperPath] = useState("");
  const [autoZoom, setAutoZoom] = useState(true);
  const [busy, setBusy] = useState(false);
  const [toast, setToast] = useState("");
  const [resultPath, setResultPath] = useState("");

  const previewEffectsDisabled = Boolean(prefersReducedMotion || profile?.tier === "software_only");
  const notify = useCallback((message: string) => setToast(message), []);

  const loadTimeline = useCallback(async (path: string) => {
    const result = await invoke<EditorTimeline>("load_editor_timeline", { inputPath: path });
    setTimeline(result);
    setStartSeconds(0);
    setEndSeconds(result.durationSecs);
  }, []);

  const openRecording = useCallback(async (path: string) => {
    setInputPath(path);
    setResultPath("");
    try {
      await loadTimeline(path);
      setToast("");
    } catch (error) {
      notify(String(error));
    }
  }, [loadTimeline, notify]);

  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    invoke<CaptureProfile>("detect_profile")
      .then((value) => { if (!cancelled) setProfile(value); })
      .catch((error) => notify("Profile detection failed: " + String(error)));
    invoke<RecordingInfo[]>("list_recordings")
      .then((items) => { if (!cancelled) setRecordings(items); })
      .catch((error) => { if (!cancelled) notify("Could not list recordings: " + String(error)); });
    listen<string>("editor-open-recording", async (event) => openRecording(event.payload))
      .then((dispose) => {
        if (cancelled) dispose();
        else unlisten = dispose;
      }).catch((error) => notify(String(error)));
    return () => { cancelled = true; unlisten?.(); };
  }, [notify, openRecording]);

  const snapPoints = useMemo(
    () => (timeline?.videoKeyframesMs ?? []).map((timeMs) => timeMs / 1000),
    [timeline]
  );

  const snapTrim = useCallback((edge: "start" | "end") => {
    if (!snapPoints.length) {
      notify("No video I-frames were found, so a safe stream-copy snap is unavailable for this clip.");
      return;
    }
    const clipDuration = timeline?.durationSecs ?? 0;
    const minimum = edge === "start" ? 0 : startSeconds + 0.25;
    const maximum = edge === "start" ? endSeconds - 0.25 : clipDuration;
    const validPoints = snapPoints.filter((point) => point >= minimum && point <= maximum);
    if (!validPoints.length) {
      notify("No video I-frame falls inside the remaining valid trim range.");
      return;
    }
    const current = edge === "start" ? startSeconds : endSeconds;
    const nearest = validPoints.reduce(
      (best, value) => Math.abs(value - current) < Math.abs(best - current) ? value : best,
      validPoints[0]
    );
    if (edge === "start") setStartSeconds(nearest);
    else setEndSeconds(nearest);
  }, [endSeconds, notify, snapPoints, startSeconds, timeline?.durationSecs]);

  const saveTrim = useCallback(async () => {
    const clipDuration = timeline?.durationSecs ?? 0;
    if (!inputPath || !Number.isFinite(startSeconds) || !Number.isFinite(endSeconds)
      || startSeconds < 0 || endSeconds <= startSeconds || endSeconds > clipDuration) {
      notify("Choose a valid trim range within the recording duration.");
      return;
    }
    setBusy(true);
    try {
      const base = inputPath.replace(/\.mkv$/i, "");
      const outputPath = base + ".editor-trim-" + Date.now() + ".mkv";
      const result = await invoke<string>("lossless_trim_ms", {
        inputPath, outputPath,
        startMs: Math.round(startSeconds * 1000),
        durationMs: Math.round((endSeconds - startSeconds) * 1000)
      });
      setInputPath(result);
      setResultPath(result);
      await loadTimeline(result);
      const updatedRecordings = await invoke<RecordingInfo[]>("list_recordings");
      setRecordings(updatedRecordings);
      notify("Lossless trim saved. The trimmed copy is now active for export.");
    } catch (error) {
      notify(String(error));
    } finally {
      setBusy(false);
    }
  }, [endSeconds, inputPath, loadTimeline, notify, startSeconds, timeline?.durationSecs]);

  const runExport = useCallback(async () => {
    if (!inputPath) {
      notify("Open a recording from the Quick-Pill first.");
      return;
    }
    setBusy(true);
    try {
      const path = await invoke<string>("export_recording", {
        inputPath,
        preset: exportPreset,
        background: exportPreset === "original" ? "none" : background,
        wallpaperPath: exportPreset !== "original" && background === "wallpaper" ? wallpaperPath : null,
        autoZoom: exportPreset !== "original" && autoZoom,
       });
      setResultPath(path);
      notify("Export complete.");
    } catch (error) {
      notify(String(error));
    } finally {
      setBusy(false);
    }
  }, [autoZoom, background, exportPreset, inputPath, notify, previewEffectsDisabled, profile, wallpaperPath]);

  const duration = Math.max(1, timeline?.durationSecs ?? 1);
  const keyframes = timeline?.keyframes ?? [];
  const zoomCount = new Set(keyframes.map((frame) => frame.group)).size;

  return (
    <main className="editor-shell">
      <header className="editor-header">
        <div className="editor-brand">
          <div className="brand-mark"><WandSparkles size={18} /></div>
          <div><strong>FrameLite Editor</strong><small>CLIPS · TIMELINE · EXPORT</small></div>
        </div>
        <div className="editor-source-control">
          <span className="editor-source">{inputPath ? inputPath.split(/[\\/]/).pop() : "No recording selected"}</span>
          <select className="editor-recording-select" value={inputPath} onChange={(event) => { if (event.target.value) void openRecording(event.target.value); }}>
            <option value="">Choose a recent recording…</option>
            {recordings.map((recording) => <option key={recording.path} value={recording.path}>{recording.fileName}</option>)}
          </select>
        </div>
      </header>

      <section className="editor-workspace">
        <div className="editor-preview">
          <div className="editor-preview-mark">
            <FileVideo size={30} />
            <span>{inputPath ? "Recording ready to edit" : "Open a recording from the Quick-Pill"}</span>
          </div>
          <div className="editor-preview-meta">
            {timeline ? formatTime(timeline.durationSecs) + " · " + timeline.eventCount + " cursor events" : "Local MKV workflow"}
          </div>
        </div>

        <section className="editor-panel">
          <div className="editor-section-heading"><span>01 / TIMELINE</span><small>{zoomCount} click zooms</small></div>
          <div className="editor-timeline">
            <div className="timeline-track">
              {(timeline?.videoKeyframesMs ?? []).map((timeMs) => (
                <span
                  key={"video-" + timeMs}
                  className="timeline-video-keyframe"
                  style={{ left: Math.min(100, timeMs / (duration * 1000) * 100) + "%" }}
                  title={"Video I-frame at " + (timeMs / 1000).toFixed(2) + " seconds"}
                />
              ))}
              {keyframes.filter((frame) => frame.zoom > 1.01).map((frame) => (
                <span
                  key={frame.group + "-" + frame.tMs}
                  className="timeline-keyframe"
                  style={{ left: Math.min(100, frame.tMs / (duration * 1000) * 100) + "%" }}
                  title={"Click zoom keyframe at " + (frame.tMs / 1000).toFixed(2) + " seconds"}
                />
              ))}
              <span className="timeline-in-marker" style={{ left: Math.min(100, startSeconds / duration * 100) + "%" }} />
              <span className="timeline-out-marker" style={{ left: Math.min(100, endSeconds / duration * 100) + "%" }} />
            </div>
            <div className="timeline-caption"><span>00:00</span><span>{formatTime(duration)}</span></div>
          </div>
          <div className="trim-range-grid">
            <label>In point (s)<input type="number" min="0" max={duration} step="0.05" value={startSeconds} onChange={(event) => setStartSeconds(Number(event.target.value))} /></label>
            <button className="editor-secondary" onClick={() => snapTrim("start")} disabled={!snapPoints.length}>Snap In</button>
            <label>Out point (s)<input type="number" min="0" max={duration} step="0.05" value={endSeconds} onChange={(event) => setEndSeconds(Number(event.target.value))} /></label>
            <button className="editor-secondary" onClick={() => snapTrim("end")} disabled={!snapPoints.length}>Snap Out</button>
            <button className="editor-primary" onClick={saveTrim} disabled={busy || !inputPath || endSeconds <= startSeconds}>
              <Scissors size={14} /> Lossless Trim
            </button>
          </div>
          <p className="editor-note">
            Snap In/Out uses ffprobe-indexed video I-frames for stream-copy cuts (-c copy). Blue markers show cursor Auto-Zoom keyframes; thin markers show video keyframes.
          </p>
        </section>

        <section className="editor-panel export-panel">
          <div className="editor-section-heading"><span>02 / AUTO-ZOOM & FRAMING</span><small>{timeline?.hasSidecar ? "SIDECAR LOADED" : "NO SIDECAR"}</small></div>
          <div className="editor-options-row">
            <label className="editor-toggle">
              <input type="checkbox" checked={autoZoom} onChange={(event) => setAutoZoom(event.target.checked)} disabled={!keyframes.length || exportPreset === "original"} />
              <WandSparkles size={15} /> Auto-Zoom
            </label>
            <select className="editor-select" value={background} onChange={(event) => setBackground(event.target.value)} disabled={exportPreset === "original"}>
              <option value="none">No background</option>
              <option value="blur">Blur fill</option>
              <option value="gradient">Gradient</option>
              <option value="wallpaper">Wallpaper</option>
            </select>
          </div>
          {background === "wallpaper" && exportPreset !== "original" && (
            <label className="wallpaper-path">
              <Image size={14} /> Wallpaper image path
              <input value={wallpaperPath} onChange={(event) => setWallpaperPath(event.target.value)} placeholder="Paste image file path" />
            </label>
          )}
          {previewEffectsDisabled && (
            <p className="editor-note">Animated preview effects are bypassed for SoftwareOnly or reduced-motion preferences. Auto-Zoom remains an explicit offline export option and never runs during live capture.</p>
          )}
          <div className="editor-section-heading"><span>03 / EXPORT</span><small>ONE-CLICK PRESETS</small></div>
          <div className="export-actions">
            <select className="editor-select export-preset" value={exportPreset} onChange={(event) => setExportPreset(event.target.value)}>
              <option value="original">Original · lossless</option>
              <option value="youtube_1080p">YouTube · 1080p</option>
              <option value="discord_25mb">Discord · target 25 MB</option>
              <option value="discord_10mb">Discord · target 10 MB</option>
            </select>
            <button className="editor-primary export-button" onClick={runExport} disabled={busy || !inputPath || (exportPreset !== "original" && background === "wallpaper" && !wallpaperPath.trim())}>
              <WandSparkles size={14} /> {busy ? "Working…" : "Export Clip"}
            </button>
          </div>
          <p className="editor-note">
            Discord video bitrate is calculated from ffprobe duration, reserved audio bitrate, and a 10% safety/container reserve; final size may vary slightly.
          </p>
        </section>

        {resultPath && <div className="editor-result"><Check size={15} /> Saved: {resultPath}</div>}
        {toast && <div className="editor-toast" role="status">{toast}</div>}
      </section>
    </main>
  );
}
