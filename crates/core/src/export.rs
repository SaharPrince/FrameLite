use crate::ZoomKeyframe;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportPreset { Original, YouTube1080p, Discord25Mb, Discord10Mb }
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackgroundPreset { None, Blur, Gradient, Wallpaper(String) }

pub fn discord_video_bitrate_kbps(duration_secs: f64, target_mb: u32, audio_kbps: u32) -> Result<u32, String> {
    if !duration_secs.is_finite() || duration_secs <= 0.0 {
        return Err("A positive, probed clip duration is required for a size-targeted Discord export.".to_owned());
    }
    if !matches!(target_mb, 10 | 25) {
        return Err("Discord export size must be 10 MB or 25 MB.".to_owned());
    }
    let target_bytes = (target_mb as f64) * 1_000_000.0;
    // Reserve 10% for MP4/container overhead, muxing variance, and rate-control overshoot.
    let total_kbps = target_bytes * 8.0 / duration_secs / 1000.0 * 0.90;
    let video_kbps = total_kbps - audio_kbps as f64;
    if video_kbps < 100.0 {
        return Err(format!("This clip is too long for a {target_mb} MB target at a usable video bitrate. Trim it or choose a larger export target."));
    }
    Ok(video_kbps.floor().min(100_000.0) as u32)
}

/// Original is a lossless stream-copy remux. Visual effects require an encoding preset.
pub fn build_ffmpeg_export_args(
    input_path: &str, output_path: &str, duration_secs: f64, fps: u32,
    preset: ExportPreset, background: &BackgroundPreset, auto_zoom: bool, keyframes: &[ZoomKeyframe],
) -> Result<Vec<String>, String> {
    build_ffmpeg_export_args_with_audio_tracks(input_path, output_path, duration_secs, fps, preset, background, auto_zoom, keyframes, 1)
}

/// Reserves aggregate audio bitrate for every preserved microphone/system stream.
pub fn build_ffmpeg_export_args_with_audio_tracks(
    input_path: &str, output_path: &str, duration_secs: f64, fps: u32,
    preset: ExportPreset, background: &BackgroundPreset, auto_zoom: bool, keyframes: &[ZoomKeyframe],
    audio_track_count: u32,
) -> Result<Vec<String>, String> {
    if input_path.trim().is_empty() || output_path.trim().is_empty() {
        return Err("Source and destination paths are required.".to_owned());
    }
    if matches!(preset, ExportPreset::Original) {
        return Ok(vec!["-hide_banner".into(), "-y".into(), "-i".into(), input_path.into(),
            "-map".into(), "0".into(), "-c".into(), "copy".into(), "-avoid_negative_ts".into(),
            "make_zero".into(), "-f".into(), "matroska".into(), output_path.into()]);
    }

    let audio_reserve_kbps = 96_u32.saturating_mul(audio_track_count);
    let (width, height, audio_kbps, video_options) = match preset {
        ExportPreset::YouTube1080p => (1920_u32, 1080_u32, 192, vec!["-crf".to_owned(), "20".to_owned()]),
        ExportPreset::Discord25Mb => (1920, 1080, 96, vec!["-b:v".to_owned(), format!("{}k", discord_video_bitrate_kbps(duration_secs, 25, audio_reserve_kbps)?)]),
        ExportPreset::Discord10Mb => (1280, 720, 96, vec!["-b:v".to_owned(), format!("{}k", discord_video_bitrate_kbps(duration_secs, 10, audio_reserve_kbps)?)]),
        ExportPreset::Original => unreachable!(),
    };
    let fps = fps.clamp(24, 60);
    let mut args = vec!["-hide_banner".into(), "-y".into(), "-i".into(), input_path.into()];
    let uses_background_input = matches!(background, BackgroundPreset::Gradient | BackgroundPreset::Wallpaper(_));
    match background {
        BackgroundPreset::Gradient => args.extend(["-f".into(), "lavfi".into(), "-i".into(),
            format!("gradients=s={width}x{height}:r={fps}:c0=0x101827:c1=0x4338ca:x0=0:y0=0:x1={width}:y1={height}")]),
        BackgroundPreset::Wallpaper(path) => {
            if path.trim().is_empty() { return Err("Choose an image file for the Wallpaper background preset.".to_owned()); }
            args.extend(["-loop".into(), "1".into(), "-i".into(), path.clone()]);
        }
        BackgroundPreset::None | BackgroundPreset::Blur => {}
    }

    let zoom = if auto_zoom && !keyframes.is_empty() { zoompan_filter(keyframes, width, height, fps) } else { None };
    let source = if let Some(filter) = zoom { format!("[0:v]{filter}[src];") } else { "[0:v]null[src];".to_owned() };
    let graph = match background {
        BackgroundPreset::None => format!("{source}[src]scale={width}:{height}:force_original_aspect_ratio=decrease,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,format=yuv420p[v]"),
        BackgroundPreset::Blur => format!("{source}[src]split=2[fg0][bg0];[bg0]scale={width}:{height}:force_original_aspect_ratio=increase,crop={width}:{height},boxblur=24:10[bg];[fg0]scale={width}:{height}:force_original_aspect_ratio=decrease[fg];[bg][fg]overlay=(W-w)/2:(H-h)/2,setsar=1,format=yuv420p[v]"),
        BackgroundPreset::Gradient | BackgroundPreset::Wallpaper(_) => format!("{source}[1:v]scale={width}:{height}:force_original_aspect_ratio=increase,crop={width}:{height}[bg];[src]scale={width}:{height}:force_original_aspect_ratio=decrease[fg];[bg][fg]overlay=(W-w)/2:(H-h)/2,setsar=1,format=yuv420p[v]"),
    };
    args.extend(["-filter_complex".into(), graph, "-map".into(), "[v]".into(), "-map".into(), "0:a?".into(),
        "-c:v".into(), "libx264".into(), "-preset".into(), "medium".into()]);
    args.extend(video_options);
    if matches!(preset, ExportPreset::Discord10Mb | ExportPreset::Discord25Mb) {
        if let Some(value) = args.windows(2).find(|pair| pair[0] == "-b:v").map(|pair| pair[1].trim_end_matches('k').parse::<u32>().unwrap_or(0)) {
            args.extend(["-maxrate".into(), format!("{value}k"), "-bufsize".into(), format!("{}k", value.saturating_mul(2))]);
        }
    }
    args.extend(["-pix_fmt".into(), "yuv420p".into(), "-r".into(), fps.to_string(), "-c:a".into(), "aac".into(),
        "-b:a".into(), format!("{audio_kbps}k"), "-movflags".into(), "+faststart".into()]);
    if uses_background_input { args.push("-shortest".into()); }
    args.extend(["-f".into(), "mp4".into(), output_path.into()]);
    Ok(args)
}

