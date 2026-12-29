param(
    [switch]$TauriSidecars
)

$ErrorActionPreference = "Stop"

$archiveUrl = "https://www.gyan.dev/ffmpeg/builds/packages/ffmpeg-9.1-essentials_build.zip"
$expectedSha256 = "b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd"
$archive = Join-Path $env:RUNNER_TEMP "ffmpeg-9.1-essentials_build.zip"
$extract = Join-Path $env:RUNNER_TEMP "framelite-ffmpeg-9.1"

Invoke-WebRequest -Uri $archiveUrl -OutFile $archive
$actualSha256 = (Get-FileHash -Path $archive -Algorithm SHA256).Hash.ToLowerInvariant()
if ($actualSha256 -ne $expectedSha256) {
    throw "FFmpeg archive SHA-256 mismatch. Expected $expectedSha256, received $actualSha256."
}

Expand-Archive -Path $archive -DestinationPath $extract -Force
$ffmpeg = Get-ChildItem -Path $extract -Filter "ffmpeg.exe" -File -Recurse | Select-Object -First 1
$ffprobe = Get-ChildItem -Path $extract -Filter "ffprobe.exe" -File -Recurse | Select-Object -First 1
if ($null -eq $ffmpeg -or $null -eq $ffprobe) {
    throw "The pinned FFmpeg archive must contain both ffmpeg.exe and ffprobe.exe."
}

$licenseDir = Join-Path $env:RUNNER_TEMP "framelite-ffmpeg-legal"
New-Item -ItemType Directory -Force -Path $licenseDir | Out-Null
$licensePath = Join-Path $licenseDir "LICENSE-FFMPEG-GPLv3.txt"
Invoke-WebRequest -Uri "https://www.gnu.org/licenses/gpl-3.0.txt" -OutFile $licensePath

$ffmpegVersion = (& $ffmpeg.FullName -version 2>&1 | Select-Object -First 1)
$ffprobeVersion = (& $ffprobe.FullName -version 2>&1 | Select-Object -First 1)
$buildInfo = @(
    "Provider: Gyan Doshi (https://www.gyan.dev/ffmpeg/builds/)"
    "Package: FFmpeg 9.1 Essentials static Windows build"
    "Archive: $archiveUrl"
    "Archive SHA-256: $actualSha256"
    "FFmpeg: $ffmpegVersion"
    "FFprobe: $ffprobeVersion"
    "Upstream FFmpeg source: https://github.com/FFmpeg/FFmpeg/commit/74e4393595"
) -join [Environment]::NewLine

if ($TauriSidecars) {
    $target = "x86_64-pc-windows-msvc"
    $binaryDir = "apps/desktop/src-tauri/binaries"
    $resourceDir = "apps/desktop/src-tauri/resources"
    New-Item -ItemType Directory -Force -Path $binaryDir, $resourceDir | Out-Null
    $ffmpegSidecar = Join-Path $binaryDir "ffmpeg-$target.exe"
    $ffprobeSidecar = Join-Path $binaryDir "ffprobe-$target.exe"
    Copy-Item $ffmpeg.FullName $ffmpegSidecar
    Copy-Item $ffprobe.FullName $ffprobeSidecar
    foreach ($sidecar in @($ffmpegSidecar, $ffprobeSidecar)) {
        if (!(Test-Path -LiteralPath $sidecar -PathType Leaf) -or (Get-Item -LiteralPath $sidecar).Length -le 0) {
            throw "Tauri sidecar staging failed: $sidecar is missing or empty."
        }
    }
    Write-Host "Verified Tauri sidecars: $ffmpegSidecar and $ffprobeSidecar"
    Copy-Item $licensePath (Join-Path $resourceDir "LICENSE-FFMPEG-GPLv3.txt")
    Copy-Item "docs/THIRD_PARTY_NOTICES.md" (Join-Path $resourceDir "THIRD_PARTY_NOTICES.md")
    Set-Content -Path (Join-Path $resourceDir "FFMPEG-BUILD-INFO.txt") -Value $buildInfo -Encoding utf8
}
else {
    $destination = "dist/windows"
    New-Item -ItemType Directory -Force -Path $destination | Out-Null
    Copy-Item $ffmpeg.FullName (Join-Path $destination "ffmpeg.exe")
    Copy-Item $ffprobe.FullName (Join-Path $destination "ffprobe.exe")
    Copy-Item $licensePath (Join-Path $destination "LICENSE-FFMPEG-GPLv3.txt")
    Copy-Item "docs/THIRD_PARTY_NOTICES.md" (Join-Path $destination "THIRD_PARTY_NOTICES.md")
    Set-Content -Path (Join-Path $destination "FFMPEG-BUILD-INFO.txt") -Value $buildInfo -Encoding utf8
}
