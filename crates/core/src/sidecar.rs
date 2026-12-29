use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CursorEvent {
    pub t_ms: u64,
    pub x: i32,
    pub y: i32,
    pub clicked: bool,
}

impl CursorEvent {
    pub fn new(t_ms: u64, x: i32, y: i32, clicked: bool) -> Self {
        Self { t_ms, x, y, clicked }
    }
}

pub struct SidecarWriter {
    path: PathBuf,
    writer: BufWriter<File>,
}

impl SidecarWriter {
    pub fn new(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let file = File::create(&path)?;
        Ok(Self { path, writer: BufWriter::new(file) })
    }

    /// Create a sibling file such as recording.sidecar.jsonl for recording.mkv.
    pub fn for_recording(recording_path: impl AsRef<Path>) -> io::Result<Self> {
        let mut sidecar_path = recording_path.as_ref().to_path_buf();
        sidecar_path.set_extension("sidecar.jsonl");
        Self::new(sidecar_path)
    }

    /// Append one JSON object and a newline. Flush periodically or at stop to
    /// balance crash recovery with the overhead of disk I/O.
    pub fn write_event(&mut self, event: &CursorEvent) -> io::Result<()> {
        serde_json::to_writer(&mut self.writer, event)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        self.writer.write_all(b"\n")
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

/// Parse a JSON Lines sidecar. Empty lines are ignored; malformed events report
/// their 1-based line number instead of silently corrupting the editor timeline.
pub fn read_events<R: BufRead>(reader: R) -> io::Result<Vec<CursorEvent>> {
    let mut events = Vec::new();
    for (line_index, line) in reader.lines().enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let event = serde_json::from_str::<CursorEvent>(&line).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid cursor event on JSONL line {}: {error}", line_index + 1),
            )
        })?;
        events.push(event);
    }
    Ok(events)
}

/// Parsed, time-ordered sidecar timeline for editor-time cursor playback.
#[derive(Debug, Clone, Default)]
pub struct SidecarTimeline {
    events: Vec<CursorEvent>,
}

impl SidecarTimeline {
    pub fn from_reader<R: BufRead>(reader: R) -> io::Result<Self> {
        let mut events = read_events(reader)?;
        events.sort_by_key(|event| event.t_ms);
        Ok(Self { events })
    }

    pub fn from_path(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::from_reader(BufReader::new(File::open(path)?))
    }

    pub fn events(&self) -> &[CursorEvent] {
        &self.events
    }

    /// Return the most recent cursor event at or before the requested media time.
    pub fn event_at(&self, t_ms: u64) -> Option<&CursorEvent> {
        let next_index = self.events.partition_point(|event| event.t_ms <= t_ms);
        next_index.checked_sub(1).and_then(|index| self.events.get(index))
    }

    /// Convert click events to smooth, editor-time zoom keyframes. Coordinates
    /// are normalized to the source frame so the same timeline scales cleanly
    /// across output resolutions. Closely spaced clicks are coalesced.
    pub fn auto_zoom_keyframes(&self, source_width: u32, source_height: u32) -> Vec<ZoomKeyframe> {
        if source_width == 0 || source_height == 0 { return Vec::new(); }
        let mut output = Vec::new();
        let mut last_click_ms: Option<u64> = None;
        let mut group = 0_u32;
        for event in self.events.iter().filter(|event| event.clicked) {
            if last_click_ms.is_some_and(|last| event.t_ms.saturating_sub(last) < 450) { continue; }
            last_click_ms = Some(event.t_ms);
            let x = (event.x.max(0) as f64 / source_width as f64).clamp(0.0, 1.0);
            let y = (event.y.max(0) as f64 / source_height as f64).clamp(0.0, 1.0);
            let start = event.t_ms.saturating_sub(260);
            let peak = event.t_ms.saturating_add(150);
            let hold_end = event.t_ms.saturating_add(620);
            let end = event.t_ms.saturating_add(1_020);
            output.push(ZoomKeyframe { group, t_ms: start, x, y, zoom: 1.0 });
            output.push(ZoomKeyframe { group, t_ms: peak, x, y, zoom: 1.55 });
            output.push(ZoomKeyframe { group, t_ms: hold_end, x, y, zoom: 1.55 });
            output.push(ZoomKeyframe { group, t_ms: end, x, y, zoom: 1.0 });
            group = group.saturating_add(1);
        }
        output
    }
}

