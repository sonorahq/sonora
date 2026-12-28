param(
    [string]$Version = "0.0.0",
    [string]$Executable = "target/release/sonora.exe",
    [string]$Output = "dist"
)

$ErrorActionPreference = "Stop"
$root = Resolve-Path (Join-Path $PSScriptRoot "../..")
$source = Resolve-Path (Join-Path $root $Executable)
$outputPath = Join-Path $root $Output
New-Item -ItemType Directory -Force $outputPath | Out-Null

$iscc = @(
    (Join-Path ${env:ProgramFiles(x86)} "Inno Setup 6/ISCC.exe")
    (Join-Path $env:LOCALAPPDATA "Programs/Inno Setup 6/ISCC.exe")
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) {
    throw "Inno Setup 6 is not installed"
}

$bash = @(
    (Join-Path $env:ProgramFiles "Git/bin/bash.exe")
    (Join-Path $env:LOCALAPPDATA "Programs/Git/bin/bash.exe")
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $bash) {
    throw "Git for Windows is not installed, its bash stages the licences"
}
Push-Location $root
try {
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue target/licenses
    & $bash scripts/install-licenses.sh target/licenses
    if ($LASTEXITCODE -ne 0) {
        throw "install-licenses.sh failed with exit code $LASTEXITCODE"
    }
} finally {
    Pop-Location
}

$env:SONORA_VERSION = $Version.TrimStart("v")
if (-not $env:SONORA_ARCH) {
    $env:SONORA_ARCH = "x64compatible"
}
if (-not $env:SONORA_SETUP) {
    $env:SONORA_SETUP = "Sonora-Setup-$env:SONORA_VERSION-x64"
}
$env:SONORA_LICENSES = (Resolve-Path (Join-Path $root "target/licenses")).Path
$env:SONORA_EXE = $source.Path
$env:SONORA_DIST = (Resolve-Path $outputPath).Path

& $iscc (Join-Path $PSScriptRoot "sonora.iss")
if ($LASTEXITCODE -ne 0) {
    throw "Inno Setup failed with exit code $LASTEXITCODE"
}
