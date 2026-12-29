use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, BufWriter, Write},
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
        Self {
            t_ms,
            x,
            y,
            clicked,
        }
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
        Ok(Self {
            path,
            writer: BufWriter::new(file),
        })
    }

    /// Create a sibling file such as recording.sidecar.jsonl for recording.mkv.
    pub fn for_recording(recording_path: impl AsRef<Path>) -> io::Result<Self> {
        let mut sidecar_path = recording_path.as_ref().to_path_buf();
        sidecar_path.set_extension("sidecar.jsonl");
        Self::new(sidecar_path)
    }

    /// Append one JSON object and a newline so partially written recordings
    /// retain all preceding cursor and click events.
    pub fn write_event(&mut self, event: &CursorEvent) -> io::Result<()> {
        serde_json::to_writer(&mut self.writer, event)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        self.writer.write_all(b"\n")?;
        self.writer.flush()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::{CursorEvent, SidecarWriter};
    use std::{fs, time::{SystemTime, UNIX_EPOCH}};

    #[test]
    fn writes_jsonl_events_to_a_sibling_sidecar() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock should be after the epoch")
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("framelite-sidecar-{nonce}"));
        fs::create_dir_all(&directory).expect("temporary directory should be created");
        let recording = directory.join("capture.mkv");

        let mut writer = SidecarWriter::for_recording(&recording)
            .expect("sidecar should be created");
        assert_eq!(
            writer.path().file_name().and_then(|name| name.to_str()),
            Some("capture.sidecar.jsonl")
        );
        writer
            .write_event(&CursorEvent::new(125, 90, 42, true))
            .expect("event should be written");
        drop(writer);

        let contents = fs::read_to_string(directory.join("capture.sidecar.jsonl"))
            .expect("sidecar should be readable");
        assert_eq!(contents, "{\"t_ms\":125,\"x\":90,\"y\":42,\"clicked\":true}\n");

        fs::remove_dir_all(directory).expect("temporary directory should be removed");
    }
}
