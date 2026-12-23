<#
Builds the signed Google Play bundle (AAB) on this PC, from the same folder of files that
set-release-secrets.ps1 reads. Nothing is uploaded and no value is printed.

  powershell -ExecutionPolicy Bypass -File scripts\build-android-play.ps1 -From <folder>

-PreviousVersionCode: the highest version code ever uploaded to Play; 0 for the first upload.
#>
param(
    [Parameter(Mandatory = $true)][string]$From,
    [int]$PreviousVersionCode = 0,
    [string]$AndroidSdk = $(if ($env:ANDROID_HOME) { $env:ANDROID_HOME } else { Join-Path $env:LOCALAPPDATA 'Android\Sdk' }),
    [string]$AndroidNdk = $env:ANDROID_NDK_HOME
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'release-secrets.ps1')

$workspace = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$frontend = Join-Path $workspace 'apps\desktop'
$folder = (Resolve-Path -LiteralPath $From).Path
if (!(Test-Path -LiteralPath $AndroidSdk)) { throw 'Install the Android SDK or set ANDROID_HOME.' }
if (!$AndroidNdk) {
    $AndroidNdk = Get-ChildItem -LiteralPath (Join-Path $AndroidSdk 'ndk') -Directory |
        Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1 -ExpandProperty FullName
}
if (!$AndroidNdk) { throw 'Install the Android NDK.' }
if (!$env:JAVA_HOME) { throw 'Set JAVA_HOME to a JDK 17 or later.' }

$values = @{}
$missing = @()
foreach ($name in 'ANDROID_KEYSTORE', 'ANDROID_KEYSTORE_PASSWORD', 'ANDROID_KEY_ALIAS', 'ANDROID_KEY_PASSWORD', 'GOOGLE_SERVICES_JSON') {
    $secret = $secrets | Where-Object { $_.Name -eq $name }
    # Each file is checked here, so a wrong one fails now and not after the long build.
    try { $bytes = Read-Secret $secret $folder } catch { throw "$name`: $($_.Exception.Message)" }
    if ($null -eq $bytes) { $missing += $name; continue }
    $values[$name] = if ($secret.ContainsKey('Binary')) { (Find-SecretFile $secret $folder).FullName }
        else { [System.Text.Encoding]::UTF8.GetString($bytes) }
}
if ($missing.Count) { throw "Missing in the folder: $($missing -join ', ')" }

$set = @{
    ANDROID_HOME = $AndroidSdk
    ANDROID_NDK_HOME = $AndroidNdk
    NDK_HOME = $AndroidNdk
    YAPPERS_ANDROID_STORE_FILE = $values.ANDROID_KEYSTORE
    YAPPERS_ANDROID_STORE_PASSWORD = $values.ANDROID_KEYSTORE_PASSWORD
    YAPPERS_ANDROID_KEY_ALIAS = $values.ANDROID_KEY_ALIAS
    YAPPERS_ANDROID_KEY_PASSWORD = $values.ANDROID_KEY_PASSWORD
    YAPPERS_GOOGLE_SERVICES_JSON = $values.GOOGLE_SERVICES_JSON
    YAPPERS_PLAY_PREVIOUS_VERSION_CODE = "$PreviousVersionCode"
}
$before = @{}
foreach ($name in $set.Keys) { $before[$name] = [Environment]::GetEnvironmentVariable($name) }
$copied = Join-Path $frontend 'src-tauri\gen\android\app\google-services.json'
$hadCopy = Test-Path -LiteralPath $copied
$own = Get-Process -Id $PID
$own.PriorityClass = 'BelowNormal'
Push-Location $frontend
try {
    foreach ($name in $set.Keys) { [Environment]::SetEnvironmentVariable($name, $set[$name]) }
    # The key must open now, not after the long build. keytool reads the password from the environment.
    $keytool = Join-Path $env:JAVA_HOME 'bin\keytool.exe'
    & $keytool -list -keystore $values.ANDROID_KEYSTORE -storepass:env YAPPERS_ANDROID_STORE_PASSWORD -alias $values.ANDROID_KEY_ALIAS | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'The keystore does not open with this password, or holds no key with this alias.' }
    if (!(Test-Path -LiteralPath 'node_modules')) {
        & npm.cmd ci
        if ($LASTEXITCODE -ne 0) { throw 'npm ci failed.' }
    }
    & cargo fetch --locked --target aarch64-linux-android
    if ($LASTEXITCODE -ne 0) { throw 'The Rust packages could not be fetched.' }
    & npm.cmd run build:android-play
    if ($LASTEXITCODE -ne 0) { throw 'The Play build failed.' }
    $bundle = Join-Path $frontend 'src-tauri\gen\android\app\build\outputs\bundle\universalRelease\app-universal-release.aab'
    $version = (Get-Content -LiteralPath 'src-tauri\tauri.conf.json' -Raw -Encoding UTF8 | ConvertFrom-Json).version
    $output = Join-Path $workspace 'target\play'
    New-Item -ItemType Directory -Force -Path $output | Out-Null
    $final = Join-Path $output "Yappers_${version}_play_arm64.aab"
    Copy-Item -LiteralPath $bundle -Destination $final -Force
    Write-Host "Ready: $final"
    Write-Host "SHA-256: $((Get-FileHash -LiteralPath $final -Algorithm SHA256).Hash)"
}
finally {
    Pop-Location
    foreach ($name in $before.Keys) { [Environment]::SetEnvironmentVariable($name, $before[$name]) }
    if (!$hadCopy) { Remove-Item -LiteralPath $copied -Force -ErrorAction SilentlyContinue }
}
