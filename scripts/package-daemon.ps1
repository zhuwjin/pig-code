param(
  [switch]$SkipRust,
  [string]$OutDir = ""
)

$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
if (-not $OutDir) {
  $OutDir = Join-Path $repoRoot "dist"
}

if (-not $SkipRust) {
  Push-Location $repoRoot
  try {
    cargo build --release --locked --bin pig-daemon
    cargo build --release --locked -p pig-core --bin pig-windows-sandbox
  } finally {
    Pop-Location
  }
}

$daemonExe = Join-Path $repoRoot "target\release\pig-daemon.exe"
$sandboxExe = Join-Path $repoRoot "target\release\pig-windows-sandbox.exe"
if (-not (Test-Path $daemonExe)) {
  throw "Missing release binary: $daemonExe (run without -SkipRust first)"
}
if (-not (Test-Path $sandboxExe)) {
  throw "Missing release binary: $sandboxExe (run without -SkipRust first)"
}

$arch = if ($env:PROCESSOR_ARCHITECTURE -eq "ARM64") { "arm64" } else { "x64" }
$bundleName = "pig-daemon-windows-$arch"
$bundleDir = Join-Path $OutDir $bundleName
$zipPath = Join-Path $OutDir "$bundleName.zip"

# Stop only daemon binaries running from the previous daemon output directory.
Get-CimInstance Win32_Process |
  Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($bundleDir, [System.StringComparison]::OrdinalIgnoreCase) } |
  ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }

if (Test-Path $bundleDir) {
  Remove-Item -Path $bundleDir -Recurse -Force
}
if (Test-Path $zipPath) {
  Remove-Item -Path $zipPath -Force
}

New-Item -ItemType Directory -Force -Path $bundleDir | Out-Null
Copy-Item $daemonExe -Destination $bundleDir -Force
Copy-Item $sandboxExe -Destination $bundleDir -Force

Compress-Archive -Path (Join-Path $bundleDir "*") -DestinationPath $zipPath -Force

Write-Host "Packaged standalone daemon directory: $bundleDir"
Write-Host "Packaged standalone daemon archive:   $zipPath"
