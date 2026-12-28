param(
  [switch]$WithDaemon,
  [switch]$SkipRust,
  [string[]]$NshArgs = @()
)

$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$desktopDir = Join-Path $repoRoot "apps\desktop"
$outDir = Join-Path $desktopDir ".nsh\out\pig-code"
$legacyStageDir = Join-Path $desktopDir "pig-daemon"

# Stop only client binaries running from the previous packaged output directory.
Get-CimInstance Win32_Process |
  Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($outDir, [System.StringComparison]::OrdinalIgnoreCase) } |
  ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }

# Ensure no stale daemon staging folder remains in the desktop app directory.
if (Test-Path $legacyStageDir) {
  Remove-Item -Path $legacyStageDir -Recurse -Force
}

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

if ($WithDaemon) {
  $daemonScript = Join-Path $PSScriptRoot "package-daemon.ps1"
  if ($SkipRust) {
    & $daemonScript -SkipRust
  } else {
    & $daemonScript
  }
}