/// Editor keyframe in normalized video coordinates. Each click produces a
/// four-point smoothstep envelope: zoom-in, hold, and zoom-out.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZoomKeyframe {
    pub group: u32,
    pub t_ms: u64,
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
}

/// Map a crop-local cursor point through the same aspect-preserving scale and
/// centered padding used by capture output filters.
fn map_cursor_to_output(
    x: u32, y: u32, source_width: u32, source_height: u32, output_width: u32, output_height: u32,
) -> (i32, i32) {
    let scale = (output_width as f64 / source_width as f64)
        .min(output_height as f64 / source_height as f64);
    let scaled_width = source_width as f64 * scale;
    let scaled_height = source_height as f64 * scale;
    let pad_x = (output_width as f64 - scaled_width) / 2.0;
    let pad_y = (output_height as f64 - scaled_height) / 2.0;
    let mapped_x = (x as f64 * scale + pad_x).round().clamp(0.0, (output_width - 1) as f64) as i32;
    let mapped_y = (y as f64 * scale + pad_y).round().clamp(0.0, (output_height - 1) as f64) as i32;
    (mapped_x, mapped_y)
}

#[cfg(windows)]
mod windows_cursor {
    use super::{CursorEvent, SidecarWriter};
    use std::{
        io,
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        },
        thread::{self, JoinHandle},
        time::{Duration, Instant},
    };

    const VK_LBUTTON: i32 = 0x01;
    const SM_CXSCREEN: i32 = 0;
    const SM_CYSCREEN: i32 = 1;

    #[repr(C)]
    #[derive(Default)]
    struct NativePoint {
        x: i32,
        y: i32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetCursorPos(point: *mut NativePoint) -> i32;
        fn GetAsyncKeyState(virtual_key: i32) -> i16;
        fn GetSystemMetrics(index: i32) -> i32;
    }

    /// Bounded Windows cursor poller. Writes only position changes and click transitions.
    pub struct CursorEventCollector {
        stop_requested: Arc<AtomicBool>,
        worker: Option<JoinHandle<io::Result<()>>>,
    }

    impl CursorEventCollector {
        pub fn start(writer: SidecarWriter) -> io::Result<Self> {
            Self::start_with_interval(writer, Duration::from_millis(16))
        }

        pub fn start_with_interval(
            writer: SidecarWriter,
            interval: Duration,
        ) -> io::Result<Self> {
            Self::start_with_offset_and_interval(writer, interval, 0, 0)
        }

        /// Record cursor positions relative to the top-left corner of the
        /// selected source rectangle (used by Region capture).
        pub fn start_with_offset(writer: SidecarWriter, origin_x: i32, origin_y: i32) -> io::Result<Self> {
            Self::start_with_offset_and_interval(writer, Duration::from_millis(16), origin_x, origin_y)
        }

        /// Record only cursor events inside a selected crop, translated to
        /// coordinates relative to that crop's top-left corner.
        pub fn start_with_region(
            writer: SidecarWriter, origin_x: i32, origin_y: i32, width: u32, height: u32,
        ) -> io::Result<Self> {
            Self::start_with_offset_and_interval_and_bounds(
                writer, Duration::from_millis(16), origin_x, origin_y, Some((width, height)),
            )
        }

        /// Map physical primary-screen cursor coordinates into encoded output dimensions.
        pub fn start_with_output_size(
            writer: SidecarWriter, output_width: u32, output_height: u32,
        ) -> io::Result<Self> {
            validate_output_size(output_width, output_height)?;
            let source_width = unsafe { GetSystemMetrics(SM_CXSCREEN) };
            let source_height = unsafe { GetSystemMetrics(SM_CYSCREEN) };
            if source_width <= 0 || source_height <= 0 {
                return Err(io::Error::new(io::ErrorKind::NotFound, "Windows did not report valid primary-screen dimensions for cursor mapping"));
            }
            Self::start_with_offset_and_interval_and_bounds_and_output(
                writer, Duration::from_millis(16), 0, 0,
                Some((source_width as u32, source_height as u32)), Some((output_width, output_height)),
            )
        }

        /// Map region-local cursor coordinates into the encoded output dimensions.
        pub fn start_with_region_and_output_size(
            writer: SidecarWriter, origin_x: i32, origin_y: i32, width: u32, height: u32,
            output_width: u32, output_height: u32,
        ) -> io::Result<Self> {
            if width == 0 || height == 0 {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "cursor region dimensions must be non-zero"));
            }
            validate_output_size(output_width, output_height)?;
            Self::start_with_offset_and_interval_and_bounds_and_output(
                writer, Duration::from_millis(16), origin_x, origin_y, Some((width, height)),
                Some((output_width, output_height)),
            )
        }

        pub fn start_with_offset_and_interval(
            writer: SidecarWriter, interval: Duration, origin_x: i32, origin_y: i32,
        ) -> io::Result<Self> {
            Self::start_with_offset_and_interval_and_bounds(writer, interval, origin_x, origin_y, None)
        }

        fn start_with_offset_and_interval_and_bounds(
            writer: SidecarWriter,
            interval: Duration,
            origin_x: i32,
            origin_y: i32,
            capture_bounds: Option<(u32, u32)>,
        ) -> io::Result<Self> {
            Self::start_with_offset_and_interval_and_bounds_and_output(
                writer, interval, origin_x, origin_y, capture_bounds, None,
            )
        }

        fn start_with_offset_and_interval_and_bounds_and_output(
            mut writer: SidecarWriter,
            interval: Duration,
            origin_x: i32,
            origin_y: i32,
            capture_bounds: Option<(u32, u32)>,
            output_size: Option<(u32, u32)>,
        ) -> io::Result<Self> {
            let stop_requested = Arc::new(AtomicBool::new(false));
            let worker_stop = Arc::clone(&stop_requested);
            let poll_interval = interval.max(Duration::from_millis(5));

            let worker = thread::Builder::new()
                .name("framelite-cursor-events".to_owned())
                .spawn(move || {
                    let started = Instant::now();
                    let mut last_position: Option<(i32, i32)> = None;
                    let mut left_button_was_down = false;

                    while !worker_stop.load(Ordering::Acquire) {
                        let mut point = NativePoint::default();
                        let position_available = unsafe { GetCursorPos(&mut point) } != 0;
                        let left_button_is_down =
                            (unsafe { GetAsyncKeyState(VK_LBUTTON) } as u16 & 0x8000) != 0;
                        let clicked = left_button_is_down && !left_button_was_down;

                        if position_available {
                            let local_x = point.x.saturating_sub(origin_x);
                            let local_y = point.y.saturating_sub(origin_y);
                            let inside_capture = capture_bounds.map_or(true, |(width, height)| {
                                local_x >= 0 && local_y >= 0 && (local_x as u32) < width && (local_y as u32) < height
                            });
                            if inside_capture {
                                let (event_x, event_y) = match (capture_bounds, output_size) {
                                    (Some((source_width, source_height)), Some((target_width, target_height))) => {
                                        super::map_cursor_to_output(
                                            local_x as u32, local_y as u32, source_width, source_height,
                                            target_width, target_height,
                                        )
                                    }
                                    _ => (local_x, local_y),
                                };
                                let position = (event_x, event_y);
                                if last_position != Some(position) || clicked {
                                    writer.write_event(&CursorEvent::new(
                                        started.elapsed().as_millis() as u64,
                                        event_x,
                                        event_y,
                                        clicked,
                                    ))?;
                                    last_position = Some(position);
                                }
                            }
                        }

                        left_button_was_down = left_button_is_down;
                        thread::sleep(poll_interval);
                    }

                    writer.flush()
                })?;

            Ok(Self { stop_requested, worker: Some(worker) })
        }

        pub fn stop(mut self) -> io::Result<()> {
            self.stop_and_join()
        }

        fn stop_and_join(&mut self) -> io::Result<()> {
            self.stop_requested.store(true, Ordering::Release);
            if let Some(worker) = self.worker.take() {
                worker.join().map_err(|_| {
                    io::Error::new(io::ErrorKind::Other, "FrameLite cursor collector thread panicked")
                })?
            } else {
                Ok(())
            }
        }
    }

    fn validate_output_size(width: u32, height: u32) -> io::Result<()> {
        if width == 0 || height == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "cursor output dimensions must be non-zero"));
        }
        Ok(())
    }

    impl Drop for CursorEventCollector {
        fn drop(&mut self) {
            let _ = self.stop_and_join();
        }
    }
}

