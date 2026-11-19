#requires -Version 5.1
<#
Checks the release version sources and, when given, a built latest.json.

The app version lives in four shipped places plus the generated iOS and
Android metadata. This gate fails before packaging when any source disagrees,
so a release cannot ship an installer whose updater version or mobile bundle
version differs from the source tree.

Usage:
    powershell -NoProfile -File scripts/release-version-check.ps1
    powershell -NoProfile -File scripts/release-version-check.ps1 path/to/latest.json
    powershell -NoProfile -File scripts/release-version-check.ps1 path/to/latest.json -UpdaterGateFrom 0.1.0

The last form also requires the release gate evidence for exactly the previous
version and this tree's version. `scripts/release-gate.ps1` is the owner-facing
wrapper that always uses it.
#>
[CmdletBinding()]
param(
    [Parameter(Position = 0)]
    [string]$ManifestPath,
    [string]$RepoRoot,
    # The previous public version. When set, this release is not ready without
    # target/updater-evidence/release-gate/updater-gate-<from>-to-<to>.json passing.
    [string]$UpdaterGateFrom,
    [switch]$RequireAndroidGate,
    [switch]$RequireMacosGate
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

if (-not $RepoRoot) {
    $RepoRoot = Split-Path -Parent $PSScriptRoot
}
$RepoRoot = [System.IO.Path]::GetFullPath($RepoRoot)

$problems = New-Object System.Collections.Generic.List[string]
function Add-Problem {
    param([string]$Message)
    $problems.Add($Message)
}

function Read-TextFile {
    param([string]$Path, [string]$Label)
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        Add-Problem "missing $Label file: $Path"
        return $null
    }
    return Get-Content -LiteralPath $Path -Raw
}

function Read-JsonFile {
    param([string]$Path, [string]$Label)
    $text = Read-TextFile $Path $Label
    if ($null -eq $text) {
        return $null
    }
    try {
        return $text | ConvertFrom-Json
    }
    catch {
        Add-Problem "invalid JSON in $($Path): $($_.Exception.Message)"
        return $null
    }
}

function Get-PropertyValue {
    param($Object, [string]$Name)
    if ($null -eq $Object) {
        return $null
    }
    $property = $Object.PSObject.Properties[$Name]
    if ($null -eq $property) {
        return $null
    }
    return $property.Value
}

function Test-SemVer {
    param([string]$Value)
    return $Value -match '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$'
}

function Read-CargoPackageVersion {
    param([string]$Path, [string]$Label)
    $text = Read-TextFile $Path $Label
    if ($null -eq $text) {
        return $null
    }
    $section = ""
    foreach ($line in ($text -split "`r?`n")) {
        if ($line -match '^\s*\[([^\]]+)\]\s*$') {
            $section = $Matches[1]
            continue
        }
        if ($section -eq "package" -and $line -match '^\s*version\s*=\s*"([^"]+)"') {
            return $Matches[1]
        }
    }
    Add-Problem "$Label has no [package] version"
    return $null
}

function Read-CargoLockPackageVersion {
    param([string]$Path, [string]$Label, [string]$Package)
    $text = Read-TextFile $Path $Label
    if ($null -eq $text) {
        return $null
    }
    $inPackage = $false
    $name = $null
    foreach ($line in ($text -split "`r?`n")) {
        if ($line -eq "[[package]]") {
            $inPackage = $true
            $name = $null
            continue
        }
        if (-not $inPackage) {
            continue
        }
        if ($line -match '^name = "([^"]+)"') {
            $name = $Matches[1]
            continue
        }
        if ($name -eq $Package -and $line -match '^version = "([^"]+)"') {
            return $Matches[1]
        }
    }
    Add-Problem "$Label has no $Package package version"
    return $null
}

function Read-YamlScalar {
    param([string]$Path, [string]$Label, [string]$Key)
    $text = Read-TextFile $Path $Label
    if ($null -eq $text) {
        return $null
    }
    $pattern = '^\s*' + [regex]::Escape($Key) + ':\s*"?([^"\r\n]+)"?\s*$'
    foreach ($line in ($text -split "`r?`n")) {
        if ($line -match $pattern) {
            return $Matches[1].Trim()
        }
    }
    Add-Problem "$Label has no $Key"
    return $null
}