/// Millisecond-granularity lossless trim for editor timeline markers. FFmpeg
/// still seeks on packet/keyframe boundaries because stream copy is preserved.
pub fn build_ffmpeg_lossless_trim_args_ms(input: &str, output: &str, start_ms: u64, duration_ms: u64) -> Vec<String> {
    let mut args = vec!["-hide_banner".to_owned(), "-y".to_owned()];
    if start_ms > 0 {
        args.extend(["-ss".to_owned(), format!("{:.3}", start_ms as f64 / 1000.0)]);
    }
    args.extend(["-i".to_owned(), input.to_owned(), "-map".to_owned(), "0".to_owned(),
        "-c".to_owned(), "copy".to_owned()]);
    if duration_ms > 0 {
        args.extend(["-t".to_owned(), format!("{:.3}", duration_ms as f64 / 1000.0)]);
    }
    args.extend(["-avoid_negative_ts".to_owned(), "make_zero".to_owned(),
        "-f".to_owned(), "matroska".to_owned(), output.to_owned()]);
    args
}

fn zoompan_filter(keyframes: &[ZoomKeyframe], width: u32, height: u32, fps: u32) -> Option<String> {
    let mut ordered = keyframes.to_vec();
    ordered.sort_by_key(|item| (item.group, item.t_ms));
    let mut groups: Vec<Vec<ZoomKeyframe>> = Vec::new();
    for item in ordered {
        if let Some(group) = groups.last_mut().filter(|group| group.first().is_some_and(|first| first.group == item.group)) {
            group.push(item);
        } else { groups.push(vec![item]); }
    }
    let mut z = "1".to_owned();
    let mut x = "iw/2-(iw/zoom/2)".to_owned();
    let mut y = "ih/2-(ih/zoom/2)".to_owned();
    for group in groups.iter().rev() {
        if group.len() < 4 { continue; }
        let start = group[0].t_ms as f64 / 1000.0;
        let peak = group[1].t_ms as f64 / 1000.0;
        let hold_end = group[2].t_ms as f64 / 1000.0;
        let end = group[3].t_ms as f64 / 1000.0;
        if !(start < peak && peak <= hold_end && hold_end < end) { continue; }
        let max_zoom = group[1].zoom.clamp(1.0, 2.5);
        let center_x = group[1].x.clamp(0.0, 1.0);
        let center_y = group[1].y.clamp(0.0, 1.0);
        let ramp_in = peak - start;
        let ramp_out = end - hold_end;
        let window = format!("between(in_time,{start:.3},{end:.3})");
        let group_zoom = format!("if(lt(in_time,{peak:.3}),1+{:.3}*pow(sin((in_time-{start:.3})/{ramp_in:.3}*PI/2),2),if(lt(in_time,{hold_end:.3}),{max_zoom:.3},1+{:.3}*pow(cos((in_time-{hold_end:.3})/{ramp_out:.3}*PI/2),2)))", max_zoom - 1.0, max_zoom - 1.0);
        z = format!("if({window},{group_zoom},{z})");
        x = format!("if({window},max(0,min(iw-iw/zoom,{:.4}*iw-iw/zoom/2)),{x})", center_x);
        y = format!("if({window},max(0,min(ih-ih/zoom,{:.4}*ih-ih/zoom/2)),{y})", center_y);
    }
    if z == "1" { return None; }
    Some(format!("zoompan=z='{z}':x='{x}':y='{y}':d=1:s={width}x{height}:fps={fps}"))
}