#[cfg(windows)]
pub use windows_cursor::CursorEventCollector;

#[cfg(test)]
mod tests {
    use super::{map_cursor_to_output, read_events, CursorEvent, SidecarTimeline, SidecarWriter};
    use std::{
        fs,
        io::Cursor,
        time::{SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn output_coordinate_mapping_preserves_aspect_ratio_and_letterbox_offsets() {
        assert_eq!(map_cursor_to_output(320, 240, 640, 480, 1280, 720), (640, 360));
        assert_eq!(map_cursor_to_output(0, 240, 640, 480, 1280, 720), (160, 360));
        assert_eq!(map_cursor_to_output(640, 360, 1280, 720, 1280, 720), (640, 360));
    }

    #[test]
    fn writes_jsonl_events_to_a_sibling_sidecar() {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH)
            .expect("clock should be after the epoch").as_nanos();
        let directory = std::env::temp_dir().join(format!("framelite-sidecar-{nonce}"));
        fs::create_dir_all(&directory).expect("temporary directory should be created");
        let recording = directory.join("capture.mkv");

        let mut writer = SidecarWriter::for_recording(&recording)
            .expect("sidecar should be created");
        assert_eq!(
            writer.path().file_name().and_then(|name| name.to_str()),
            Some("capture.sidecar.jsonl")
        );
        writer.write_event(&CursorEvent::new(125, 90, 42, true))
            .expect("event should be written");
        drop(writer);

        let contents = fs::read_to_string(directory.join("capture.sidecar.jsonl"))
            .expect("sidecar should be readable");
        assert_eq!(contents, "{\"t_ms\":125,\"x\":90,\"y\":42,\"clicked\":true}\n");
        fs::remove_dir_all(directory).expect("temporary directory should be removed");
    }

    #[test]
    fn parses_jsonl_and_resolves_cursor_state_for_playback() {
        let jsonl = concat!(
            "{\"t_ms\":120,\"x\":120,\"y\":60,\"clicked\":false}\n",
            "{\"t_ms\":40,\"x\":40,\"y\":20,\"clicked\":true}\n",
            "\n",
            "{\"t_ms\":200,\"x\":200,\"y\":100,\"clicked\":false}\n"
        );
        let parsed = read_events(Cursor::new(jsonl)).expect("JSONL should parse");
        assert_eq!(parsed.len(), 3);

        let timeline = SidecarTimeline::from_reader(Cursor::new(jsonl))
            .expect("timeline should parse");
        assert_eq!(timeline.events()[0].t_ms, 40);
        assert_eq!(timeline.event_at(0), None);
        assert_eq!(timeline.event_at(119).map(|event| event.x), Some(40));
        assert_eq!(timeline.event_at(150).map(|event| event.x), Some(120));
        assert_eq!(timeline.event_at(250).map(|event| event.x), Some(200));
    }

    #[test]
    fn click_timeline_generates_smooth_zoom_keyframes_in_normalized_coordinates() {
        let input = concat!(
            r#"{"t_ms":1000,"x":960,"y":540,"clicked":true}"#,
            "\n",
            r#"{"t_ms":1100,"x":961,"y":541,"clicked":true}"#,
            "\n",
            r#"{"t_ms":2500,"x":480,"y":270,"clicked":true}"#,
            "\n",
        );
        let timeline = SidecarTimeline::from_reader(Cursor::new(input)).unwrap();
        let frames = timeline.auto_zoom_keyframes(1920, 1080);
        assert_eq!(frames.len(), 8);
        assert_eq!(frames[0].t_ms, 740);
        assert!((frames[1].x - 0.5).abs() < 0.001);
        assert_eq!(frames[1].zoom, 1.55);
        assert_eq!(frames[3].zoom, 1.0);
        assert!((frames[4].x - 0.25).abs() < 0.001);
    }

    #[test]
    fn rejects_malformed_jsonl_with_a_line_number() {
        let error = read_events(Cursor::new(
            "{\"t_ms\":1,\"x\":2,\"y\":3,\"clicked\":false}\nnot-json\n",
        )).expect_err("malformed JSONL must be rejected");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("line 2"));
    }
}