function Test-UpdaterGateEvidence {
    param([string]$Platform, [bool]$Required)
    if (-not $Required) {
        return
    }
    if ([string]::IsNullOrWhiteSpace($UpdaterGateFrom)) {
        Add-Problem "updater gate evidence requires -UpdaterGateFrom for $Platform"
        return
    }
    if (-not (Test-SemVer $UpdaterGateFrom)) {
        Add-Problem "updater gate from version '$UpdaterGateFrom' is not a valid SemVer"
        return
    }
    $prefix = if ($Platform -eq "windows") { "updater-gate" } else { "updater-gate-$Platform" }
    $name = "$prefix-$UpdaterGateFrom-to-${referenceVersion}.json"
    $path = Join-Path (Join-Path $RepoRoot "target/updater-evidence/release-gate") $name
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        Add-Problem "updater gate evidence missing for $Platform $UpdaterGateFrom -> ${referenceVersion}: $path"
        return
    }
    $value = Read-JsonFile $path "updater gate evidence ($Platform)"
    if ($null -eq $value) {
        return
    }
    if ((Get-PropertyValue $value "passed") -ne $true) {
        Add-Problem "updater gate evidence did not pass: $path"
    }
    if ((Get-PropertyValue $value "platform") -ne $Platform) {
        Add-Problem "updater gate evidence is not for ${Platform}: $path"
    }
    if ((Get-PropertyValue $value "fromVersion") -ne $UpdaterGateFrom) {
        Add-Problem "updater gate evidence is not from ${UpdaterGateFrom}: $path"
    }
    if ((Get-PropertyValue $value "toVersion") -ne $referenceVersion) {
        Add-Problem "updater gate evidence is not to ${referenceVersion}: $path"
    }
}

function Read-PlistString {
    param([string]$Path, [string]$Label, [string]$Key)
    $text = Read-TextFile $Path $Label
    if ($null -eq $text) {
        return $null
    }
    $pattern = '(?s)<key>\s*' + [regex]::Escape($Key) + '\s*</key>\s*<string>([^<]*)</string>'
    $match = [regex]::Match($text, $pattern)
    if (-not $match.Success) {
        Add-Problem "$Label has no $Key"
        return $null
    }
    return $match.Groups[1].Value.Trim()
}

$packagePath = Join-Path $RepoRoot "apps/desktop/package.json"
$configPath = Join-Path $RepoRoot "apps/desktop/src-tauri/tauri.conf.json"
$cargoPath = Join-Path $RepoRoot "apps/desktop/src-tauri/Cargo.toml"
$lockPath = Join-Path $RepoRoot "Cargo.lock"
$projectPath = Join-Path $RepoRoot "apps/desktop/src-tauri/gen/apple/project.yml"
$iosPlistPath = Join-Path $RepoRoot "apps/desktop/src-tauri/gen/apple/hub-desktop_iOS/Info.plist"
$gradlePath = Join-Path $RepoRoot "apps/desktop/src-tauri/gen/android/app/build.gradle.kts"
$androidVersionPath = Join-Path $RepoRoot "apps/desktop/scripts/android-play-version.mjs"

$package = Read-JsonFile $packagePath "desktop package"
$config = Read-JsonFile $configPath "Tauri configuration"
$configVersion = Get-PropertyValue $config "version"
$packageVersion = Get-PropertyValue $package "version"
$cargoVersion = Read-CargoPackageVersion $cargoPath "desktop Cargo.toml"
$lockVersion = Read-CargoLockPackageVersion $lockPath "Cargo.lock" "hub-desktop"
$projectShortVersion = Read-YamlScalar $projectPath "iOS project.yml" "CFBundleShortVersionString"
$projectBundleVersion = Read-YamlScalar $projectPath "iOS project.yml" "CFBundleVersion"
$plistShortVersion = Read-PlistString $iosPlistPath "iOS Info.plist" "CFBundleShortVersionString"
$plistBundleVersion = Read-PlistString $iosPlistPath "iOS Info.plist" "CFBundleVersion"

$referenceVersion = $configVersion
if ([string]::IsNullOrWhiteSpace($referenceVersion)) {
    $referenceVersion = $packageVersion
}
if ([string]::IsNullOrWhiteSpace($referenceVersion)) {
    Add-Problem "no app version found in tauri.conf.json or package.json"
    $referenceVersion = ""
}
elseif (-not (Test-SemVer $referenceVersion)) {
    Add-Problem "app version '$referenceVersion' is not a valid SemVer"
}

