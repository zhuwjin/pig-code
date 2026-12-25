param(
  [switch]$SkipRust,
  [string[]]$NshArgs = @()
)

$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$desktopDir = Join-Path $repoRoot "apps\desktop"
$outDir = Join-Path $desktopDir ".nsh\out\pig-code"
$stageDir = Join-Path $desktopDir "pig-daemon"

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

# Stop only binaries running from the previous packaged output directory.
Get-CimInstance Win32_Process |
  Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($outDir, [System.StringComparison]::OrdinalIgnoreCase) } |
  ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }

New-Item -ItemType Directory -Force -Path $stageDir | Out-Null
Copy-Item $daemonExe -Destination $stageDir -Force
Copy-Item $sandboxExe -Destination $stageDir -Force

if (-not $env:GHOSTTY_RELEASE_DIR) {
  $defaultGhostty = Join-Path $env:USERPROFILE ".cache\ghostty-vt-1.0.1"
  if (Test-Path $defaultGhostty) {
    $env:GHOSTTY_RELEASE_DIR = $defaultGhostty
  }
}

Push-Location $desktopDir
try {
  nsh package --target windows @NshArgs
  if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
  }
} finally {
  Pop-Location
}
