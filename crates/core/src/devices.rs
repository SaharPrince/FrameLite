use serde::Serialize;
#[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
use std::process::Command;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDevice {
    /// Stable identifier consumed by the capture command (not a shell fragment).
    pub id: String,
    pub name: String,
    pub backend: String,
    pub is_system_output: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDeviceEnumeration {
    pub backend: String,
    pub devices: Vec<AudioDevice>,
    pub diagnostics: Vec<String>,
}

/// Enumerate devices using the same FFmpeg backend used to open them. Linux
/// uses pactl because it works with both PulseAudio and PipeWire's compatibility
/// server. This API is deliberately unavailable on Android. CLI calls preserve
/// normal terminal-attached subprocess behavior.
pub fn enumerate_audio_devices(ffmpeg_path: Option<&str>) -> Result<AudioDeviceEnumeration, String> {
    enumerate_audio_devices_with_console_visibility(ffmpeg_path, false)
}

/// GUI variant: suppresses FFmpeg console windows on Windows without changing
/// the recorder CLI's normal terminal behavior.
pub fn enumerate_audio_devices_for_gui(ffmpeg_path: Option<&str>) -> Result<AudioDeviceEnumeration, String> {
    enumerate_audio_devices_with_console_visibility(ffmpeg_path, true)
}

fn enumerate_audio_devices_with_console_visibility(
    ffmpeg_path: Option<&str>,
    suppress_console_window: bool,
) -> Result<AudioDeviceEnumeration, String> {
    #[cfg(target_os = "android")]
    {
        let _ = (ffmpeg_path, suppress_console_window);
        return Err("Desktop audio enumeration is not available on Android; use Android AudioRecord/MediaProjection.".to_owned());
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let _ = suppress_console_window;

    #[cfg(target_os = "windows")]
    {
        let ffmpeg = ffmpeg_path.unwrap_or("ffmpeg");
        let output = ffmpeg_command(ffmpeg, suppress_console_window)
            .args(["-hide_banner", "-list_devices", "true", "-f", "dshow", "-i", "dummy"])
            .output()
            .map_err(|error| format!("Could not enumerate DirectShow devices using {ffmpeg}: {error}. Check that FFmpeg is installed and includes the dshow input device."))?;
        let text = format!("{}\n{}", String::from_utf8_lossy(&output.stderr), String::from_utf8_lossy(&output.stdout));
        let devices = parse_dshow_audio_devices(&text);
        if devices.is_empty() {
            let detail = tail_lines(&text, 8);
            return Err(format!("FFmpeg did not report any DirectShow audio devices. Confirm that an input/microphone is connected and that this FFmpeg build includes dshow. WASAPI is not an FFmpeg input: it needs a separate native PCM producer writing s16le samples into a named pipe. {detail}"));
        }
        Ok(AudioDeviceEnumeration {
            backend: "windows_directshow".to_owned(),
            devices,
            diagnostics: vec![
                "Windows capture uses FFmpeg DirectShow audio inputs. Select a microphone or a loopback-capable device such as Stereo Mix when your driver exposes one.".to_owned(),
                "WASAPI loopback is not silently substituted: it requires a native 16-bit PCM producer and named-pipe lifecycle, which is not part of this build.".to_owned(),
            ],
        })
    }

    #[cfg(target_os = "linux")]
    {
        let output = Command::new("pactl")
            .args(["list", "short", "sources"])
            .output()
            .map_err(|error| format!("Could not enumerate PulseAudio/PipeWire sources: {error}. Install pactl (usually the pulseaudio-utils package) and make sure the audio server is running."))?;
        if !output.status.success() {
            return Err(format!("pactl could not list audio sources: {}", String::from_utf8_lossy(&output.stderr).trim()));
        }
        let devices = parse_pulse_sources(&String::from_utf8_lossy(&output.stdout));
        if devices.is_empty() {
            return Err("No PulseAudio/PipeWire sources were reported. Check that the audio server is running and that a microphone or monitor source is available.".to_owned());
        }
        Ok(AudioDeviceEnumeration {
            backend: "linux_pulse".to_owned(),
            devices,
            diagnostics: vec!["PipeWire installations are supported through their PulseAudio-compatible server; source names ending in .monitor are system-output monitor sources.".to_owned()],
        })
    }

    #[cfg(target_os = "macos")]
    {
        let ffmpeg = ffmpeg_path.unwrap_or("ffmpeg");
        let output = ffmpeg_command(ffmpeg, suppress_console_window)
            .args(["-hide_banner", "-f", "avfoundation", "-list_devices", "true", "-i", ""])
            .output()
            .map_err(|error| format!("Could not enumerate AVFoundation audio devices using {ffmpeg}: {error}"))?;
        let text = format!("{}\n{}", String::from_utf8_lossy(&output.stderr), String::from_utf8_lossy(&output.stdout));
        let devices = parse_avfoundation_audio_devices(&text);
        if devices.is_empty() {
            return Err(format!("FFmpeg did not report AVFoundation audio devices. Verify microphone permission in macOS Privacy & Security settings. {}", tail_lines(&text, 8)));
        }
        Ok(AudioDeviceEnumeration {
            backend: "macos_avfoundation".to_owned(),
            devices,
            diagnostics: vec![
                "macOS audio inputs use AVFoundation. System-output capture requires a virtual loopback input such as BlackHole; AVFoundation does not expose system output as a normal microphone.".to_owned(),
                "Window and region video selection still requires a native ScreenCaptureKit selector.".to_owned(),
            ],
        })
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos", target_os = "android")))]
    { let _ = ffmpeg_path; Err("Audio device enumeration is not supported on this platform.".to_owned()) }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn ffmpeg_command(ffmpeg_path: &str, suppress_console_window: bool) -> Command {
    let mut command = Command::new(ffmpeg_path);
    #[cfg(windows)]
    if suppress_console_window {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    command
}

fn parse_dshow_audio_devices(text: &str) -> Vec<AudioDevice> {
    let mut in_audio_section = false;
    let mut devices = Vec::new();
    for line in text.lines() {
        if line.contains("DirectShow audio devices") { in_audio_section = true; continue; }
        if line.contains("DirectShow video devices") { in_audio_section = false; }
        if !in_audio_section || line.contains("Alternative name") { continue; }
        let Some((_, rest)) = line.split_once('"') else { continue; };
        let Some((name, _)) = rest.split_once('"') else { continue; };
        let name = name.trim();
        if name.is_empty() || devices.iter().any(|item: &AudioDevice| item.name == name) { continue; }
        devices.push(AudioDevice {
            id: name.to_owned(),
            name: name.to_owned(),
            backend: "windows_directshow".to_owned(),
            is_system_output: looks_like_loopback(name),
        });
    }
    devices
}

fn parse_pulse_sources(text: &str) -> Vec<AudioDevice> {
    text.lines().filter_map(|line| {
        let mut fields = line.split_whitespace();
        let _index = fields.next()?;
        let id = fields.next()?.trim();
        if id.is_empty() { return None; }
        let is_system = id.to_ascii_lowercase().ends_with(".monitor");
        Some(AudioDevice {
            id: id.to_owned(),
            name: if is_system { format!("System output · {id}") } else { id.to_owned() },
            backend: "linux_pulse".to_owned(),
            is_system_output: is_system,
        })
    }).collect()
}

fn parse_avfoundation_audio_devices(text: &str) -> Vec<AudioDevice> {
    let mut in_audio_section = false;
    let mut devices = Vec::new();
    for line in text.lines() {
        if line.contains("AVFoundation audio devices") { in_audio_section = true; continue; }
        if line.contains("AVFoundation video devices") { in_audio_section = false; }
        if !in_audio_section { continue; }
        let mut found: Option<(usize, String)> = None;
        for (open, _) in line.match_indices('[') {
            let Some(close_rel) = line[open + 1..].find(']') else { continue; };
            let close = open + 1 + close_rel;
            let index = line[open + 1..close].trim();
            if index.parse::<u32>().is_ok() {
                found = Some((close, index.to_owned()));
                break;
            }
        }
        let Some((close, index)) = found else { continue; };
        let name = line[close + 1..].trim();
        if name.is_empty() { continue; }
        devices.push(AudioDevice {
            id: index,
            name: name.to_owned(),
            backend: "macos_avfoundation".to_owned(),
            is_system_output: looks_like_loopback(name),
        });
    }
    devices
}

fn looks_like_loopback(name: &str) -> bool {
    let value = name.to_ascii_lowercase();
    ["stereo mix", "what u hear", "loopback", "monitor", "blackhole", "soundflower", "cable output"].iter().any(|needle| value.contains(needle))
}

fn tail_lines(text: &str, count: usize) -> String {
    text.lines().rev().take(count).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" | ")
}

#[cfg(test)]
mod tests {
    use super::{parse_avfoundation_audio_devices, parse_dshow_audio_devices, parse_pulse_sources};

    #[test]
    fn parses_directshow_audio_section_without_video_or_alternative_names() {
        let output = "[dshow] DirectShow video devices\n[dshow] \"Camera\"\n[dshow] DirectShow audio devices\n[dshow] \"Microphone (USB)\"\n[dshow] Alternative name \"@device_pnp_123\"\n";
        let devices = parse_dshow_audio_devices(output);
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].id, "Microphone (USB)");
    }

    #[test]
    fn parses_pulse_pipewire_sources_and_system_monitors() {
        let devices = parse_pulse_sources("42\talsa_input.usb-mic\tmodule-alsa-card.c\n43\talsa_output.pci.monitor\tmodule-alsa-card.c\n");
        assert_eq!(devices.len(), 2);
        assert!(!devices[0].is_system_output);
        assert!(devices[1].is_system_output);
    }

    #[test]
    fn parses_avfoundation_audio_indices() {
        let devices = parse_avfoundation_audio_devices("[AVFoundation indev @ 0x1] AVFoundation audio devices:\n[AVFoundation indev @ 0x1] [0] Built-in Microphone\n");
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].id, "0");
    }
}