$versionSources = @(
    @{ Label = "apps/desktop/package.json"; Value = $packageVersion },
    @{ Label = "apps/desktop/src-tauri/tauri.conf.json"; Value = $configVersion },
    @{ Label = "apps/desktop/src-tauri/Cargo.toml"; Value = $cargoVersion },
    @{ Label = "Cargo.lock (hub-desktop)"; Value = $lockVersion },
    @{ Label = "gen/apple/project.yml CFBundleShortVersionString"; Value = $projectShortVersion },
    @{ Label = "gen/apple/hub-desktop_iOS/Info.plist CFBundleShortVersionString"; Value = $plistShortVersion }
)
foreach ($source in $versionSources) {
    if ($source.Value -ne $referenceVersion) {
        Add-Problem "app version mismatch: $($source.Label) = '$($source.Value)', expected '$referenceVersion'"
    }
}

$bundle = Get-PropertyValue $config "bundle"
$ios = Get-PropertyValue $bundle "iOS"
$bundleVersion = Get-PropertyValue $ios "bundleVersion"
if ([string]::IsNullOrWhiteSpace($bundleVersion)) {
    Add-Problem "tauri.conf.json has no bundle.iOS.bundleVersion"
}
elseif ($bundleVersion -notmatch '^[0-9]+$') {
    Add-Problem "iOS bundle version '$bundleVersion' must be an integer string"
}
foreach ($source in @(
    @{ Label = "gen/apple/project.yml CFBundleVersion"; Value = $projectBundleVersion },
    @{ Label = "gen/apple/hub-desktop_iOS/Info.plist CFBundleVersion"; Value = $plistBundleVersion }
)) {
    if ($source.Value -ne $bundleVersion) {
        Add-Problem "iOS bundle version mismatch: $($source.Label) = '$($source.Value)', expected '$bundleVersion'"
    }
}

$gradleText = Read-TextFile $gradlePath "Android build.gradle.kts"
$androidCode = $null
if ($null -ne $gradleText) {
    if ($gradleText -notmatch 'appConfig\["version"\]') {
        Add-Problem "Android build.gradle.kts does not read the app version from tauri.conf.json"
    }
    if ($gradleText -notmatch 'versionCode\s*=\s*appVersionCode\.toInt\(\)') {
        Add-Problem "Android build.gradle.kts does not assign versionCode from appVersionCode"
    }
    if ($gradleText -notmatch 'versionName\s*=\s*appVersion') {
        Add-Problem "Android build.gradle.kts does not assign versionName from appVersion"
    }
    $formula = [regex]::Match($gradleText, 'versionParts\[0\]\s*\*\s*(\d+)\s*\+\s*versionParts\[1\]\s*\*\s*(\d+)\s*\+\s*versionParts\[2\]')
    if (-not $formula.Success) {
        Add-Problem "Android build.gradle.kts has no versionCode derivation formula"
    }
    elseif ($formula.Groups[1].Value -ne "1000000" -or $formula.Groups[2].Value -ne "1000") {
        Add-Problem "Android versionCode formula must be major*1000000 + minor*1000 + patch"
    }
}
$androidHelperText = Read-TextFile $androidVersionPath "Android Play version helper"
if ($null -ne $androidHelperText) {
    if ($androidHelperText -notmatch 'major\s*\*\s*1_000_000\s*\+\s*minor\s*\*\s*1_000\s*\+\s*patch') {
        Add-Problem "apps/desktop/scripts/android-play-version.mjs formula does not match the Android versionCode derivation"
    }
}
if ($referenceVersion -match '^(\d+)\.(\d+)\.(\d+)$') {
    $major = [long]$Matches[1]
    $minor = [long]$Matches[2]
    $patch = [long]$Matches[3]
    $androidCode = $major * 1000000 + $minor * 1000 + $patch
    if ($major -gt 2100 -or $minor -ge 1000 -or $patch -ge 1000) {
        Add-Problem "app version $referenceVersion cannot be encoded as an Android versionCode"
    }
    elseif ($androidCode -lt 1 -or $androidCode -gt 2100000000) {
        Add-Problem "derived Android versionCode $androidCode is outside 1..2100000000"
    }
}
else {
    Add-Problem "app version $referenceVersion is not a stable major.minor.patch for Android"
}

