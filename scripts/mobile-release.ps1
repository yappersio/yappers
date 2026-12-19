param(
    [string[]]$Architectures = @('aarch64', 'x86_64'),
    [switch]$Benchmark,
    [switch]$PackageOnly,
    [string]$AndroidSdk = $env:ANDROID_HOME,
    [string]$AndroidNdk = $env:ANDROID_NDK_HOME,
    # The newest installed when empty.
    [string]$BuildTools
)

$ErrorActionPreference = 'Stop'
$workspace = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$frontend = Join-Path $workspace 'apps/desktop'
$cli = Join-Path $frontend 'node_modules/.bin/tauri.cmd'
if (!(Test-Path -LiteralPath $cli)) { throw 'Use the installed local Tauri CLI.' }
if (!$AndroidSdk -or !$AndroidNdk) { throw 'Set ANDROID_HOME and ANDROID_NDK_HOME.' }
$toolsDirectory = Get-ChildItem -LiteralPath (Join-Path $AndroidSdk 'build-tools') -Directory |
    Where-Object { !$BuildTools -or $_.Name -eq $BuildTools } |
    Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
if (!$toolsDirectory) { throw "No Android build-tools $BuildTools in $AndroidSdk." }
$align = Join-Path $toolsDirectory.FullName 'zipalign.exe'
$signer = Join-Path $toolsDirectory.FullName 'apksigner.bat'
$aapt = Join-Path $toolsDirectory.FullName 'aapt.exe'
$readElf = Join-Path $AndroidNdk 'toolchains/llvm/prebuilt/windows-x86_64/bin/llvm-readelf.exe'
# Gradle signs: the release key from YAPPERS_ANDROID_SIGNING (or ~/.yappers/android-signing.properties),
# else the debug keystore. See app/build.gradle.kts and scripts/android-create-release-key.ps1.
$debugSigned = $false
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$kind = if ($Benchmark) { 'benchmark' } else { 'release' }
$artifacts = Join-Path $workspace "target/mobile-$kind/$stamp"
New-Item -ItemType Directory -Path $artifacts -Force | Out-Null
$environmentNames = @('ANDROID_HOME', 'ANDROID_NDK_HOME', 'NDK_HOME', 'CARGO_BUILD_JOBS',
    'CARGO_PROFILE_RELEASE_OPT_LEVEL', 'CARGO_PROFILE_RELEASE_DEBUG', 'CARGO_PROFILE_RELEASE_STRIP',
    'ORG_GRADLE_PROJECT_hubReleaseBenchmark', 'YAPPERS_GOOGLE_SERVICES_JSON')
