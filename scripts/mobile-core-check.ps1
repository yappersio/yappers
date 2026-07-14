[CmdletBinding()]
param(
    [string]$Target = "aarch64-linux-android",
    [int]$ApiLevel = 24
)

$ErrorActionPreference = "Stop"

function Stop-WithBlocker([string]$Message) {
    Write-Error "mobile_core_compile_or_blockers: BLOCKED - $Message"
    exit 2
}

if ($Target -ne "aarch64-linux-android") {
    Stop-WithBlocker "unsupported script target '$Target'"
}

$installedTargets = @(rustup target list --installed)
if ($LASTEXITCODE -ne 0 -or $Target -notin $installedTargets) {
    Stop-WithBlocker "Rust target '$Target' is not installed; run 'rustup target add $Target'"
}

$sdkCandidates = @(
    @(
        $env:ANDROID_HOME,
        $env:ANDROID_SDK_ROOT,
        $(if ($env:LOCALAPPDATA) { Join-Path $env:LOCALAPPDATA "Android\Sdk" })
    ) | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Container) }
)

if ($sdkCandidates.Count -eq 0) {
    Stop-WithBlocker "Android SDK not found through ANDROID_HOME, ANDROID_SDK_ROOT, or LOCALAPPDATA"
}

$sdk = (Resolve-Path -LiteralPath $sdkCandidates[0]).Path
$ndkCandidates = @(Get-ChildItem -LiteralPath (Join-Path $sdk "ndk") -Directory -ErrorAction SilentlyContinue |
    Where-Object { [version]::TryParse($_.Name, [ref]([version]$null)) } |
    Sort-Object { [version]$_.Name } -Descending)
if ($ndkCandidates.Count -eq 0) {
    Stop-WithBlocker "Android NDK not found below '$sdk\ndk'"
}

$ndk = $ndkCandidates[0].FullName
$toolchain = Join-Path $ndk "toolchains\llvm\prebuilt\windows-x86_64\bin"
$clang = Join-Path $toolchain "aarch64-linux-android$ApiLevel-clang.cmd"
$archiver = Join-Path $toolchain "llvm-ar.exe"
if (-not (Test-Path -LiteralPath $clang -PathType Leaf)) {
    Stop-WithBlocker "NDK compiler not found at '$clang'"
}
if (-not (Test-Path -LiteralPath $archiver -PathType Leaf)) {
    Stop-WithBlocker "NDK archiver not found at '$archiver'"
}

$env:ANDROID_HOME = $sdk
$env:ANDROID_NDK_HOME = $ndk
$env:NDK_HOME = $ndk
$env:CC_aarch64_linux_android = $clang
$env:AR_aarch64_linux_android = $archiver
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = $clang

$packages = @(
    "hub-core",
    "hub-crypto",
    "hub-viewbase",
    "hub-store",
    "hub-net",
    "hub-app"
)

foreach ($package in $packages) {
    Write-Host "Checking $package for $Target"
    & cargo check -p $package --target $Target
    if ($LASTEXITCODE -ne 0) {
        Stop-WithBlocker "'$package' failed to compile for '$Target'"
    }
}

Write-Host "Checking Tauri bridge library for $Target"
& cargo check -p hub-desktop --lib --target $Target
if ($LASTEXITCODE -ne 0) {
    Stop-WithBlocker "Tauri bridge library failed to compile for '$Target'"
}

Write-Host "mobile_core_compile_or_blockers: PASS ($Target, API $ApiLevel, NDK $($ndkCandidates[0].Name))"
