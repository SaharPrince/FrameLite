# Third-party notices

## Optional Windows FFmpeg runtime

The default FrameLite Windows recorder and desktop installer do not download or bundle FFmpeg. When the manual bundle_ffmpeg workflow input is enabled, the Windows packages include ffmpeg.exe and ffprobe.exe from Gyan Doshi's FFmpeg 9.1 Essentials static Windows build. The Tauri NSIS sidecars are staged through bundle.externalBin and installed next to FrameLite.exe, which is the first location checked by FrameLite's runtime resolver.

The bundle is opt-in and defaults to off. For a bundled release, run the workflow manually against the intended `v*` tag and set `bundle_ffmpeg=true`; an ordinary tag push publishes without the optional binaries. The same flag stages the pair for both the portable package and the Tauri desktop installer.

- Build provider and package details: https://www.gyan.dev/ffmpeg/builds/
- Pinned package: https://www.gyan.dev/ffmpeg/builds/packages/ffmpeg-9.1-essentials_build.zip
- Pinned SHA-256: b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd
- Upstream FFmpeg source revision: https://github.com/FFmpeg/FFmpeg/commit/74e4393595
- GPL version 3 text: https://www.gnu.org/licenses/gpl-3.0.txt

Gyan identifies its Windows builds as 64-bit, static, and GPLv3-licensed. The optional packaging workflow verifies the downloaded archive against the SHA-256 above, records the executable version strings and archive digest in FFMPEG-BUILD-INFO.txt, and includes the GPLv3 license text as LICENSE-FFMPEG-GPLv3.txt.

**Redistribution notice:** A portable ZIP or desktop installer containing these executables includes GPLv3 software. Anyone redistributing that combined package is responsible for meeting the applicable GPLv3 terms, including providing the complete corresponding source and required notices for the exact build and all included components. Preserve the bundled build metadata and source information. The optional binary bundle does not change the licensing of FrameLite's own source files; it does add third-party GPLv3 software to that distributed package. Obtain legal advice for a commercial redistribution decision.

FrameLite is not affiliated with or endorsed by the FFmpeg project or Gyan Doshi.