#[cfg(test)]
mod tests {
    use super::{build_ffmpeg_export_args, build_ffmpeg_export_args_with_audio_tracks, discord_video_bitrate_kbps, BackgroundPreset, ExportPreset};
    use crate::ZoomKeyframe;

    #[test]
    fn discord_bitrate_reserves_audio_and_container_overhead() {
        let bitrate = discord_video_bitrate_kbps(60.0, 25, 96).unwrap();
        assert!(bitrate > 2_500 && bitrate < 3_000);
        let ten_mb = discord_video_bitrate_kbps(60.0, 10, 96).unwrap();
        assert!(ten_mb > 900 && ten_mb < 1_200);
        assert!(discord_video_bitrate_kbps(0.0, 25, 96).is_err());
        assert!(discord_video_bitrate_kbps(6_000.0, 10, 96).is_err());
    }
    #[test]
    fn millisecond_trim_preserves_stream_copy_and_fractional_seek() {
        let args = crate::export::build_ffmpeg_lossless_trim_args_ms("in.mkv", "out.mkv", 1250, 2750);
        assert!(args.windows(2).any(|p| p[0] == "-ss" && p[1] == "1.250"));
        assert!(args.windows(2).any(|p| p[0] == "-t" && p[1] == "2.750"));
        assert!(args.windows(2).any(|p| p[0] == "-c" && p[1] == "copy"));
    }

    #[test]
    fn original_export_is_lossless_stream_copy() {
        let args = build_ffmpeg_export_args("in.mkv", "out.mkv", 60.0, 30, ExportPreset::Original, &BackgroundPreset::None, false, &[]).unwrap();
        assert!(args.windows(2).any(|p| p[0] == "-c" && p[1] == "copy"));
        assert!(args.iter().any(|p| p == "0"));
    }
    #[test]
    fn youtube_export_uses_zoompan_and_blur_background() {
        let frames = vec![
            ZoomKeyframe { group: 0, t_ms: 0, x: 0.5, y: 0.5, zoom: 1.0 },
            ZoomKeyframe { group: 0, t_ms: 200, x: 0.5, y: 0.5, zoom: 1.55 },
            ZoomKeyframe { group: 0, t_ms: 700, x: 0.5, y: 0.5, zoom: 1.55 },
            ZoomKeyframe { group: 0, t_ms: 1100, x: 0.5, y: 0.5, zoom: 1.0 },
        ];
        let args = build_ffmpeg_export_args("in.mkv", "out.mp4", 60.0, 30, ExportPreset::YouTube1080p, &BackgroundPreset::Blur, true, &frames).unwrap();
        let graph = args.iter().position(|p| p == "-filter_complex").and_then(|i| args.get(i + 1)).unwrap();
        assert!(graph.contains("zoompan")); assert!(graph.contains("boxblur")); assert!(args.iter().any(|p| p == "mp4"));
    }
    #[test]
    fn discord_export_reserves_audio_for_each_preserved_stream() {
        let no_frames: [ZoomKeyframe; 0] = [];
        let one = build_ffmpeg_export_args_with_audio_tracks("in.mkv", "one.mp4", 60.0, 30,
            ExportPreset::Discord25Mb, &BackgroundPreset::None, false, &no_frames, 1).unwrap();
        let two = build_ffmpeg_export_args_with_audio_tracks("in.mkv", "two.mp4", 60.0, 30,
            ExportPreset::Discord25Mb, &BackgroundPreset::None, false, &no_frames, 2).unwrap();
        let bitrate = |args: &[String]| args.windows(2).find(|p| p[0] == "-b:v")
            .and_then(|p| p[1].trim_end_matches('k').parse::<u32>().ok()).unwrap();
        assert_eq!(bitrate(&one) - bitrate(&two), 96);
        assert!(two.windows(2).any(|p| p[0] == "-b:a" && p[1] == "96k"));
    }

    #[test]
    fn wallpaper_requires_a_path() {
        assert!(build_ffmpeg_export_args("in.mkv", "out.mp4", 10.0, 30, ExportPreset::YouTube1080p, &BackgroundPreset::Wallpaper(String::new()), false, &[]).is_err());
    }
}
