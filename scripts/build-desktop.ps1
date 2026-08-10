param(
    [ValidateSet("release", "debug")]
    [string]$Mode = "release",
    [switch]$WebOnly,
    [switch]$NoBundle
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$desktopDir = Join-Path $repoRoot "apps\desktop"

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

    $binary = Join-Path $repoRoot "target\$Mode\hub-desktop.exe"
    Write-Output "binary: $binary"
    if (-not $NoBundle) {
        Get-ChildItem (Join-Path $repoRoot "target\$Mode\bundle\nsis") -Filter *.exe | ForEach-Object {
            Write-Output "installer: $($_.FullName)"
        }
    }
}
finally {
    Pop-Location
}
