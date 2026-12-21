$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$toolchain = "nightly-2026-07-10"
$wslDistribution = if ($env:HUB_FUZZ_WSL_DISTRO) { $env:HUB_FUZZ_WSL_DISTRO } else { "Ubuntu" }

$wsl = Get-Command wsl.exe -ErrorAction SilentlyContinue
if ($null -ne $wsl) {
    wsl.exe -d $wslDistribution -- true 2>$null
    if ($LASTEXITCODE -eq 0) {
        $wslRepoRoot = wsl.exe -d $wslDistribution -- bash -lc "wslpath -a '$repoRoot'"
        if ($LASTEXITCODE -ne 0) {
            throw "failed to map repository path into WSL"
        }
        wsl.exe -d $wslDistribution -- bash -lc "cd '$wslRepoRoot' && bash scripts/fuzz-smoke.sh"
        if ($LASTEXITCODE -ne 0) {
            throw "WSL cargo fuzz smoke run failed"
        }
        exit 0
    }
}

$visualStudioRoots = @(
    "${env:ProgramFiles(x86)}\Microsoft Visual Studio",
    "$env:ProgramFiles\Microsoft Visual Studio"
)
$asanRuntime = Get-ChildItem $visualStudioRoots -Recurse -Filter "clang_rt.asan_dynamic-x86_64.dll" -ErrorAction SilentlyContinue |
    Where-Object { $_.FullName -match "Hostx64\\x64" } |
    Select-Object -First 1

if ($null -eq $asanRuntime) {
    throw "Visual Studio C++ AddressSanitizer runtime is required (Microsoft.VisualStudio.Component.VC.ASAN)"
}

$env:PATH = "$($asanRuntime.Directory.FullName);$env:PATH"
$tempRoot = [System.IO.Path]::GetFullPath([System.IO.Path]::GetTempPath())
$smokeCorpus = Join-Path $tempRoot ("hub-fuzz-" + [System.Guid]::NewGuid().ToString("N"))
[System.IO.Directory]::CreateDirectory($smokeCorpus) | Out-Null
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)

foreach ($line in Get-Content (Join-Path $repoRoot "testdata/wire/golden-vectors.txt")) {
    if (-not $line -or $line.StartsWith("#")) {
        continue
    }
    $name, $hex = $line.Split("=", 2)
    if ($name -notmatch "^[A-Z0-9_]+$") {
        throw "invalid golden vector name: $name"
    }
    [System.IO.File]::WriteAllText((Join-Path $smokeCorpus $name), "hex:$hex`n", $utf8NoBom)
}

$errorSeedCount = 0
foreach ($line in Get-Content (Join-Path $repoRoot "testdata/wire/error-vectors.txt")) {
    if (-not $line -or $line.StartsWith("#")) {
        continue
    }
    $name, $decoder, $expected, $input = $line.Split("|", 4)
    if ($name -notmatch "^[A-Z0-9_]+$") {
        throw "invalid error vector name: $name"
    }
    $target = Join-Path $smokeCorpus "ERROR_$name"
    if ($input.StartsWith("hex:")) {
        [System.IO.File]::WriteAllText($target, "$input`n", $utf8NoBom)
    }
    elseif ($input.StartsWith("repeat:")) {
        $parts = $input.Split(":")
        if ($parts.Count -ne 3) {
            throw "invalid repeat fixture: $input"
        }
        $byte = [System.Convert]::ToByte($parts[1], 16)
        $length = [int]$parts[2]
        if ($length -lt 1) {
            throw "repeat fixture length must be positive"
        }
        $bytes = New-Object byte[] $length
        if ($byte -ne 0) {
            for ($index = 0; $index -lt $length; $index++) {
                $bytes[$index] = $byte
            }
        }
        [System.IO.File]::WriteAllBytes($target, $bytes)
    }
    else {
        throw "unknown error vector input: $input"
    }
    $errorSeedCount++
}

if ($errorSeedCount -ne 17) {
    throw "expected 17 error seeds, got $errorSeedCount"
}

Push-Location $repoRoot
try {
    cargo "+$toolchain" metadata --manifest-path fuzz/Cargo.toml --format-version 1 --locked | Out-Null
    if ($LASTEXITCODE -ne 0) {
        throw "fuzz Cargo.lock is stale"
    }

    cargo "+$toolchain" fuzz build wire_decode --fuzz-dir fuzz --codegen-units 16
    if ($LASTEXITCODE -ne 0) {
        throw "cargo fuzz build failed"
    }

    cargo "+$toolchain" fuzz run wire_decode $smokeCorpus fuzz/corpus/wire_decode --fuzz-dir fuzz --codegen-units 16 -- -runs=512 -max_len=1048576 -timeout=5
    if ($LASTEXITCODE -ne 0) {
        throw "cargo fuzz smoke run failed"
    }
}
finally {
    Pop-Location
    $resolvedCorpus = [System.IO.Path]::GetFullPath($smokeCorpus)
    if (-not $resolvedCorpus.StartsWith($tempRoot) -or -not (Split-Path -Leaf $resolvedCorpus).StartsWith("hub-fuzz-")) {
        throw "refusing to remove unexpected fuzz smoke corpus path"
    }
    [System.IO.Directory]::Delete($resolvedCorpus, $true)
}
