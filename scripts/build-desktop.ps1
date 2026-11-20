param(
    [ValidateSet("release", "debug")]
    [string]$Mode = "release",
    [switch]$WebOnly,
    [switch]$NoBundle,
    [switch]$ProvenanceManifest
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$desktopDir = Join-Path $repoRoot "apps\desktop"
$binary = Join-Path $repoRoot "target\$Mode\yappers.exe"
$provenanceFile = "$binary.provenance.json"

function Invoke-GitText {
    param([string[]]$Arguments)

    $output = & git.exe -C $repoRoot @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "git $($Arguments -join ' ') failed with exit code $LASTEXITCODE"
    }
    return ($output -join "`n").Trim()
}

function Get-CleanSourceSha {
    $status = Invoke-GitText @("status", "--porcelain=v1", "--untracked-files=all")
    if (-not [string]::IsNullOrWhiteSpace($status)) {
        throw "provenance build requires a fully clean worktree"
    }
    $sourceSha = (Invoke-GitText @("rev-parse", "HEAD")).ToLowerInvariant()
    if ($sourceSha -notmatch '^[0-9a-f]{40}$') {
        throw "git HEAD is not a lowercase 40-character SHA"
    }
    return $sourceSha
}

function Get-CanonicalCargoTargetDirectory {
    $metadataOutput = & cargo.exe metadata --locked --format-version 1 --no-deps --manifest-path (Join-Path $repoRoot "Cargo.toml")
    if ($LASTEXITCODE -ne 0) {
        throw "cargo metadata failed with exit code $LASTEXITCODE"
    }
    $metadata = ($metadataOutput -join "`n") | ConvertFrom-Json
    if ($null -eq $metadata -or [string]::IsNullOrWhiteSpace($metadata.target_directory)) {
        throw "cargo metadata omitted target_directory"
    }
    return [System.IO.Path]::GetFullPath([string]$metadata.target_directory)
}

function Remove-ExactProvenanceArtifact {
    param([string]$Path)

    if (Test-Path -LiteralPath $Path) {
        $item = Get-Item -LiteralPath $Path -Force
        if ($item.PSIsContainer) {
            throw "provenance artifact path unexpectedly names a directory"
        }
        Remove-Item -LiteralPath $Path -Force -ErrorAction Stop
    }
    if (Test-Path -LiteralPath $Path) {
        throw "stale provenance artifact could not be removed"
    }
}

if ($WebOnly -and $ProvenanceManifest) {
    throw "-ProvenanceManifest cannot be combined with -WebOnly"
}

$provenanceSourceSha = $null
$provenanceManifestComplete = $false
if ($ProvenanceManifest) {
    if (-not [string]::IsNullOrEmpty($env:CARGO_TARGET_DIR)) {
        throw "provenance build rejects CARGO_TARGET_DIR"
    }
    if (-not [string]::IsNullOrEmpty($env:CARGO_BUILD_TARGET)) {
        throw "provenance build rejects CARGO_BUILD_TARGET"
    }
    $expectedTargetDirectory = [System.IO.Path]::GetFullPath((Join-Path $repoRoot "target"))
    $cargoTargetDirectory = Get-CanonicalCargoTargetDirectory
    if (-not [string]::Equals(
        $cargoTargetDirectory,
        $expectedTargetDirectory,
        [System.StringComparison]::OrdinalIgnoreCase
    )) {
        throw "cargo metadata target_directory is not the repository target directory"
    }
    $provenanceSourceSha = Get-CleanSourceSha
    # Only a valid provenance build may retire the prior canonical artifacts.
    # From this point onward, failure must never leave an old sidecar or exe
    # looking like output from the current build.
    Remove-ExactProvenanceArtifact $provenanceFile
    Remove-ExactProvenanceArtifact $binary
}

# Repo rule: cap compile/link work at two jobs unless the caller already set a value.
if ([string]::IsNullOrWhiteSpace($env:CARGO_BUILD_JOBS)) {
    $env:CARGO_BUILD_JOBS = "2"
}

Push-Location $desktopDir

