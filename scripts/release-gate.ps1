#requires -Version 5.1
<#
The owner's release-ready check: the version sources, an optional built latest.json, and the
updater gate evidence for exactly the previous public version and this tree's version.

Usage:
    powershell -NoProfile -File scripts/release-gate.ps1 -FromVersion 0.1.0
    powershell -NoProfile -File scripts/release-gate.ps1 -FromVersion 0.1.0 -ManifestPath path/to/latest.json

Android evidence is required when the manifest carries an android entry or -RequireAndroidGate is
passed. macOS evidence is required only with -RequireMacosGate, because the owner runs that gate
by hand on the Mac.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$FromVersion,
    [Parameter(Position = 0)]
    [string]$ManifestPath,
    [switch]$RequireAndroidGate,
    [switch]$RequireMacosGate
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$configPath = Join-Path $RepoRoot "apps/desktop/src-tauri/tauri.conf.json"
if (-not (Test-Path -LiteralPath $configPath -PathType Leaf)) {
    Write-Host "release gate FAILED: missing $configPath" -ForegroundColor Red
    exit 1
}
$config = Get-Content -LiteralPath $configPath -Raw | ConvertFrom-Json
$toVersion = $config.version
if ([string]::IsNullOrWhiteSpace($toVersion)) {
    Write-Host "release gate FAILED: tauri.conf.json has no version" -ForegroundColor Red
    exit 1
}
$evidence = Join-Path $RepoRoot "target/updater-evidence/release-gate/updater-gate-$FromVersion-to-$toVersion.json"
Write-Host "release gate: $FromVersion -> $toVersion"
Write-Host "  Windows evidence: $evidence"

$arguments = @(
    "-NoProfile", "-File", (Join-Path $PSScriptRoot "release-version-check.ps1"),
    "-UpdaterGateFrom", $FromVersion
)
if (-not [string]::IsNullOrWhiteSpace($ManifestPath)) {
    $arguments += $ManifestPath
}
if ($RequireAndroidGate) {
    $arguments += "-RequireAndroidGate"
}
if ($RequireMacosGate) {
    $arguments += "-RequireMacosGate"
}
& powershell @arguments
if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
}
Write-Host ""
Write-Host "release gate OK: updater evidence for $FromVersion -> $toVersion is present and passed"
exit 0