$requiredPlatforms = @(
    "windows-x86_64",
    "darwin-aarch64",
    "linux-x86_64",
    "linux-x86_64-deb",
    "linux-x86_64-rpm"
)
$hasAndroid = $false
if (-not [string]::IsNullOrWhiteSpace($ManifestPath)) {
    $resolvedManifest = $ManifestPath
    if (-not [System.IO.Path]::IsPathRooted($resolvedManifest)) {
        $resolvedManifest = Join-Path (Get-Location).Path $resolvedManifest
    }
    $manifest = Read-JsonFile $resolvedManifest "updater manifest"
    if ($null -ne $manifest) {
        $manifestVersion = Get-PropertyValue $manifest "version"
        if ($manifestVersion -ne $referenceVersion) {
            Add-Problem "latest.json version '$manifestVersion' does not match app version '$referenceVersion'"
        }
        $notes = Get-PropertyValue $manifest "notes"
        if ($null -eq $notes -or $notes -isnot [string]) {
            Add-Problem "latest.json has no string notes"
        }
        $pubDate = Get-PropertyValue $manifest "pub_date"
        if ([string]::IsNullOrWhiteSpace($pubDate)) {
            Add-Problem "latest.json has no pub_date"
        }
        else {
            try {
                [datetimeoffset]::Parse($pubDate, [System.Globalization.CultureInfo]::InvariantCulture) | Out-Null
            }
            catch {
                Add-Problem "latest.json pub_date '$pubDate' is not an ISO-8601 timestamp"
            }
        }
        $platforms = Get-PropertyValue $manifest "platforms"
        if ($null -eq $platforms) {
            Add-Problem "latest.json has no platforms object"
        }
        else {
            $presentPlatforms = @($platforms.PSObject.Properties.Name)
            foreach ($required in $requiredPlatforms) {
                if ($presentPlatforms -notcontains $required) {
                    Add-Problem "latest.json is missing platform '$required'"
                    continue
                }
                $entry = Get-PropertyValue $platforms $required
                $url = Get-PropertyValue $entry "url"
                $signature = Get-PropertyValue $entry "signature"
                if ([string]::IsNullOrWhiteSpace($url) -or $url -notmatch '^https://') {
                    Add-Problem "latest.json platform '$required' has no HTTPS url"
                }
                elseif ($url -notmatch ('/v' + [regex]::Escape($referenceVersion) + '/')) {
                    Add-Problem "latest.json platform '$required' url does not name release v$referenceVersion"
                }
                if ([string]::IsNullOrWhiteSpace($signature) -or $signature -notmatch '^[A-Za-z0-9+/=]+$') {
                    Add-Problem "latest.json platform '$required' has no valid signature"
                }
            }
            foreach ($present in $presentPlatforms) {
                if ($requiredPlatforms -notcontains $present) {
                    Add-Problem "latest.json has unexpected platform '$present'"
                }
            }
        }
        $android = Get-PropertyValue $manifest "android"
        if ($null -ne $android) {
            $hasAndroid = $true
            $androidVersion = Get-PropertyValue $android "version"
            $androidUrl = Get-PropertyValue $android "url"
            $androidSha = Get-PropertyValue $android "sha256"
            if ($androidVersion -ne $referenceVersion) {
                Add-Problem "latest.json android version '$androidVersion' does not match app version '$referenceVersion'"
            }
            if ([string]::IsNullOrWhiteSpace($androidUrl) -or $androidUrl -notmatch '^https://') {
                Add-Problem "latest.json android entry has no HTTPS url"
            }
            elseif ($androidUrl -notmatch ('/v' + [regex]::Escape($referenceVersion) + '/')) {
                Add-Problem "latest.json android url does not name release v$referenceVersion"
            }
            if ([string]::IsNullOrWhiteSpace($androidSha) -or $androidSha -notmatch '^[0-9a-fA-F]{64}$') {
                Add-Problem "latest.json android sha256 must be 64 hexadecimal characters"
            }
        }
    }
}

Test-UpdaterGateEvidence "windows" (-not [string]::IsNullOrWhiteSpace($UpdaterGateFrom))
Test-UpdaterGateEvidence "android" ($RequireAndroidGate -or $hasAndroid)
Test-UpdaterGateEvidence "macos" ([bool]$RequireMacosGate)

Write-Host "release version check"
foreach ($source in $versionSources) {
    Write-Host ("  {0}: {1}" -f $source.Label, $source.Value)
}
Write-Host ("  {0}: {1}" -f "tauri.conf.json bundle.iOS.bundleVersion", $bundleVersion)
if ($null -ne $androidCode) {
    Write-Host ("  Android versionCode: {0}" -f $androidCode)
}
if (-not [string]::IsNullOrWhiteSpace($ManifestPath)) {
    Write-Host ("  latest.json: {0}" -f $ManifestPath)
}

if ($problems.Count -gt 0) {
    Write-Host ""
    Write-Host "release version check FAILED:" -ForegroundColor Red
    foreach ($problem in $problems) {
        Write-Host (" - {0}" -f $problem) -ForegroundColor Red
    }
    exit 1
}

Write-Host ""
Write-Host "release version check OK"
exit 0