try {
    if (-not (Test-Path (Join-Path $desktopDir "node_modules"))) {
        Write-Host "==> npm ci"
        & npm.cmd ci
        if ($LASTEXITCODE -ne 0) {
            exit $LASTEXITCODE
        }
    }

    if ($WebOnly) {
        Write-Host "==> build:web"
        & npm.cmd run build:web
        if ($LASTEXITCODE -ne 0) {
            exit $LASTEXITCODE
        }
        Write-Output "frontend bundle: $(Join-Path $desktopDir 'dist')"
        exit 0
    }

    $arguments = @("run", "build", "--")
    if ($Mode -eq "debug") {
        $arguments += "--debug"
    }
    if ($NoBundle) {
        $arguments += "--no-bundle"
    }

    Write-Host "==> tauri build ($Mode, CARGO_BUILD_JOBS=$env:CARGO_BUILD_JOBS)"
    & npm.cmd @arguments
    if ($LASTEXITCODE -ne 0) {
        exit $LASTEXITCODE
    }

    if (-not (Test-Path -LiteralPath $binary -PathType Leaf)) {
        throw "desktop binary is missing after the build: $binary"
    }
    $binaryText = [System.Text.Encoding]::ASCII.GetString([System.IO.File]::ReadAllBytes($binary))
    if ($binaryText.Contains("YAPPERS_UPDATER_GATE_FIXTURE_V1")) {
        throw "refusing a release artifact that contains the updater gate fixture marker: $binary"
    }

    Write-Output "binary: $binary"
    if ($ProvenanceManifest) {
        $postBuildSourceSha = Get-CleanSourceSha
        if ($postBuildSourceSha -ne $provenanceSourceSha) {
            throw "git HEAD changed while the provenance build was running"
        }
        if (-not (Test-Path -LiteralPath $binary -PathType Leaf)) {
            throw "desktop binary is missing after the provenance build"
        }
        $binaryItem = Get-Item -LiteralPath $binary -Force
        # Cargo publishes the canonical executable as a regular hard link to
        # its hashed deps artifact on Windows. Hard links are expected here;
        # only directories and path-redirection reparse points are rejected.
        if ($binaryItem.PSIsContainer -or
            (($binaryItem.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0)) {
            throw "desktop binary is not a regular non-reparse file"
        }
        # The canonical path was absent before the successful canonical-target
        # build. Its presence is the recreation proof; hard-link timestamps
        # belong to the shared deps artifact and cannot prove link freshness.
        $binarySha256 = (Get-FileHash -LiteralPath $binary -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($binarySha256 -notmatch '^[0-9a-f]{64}$') {
            throw "desktop binary SHA-256 is invalid"
        }
        $manifest = [ordered]@{
            schemaVersion = 1
            sourceSha = $provenanceSourceSha
            profile = $Mode
            binarySha256 = $binarySha256
            clean = $true
        }
        $manifestJson = $manifest | ConvertTo-Json -Compress
        $temporaryManifest = "$provenanceFile.tmp-$PID-$([guid]::NewGuid().ToString('N'))"
        try {
            $utf8WithoutBom = New-Object System.Text.UTF8Encoding($false)
            [System.IO.File]::WriteAllText(
                $temporaryManifest,
                $manifestJson + [Environment]::NewLine,
                $utf8WithoutBom
            )
            [System.IO.File]::Move($temporaryManifest, $provenanceFile)
        }
        finally {
            Remove-Item -LiteralPath $temporaryManifest -Force -ErrorAction SilentlyContinue
        }
    }
    if (-not $NoBundle) {
        Get-ChildItem (Join-Path $repoRoot "target\$Mode\bundle\nsis") -Filter *.exe | ForEach-Object {
            Write-Output "installer: $($_.FullName)"
        }
    }
    if ($ProvenanceManifest) {
        $provenanceManifestComplete = $true
        Write-Output "provenance: $provenanceFile"
    }
}
finally {
    Pop-Location
    if ($ProvenanceManifest -and -not $provenanceManifestComplete) {
        Remove-ExactProvenanceArtifact $provenanceFile
    }
}
