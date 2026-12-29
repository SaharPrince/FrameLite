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
            mut writer: SidecarWriter,
            interval: Duration,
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
                            let position = (point.x, point.y);
                            if last_position != Some(position) || clicked {
                                writer.write_event(&CursorEvent::new(
                                    started.elapsed().as_millis() as u64,
                                    point.x,
                                    point.y,
                                    clicked,
                                ))?;
                                last_position = Some(position);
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
    use super::{read_events, CursorEvent, SidecarTimeline, SidecarWriter};
    use std::{
        fs,
        io::Cursor,
        time::{SystemTime, UNIX_EPOCH},
    };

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
    fn rejects_malformed_jsonl_with_a_line_number() {
        let error = read_events(Cursor::new(
            "{\"t_ms\":1,\"x\":2,\"y\":3,\"clicked\":false}\nnot-json\n",
        )).expect_err("malformed JSONL must be rejected");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("line 2"));
    }
}
