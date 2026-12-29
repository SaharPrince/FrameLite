use clipforge_core::{build_ffmpeg_capture_args, enumerate_audio_devices, CaptureProfile};
#[cfg(windows)]
use clipforge_core::{CursorEventCollector, SidecarWriter};
use std::{env, process::{self, Command}};

#[cfg(windows)]
use std::io::{self, BufRead};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
#[cfg(windows)]
    let launched_without_arguments = args.is_empty();
    let exit_code = run(&args);

    #[cfg(windows)]
    if launched_without_arguments {
        println!("Press Enter to exit...");
        let mut input = String::new();
        let _ = io::stdin().read_line(&mut input);
    }

    if exit_code != 0 {
        process::exit(exit_code);
    }
}

fn run(args: &[String]) -> i32 {
    if args.is_empty() {
        return print_probe();
    }

    match args[0].as_str() {
        "--version" if args.len() == 1 => {
            println!("FrameLite Recorder 0.1.0");
            0
        }
        "--probe" if args.len() == 1 => print_probe(),
        "--list-audio-devices" if args.len() == 1 => list_audio_devices(),
        "--dry-run" if args.len() <= 2 => dry_run(args.get(1).map(String::as_str).unwrap_or("recording.mkv")),
        "--record" if (2..=3).contains(&args.len()) => {
            record(&args[1], args.get(2).map(String::as_str))
        }
        _ => {
            print_usage();
            2
        }
    }
}

fn print_probe() -> i32 {
    let profile = CaptureProfile::detect();
    match serde_json::to_string_pretty(&profile) {
        Ok(json) => {
            println!("{json}");
            0
        }
        Err(error) => {
            eprintln!("Could not serialize capture profile: {error}");
            1
        }
    }
}

fn list_audio_devices() -> i32 {
    let profile = CaptureProfile::detect();
    match enumerate_audio_devices(profile.ffmpeg_path.as_deref()) {
        Ok(devices) => match serde_json::to_string_pretty(&devices) {
            Ok(json) => { println!("{json}"); 0 }
            Err(error) => { eprintln!("Could not serialize audio device list: {error}"); 1 }
        },
        Err(error) => { eprintln!("{error}"); 1 }
    }
}

fn dry_run(output: &str) -> i32 {
    let profile = CaptureProfile::detect();
    let args = build_ffmpeg_capture_args(&profile, output, None);
    let executable = profile.ffmpeg_path.as_deref().unwrap_or("ffmpeg");

    println!("{}", format_command(executable, &args));
    if profile.ffmpeg_path.is_none() {
        eprintln!("FFmpeg was not found. This is a preview only; install FFmpeg or place it beside the recorder.");
    }
    0
}

fn record(output: &str, seconds: Option<&str>) -> i32 {
    let duration = match seconds {
        Some(value) => match value.parse::<u32>() {
            Ok(0) => {
                eprintln!("Recording duration must be greater than zero seconds.");
                return 2;
            }
            Ok(value) => Some(value),
            Err(_) => {
                eprintln!("Invalid duration: {value}. Expected a positive whole number of seconds.");
                return 2;
            }
        },
        None => None,
    };

    let profile = CaptureProfile::detect();
    let Some(ffmpeg_path) = profile.ffmpeg_path.as_deref() else {
        eprintln!("FFmpeg is not available. Place ffmpeg.exe beside framelite-recorder.exe or add FFmpeg to PATH.");
        return 1;
    };

    let args = build_ffmpeg_capture_args(&profile, output, duration);
    if args.is_empty() {
        eprintln!("Screen capture is not supported on this target platform.");
        return 1;
    }

    #[cfg(windows)]
    let cursor_collector = match SidecarWriter::for_recording(output) {
        Ok(writer) => match CursorEventCollector::start_with_output_size(writer, profile.width, profile.height) {
            Ok(collector) => Some(collector),
            Err(error) => {
                eprintln!("Cursor event collection is unavailable: {error}");
                None
            }
        },
        Err(error) => {
            eprintln!("Could not create cursor event sidecar: {error}");
            None
        }
    };

    eprintln!("Recording with {}. Press Ctrl+C to stop.", profile.display_name);
    let exit_code = match Command::new(ffmpeg_path).args(&args).status() {
        Ok(status) if status.success() => 0,
        Ok(status) => {
            eprintln!("FFmpeg exited with status {status}.");
            status.code().unwrap_or(1)
        }
        Err(error) => {
            eprintln!("Could not start FFmpeg at {ffmpeg_path}: {error}");
            1
        }
    };

    #[cfg(windows)]
    if let Some(collector) = cursor_collector {
        if let Err(error) = collector.stop() {
            eprintln!("Could not finish cursor event sidecar: {error}");
            if exit_code == 0 {
                return 1;
            }
        }
    }

    exit_code
}

fn format_command(executable: &str, args: &[String]) -> String {
    std::iter::once(executable)
        .chain(args.iter().map(String::as_str))
        .map(quote_argument)
        .collect::<Vec<_>>()
        .join(" ")
}

fn quote_argument(value: &str) -> String {
    if value.chars().any(|character| character.is_whitespace() || character == '"') {
        format!("\"{}\"", value.replace('"', "\\\""))
    } else {
        value.to_owned()
    }
}

fn print_usage() {
    eprintln!(
        "FrameLite Recorder 0.1.0\n\
         Usage:\n\
           framelite-recorder [--probe]\n\
           framelite-recorder --version\n\
           framelite-recorder --list-audio-devices\n\
           framelite-recorder --dry-run [output.mkv]\n\
           framelite-recorder --record <output.mkv> [seconds]"
    );
}

#[cfg(test)]
mod tests {
    use super::quote_argument;

    #[test]
    fn quotes_paths_containing_spaces() {
        assert_eq!(quote_argument("C:\\My Clips\\capture.mkv"), "\"C:\\My Clips\\capture.mkv\"");
    }
}
