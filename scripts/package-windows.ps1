# Build the ObNote Windows installer (Inno Setup) + portable zip.
#
# Prerequisites on the Windows build machine:
#   - Rust stable (rustup, MSVC toolchain) + Visual Studio Build Tools
#   - Inno Setup 6 (https://jrsoftware.org/isinfo.php) for the installer
#   - An SVG rasterizer for icons: python + cairosvg, or resvg on PATH
#     (scripts/generate-icons.sh is bash; on Windows run it via Git Bash,
#      or pre-generate build\icons\icon.ico and pass -SkipIcons)
#
# The exe is unsigned by default: SmartScreen will warn on first run
# ("More info" -> "Run anyway"). Code signing options are documented
# in docs/release.md.
param(
    [switch]$SkipIcons,
    [switch]$PortableOnly
)
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
Write-Host "ObNote $version (Windows)"

cargo build --release
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

if (-not $SkipIcons) {
    # Icon generation is best-effort: without an SVG rasterizer the
    # portable zip still ships (exe simply has no embedded icon;
    # build.rs already tolerates a missing icon.ico). The installer
    # below is skipped in that case because obnote.iss references
    # SetupIconFile=build\icons\icon.ico.
    bash scripts/generate-icons.sh build/icons
    if ($LASTEXITCODE -ne 0) {
        Write-Warning "icon generation failed; continuing without icons (see script header)"
    }
}

$stage = "build\windows-stage"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item "target\release\obnote.exe" "$stage\obnote.exe"
Copy-Item -Recurse "sample-vault" "$stage\sample-vault"
if (Test-Path "build\icons\icon.ico") {
    Copy-Item "build\icons\icon.ico" "$stage\icon.ico"
}

# Portable zip (no installer, unzip and run).
$zip = "build\ObNote-$version-windows-x64.zip"
if (Test-Path $zip) { Remove-Item $zip }
Compress-Archive -Path "$stage\*" -DestinationPath $zip
Write-Host "portable zip -> $zip"

if ($PortableOnly) { exit 0 }

if (-not (Test-Path "build\icons\icon.ico")) {
    Write-Warning "build\icons\icon.ico missing; installer skipped, portable zip is ready."
    exit 0
}

$iscc = Get-Command "ISCC.exe" -ErrorAction SilentlyContinue
if (-not $iscc) {
    $candidate = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
    if (Test-Path $candidate) { $iscc = $candidate }
}
if (-not $iscc) {
    Write-Warning "Inno Setup 6 (ISCC.exe) not found; installer skipped, portable zip is ready."
    exit 0
}
& $iscc "/DMyAppVersion=$version" "packaging\windows\obnote.iss"
if ($LASTEXITCODE -ne 0) { throw "Inno Setup failed" }
Write-Host "installer -> build\ObNote-$version-setup.exe"