$previousEnvironment = @{}
foreach ($name in $environmentNames) { $previousEnvironment[$name] = [Environment]::GetEnvironmentVariable($name) }
Push-Location $frontend
try {
    $env:ANDROID_HOME = $AndroidSdk
    $env:ANDROID_NDK_HOME = $AndroidNdk
    $env:NDK_HOME = $AndroidNdk
    if (!$env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = '2' }
    $env:CARGO_PROFILE_RELEASE_OPT_LEVEL = '3'
    $env:CARGO_PROFILE_RELEASE_DEBUG = '0'
    $env:CARGO_PROFILE_RELEASE_STRIP = 'symbols'
    $env:ORG_GRADLE_PROJECT_hubReleaseBenchmark = $Benchmark.IsPresent.ToString().ToLowerInvariant()
    # FCM push (m12): a release without the Firebase client config cannot receive any push. The 0.0.1
    # APKs were built in a worktree, whose own .yappers folder had none, and shipped without it.
    # Use YAPPERS_GOOGLE_SERVICES_JSON, else this checkout's .yappers, else the main checkout's.
    if (!$env:YAPPERS_GOOGLE_SERVICES_JSON) {
        $common = (& git -C $workspace rev-parse --path-format=absolute --git-common-dir 2>$null)
        $candidates = @((Join-Path $workspace '.yappers/google-services.json'))
        if ($common) { $candidates += (Join-Path (Split-Path -Parent $common) '.yappers/google-services.json') }
        $found = $candidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
        if ($found) { $env:YAPPERS_GOOGLE_SERVICES_JSON = $found }
    }
    if (!$env:YAPPERS_GOOGLE_SERVICES_JSON -or !(Test-Path -LiteralPath $env:YAPPERS_GOOGLE_SERVICES_JSON)) {
        throw 'No Firebase client config: set YAPPERS_GOOGLE_SERVICES_JSON or put google-services.json in .yappers. Without it the APK gets no push.'
    }
    if (!$PackageOnly) {
        # Windows PowerShell 5.1 turns the CLI's stderr Info lines into terminating errors under Stop.
        $ErrorActionPreference = 'Continue'
        & $cli android build --apk --split-per-abi --target $Architectures *> (Join-Path $artifacts 'build.log')
        $buildExit = $LASTEXITCODE
        $ErrorActionPreference = 'Stop'
        if ($buildExit -ne 0) { throw "Release build failed; see $artifacts/build.log" }
    }
    $manifest = @()
    foreach ($architecture in $Architectures) {
        $flavor = switch ($architecture) { 'aarch64' { 'arm64' } 'x86_64' { 'x86_64' } default { throw 'Only ARM64 and emulator x86_64 are supported.' } }
        $outputDirectory = Join-Path $frontend "src-tauri/gen/android/app/build/outputs/apk/$flavor/release"
        $outputMetadata = Get-Content -LiteralPath (Join-Path $outputDirectory 'output-metadata.json') -Raw | ConvertFrom-Json
        if ($outputMetadata.variantName -ne "${flavor}Release" -or $outputMetadata.elements.Count -ne 1) { throw 'Unexpected APK output variant.' }
        $built = Join-Path $outputDirectory $outputMetadata.elements[0].outputFile
        $signature = & $signer verify --verbose --print-certs $built
        if ($LASTEXITCODE -ne 0) { throw 'APK signature verification failed; Gradle must sign the release.' }
        $architectureDebugSigned = [bool]($signature -match 'CN=Android Debug')
        $debugSigned = $debugSigned -or $architectureDebugSigned
        $suffix = if ($architectureDebugSigned) { '-debugsigned' } else { '' }
        $signed = Join-Path $artifacts "yappers-$flavor-$kind$suffix.apk"
        Copy-Item -LiteralPath $built -Destination $signed
        $signature | Set-Content -LiteralPath (Join-Path $artifacts "$flavor-signature.txt") -Encoding utf8
        if ($architectureDebugSigned) {
            Write-Warning '**********************************************************************'
            Write-Warning "* $flavor APK is DEBUG-SIGNED: no release key was configured."
            Write-Warning '* It cannot update a properly signed install. Testing only.'
            Write-Warning '* Create the key with scripts/android-create-release-key.ps1.'
            Write-Warning '**********************************************************************'
        }
        & $align -c -P 16 4 $signed
        if ($LASTEXITCODE -ne 0) { throw 'Signed APK alignment verification failed.' }
        $badging = & $aapt dump badging $signed
        if ($LASTEXITCODE -ne 0 -or ($badging -match 'application-debuggable')) { throw 'APK must be a non-debuggable release.' }
        $badging | Set-Content -LiteralPath (Join-Path $artifacts "$flavor-manifest.txt") -Encoding utf8
        # The google-services plugin writes google_app_id; without it FCM never starts (m12).
        $resources = & $aapt dump resources $signed
        if ($LASTEXITCODE -ne 0 -or !($resources -match 'string/google_app_id')) { throw 'APK has no Firebase config (google_app_id): it cannot receive push.' }
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $archive = [System.IO.Compression.ZipFile]::OpenRead($signed)
        try {
            $expectedAbi = if ($architecture -eq 'aarch64') { 'arm64-v8a' } else { 'x86_64' }
            $nativeEntries = @($archive.Entries | Where-Object { $_.FullName -match '^lib/.+\.so$' })
            if (!$nativeEntries.Count) { throw 'APK contains no native libraries.' }
            foreach ($entry in $nativeEntries) {
                if (!$entry.FullName.StartsWith("lib/$expectedAbi/")) { throw 'Unexpected ABI in split APK.' }
                $library = Join-Path $artifacts "$flavor-$($entry.Name)"
                [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $library)
                if ($entry.Name -eq 'libhub_desktop_lib.so') {
                    $triple = if ($architecture -eq 'aarch64') { 'aarch64-linux-android' } else { 'x86_64-linux-android' }
                    $releaseLibrary = Join-Path $workspace "target/$triple/release/libhub_desktop_lib.so"
                    if ((Get-FileHash -LiteralPath $library).Hash -ne (Get-FileHash -LiteralPath $releaseLibrary).Hash) { throw 'APK native code does not match the release output.' }
                }
                $sections = & $readElf --sections $library
                if ($LASTEXITCODE -ne 0 -or ($sections -match '\.debug_|\.symtab')) { throw 'APK still contains native debug symbols.' }
                $sections | Set-Content -LiteralPath "$library-sections.txt" -Encoding utf8
            }
        } finally { $archive.Dispose() }
        $manifest += [ordered]@{ architecture = $architecture; path = $signed; bytes = (Get-Item -LiteralPath $signed).Length; sha256 = (Get-FileHash -LiteralPath $signed -Algorithm SHA256).Hash }
    }
    [ordered]@{ kind = $kind; existingBuild = $PackageOnly.IsPresent; cargoOptimization = 3; cargoDebugInfo = 0; cargoStrip = 'symbols'; androidDebuggable = $false; r8 = $true; debugKeystoreSigned = $debugSigned; apks = $manifest } |
        ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $artifacts 'artifacts.json') -Encoding utf8
    Write-Output "Artifacts: $artifacts"
} finally {
    Pop-Location
    foreach ($name in $environmentNames) { [Environment]::SetEnvironmentVariable($name, $previousEnvironment[$name]) }
}
