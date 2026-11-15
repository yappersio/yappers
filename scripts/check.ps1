param(
    [ValidateSet("workspace", "product", "swarm", "scale-lab")]
    [string]$Selection = "workspace",
    [switch]$Plan
)

$ErrorActionPreference = "Stop"

# Harness builds (the workspace check and `swarm`) compile yappers-swarm's
# swarm-hooks into hub-desktop; the desktop build guard requires this marker.
$env:HUB_SWARM_HOOKS_BUILD = "1"

Push-Location (Join-Path $PSScriptRoot "..")

try {
    $selectionArgs = switch ($Selection) {
        "workspace" { @("--workspace") }
        "product" { @("-p", "hub-desktop") }
        "swarm" { @("-p", "yappers-swarm") }
        "scale-lab" { @("-p", "hub-scale-lab") }
    }
    $steps = @(
        @{ Name = "format"; Executable = "cargo"; Arguments = @("fmt", "--all", "--", "--check") },
        @{ Name = "check"; Executable = "cargo"; Arguments = @("check") + $selectionArgs + @("--locked") },
        @{ Name = "clippy"; Executable = "cargo"; Arguments = @("clippy") + $selectionArgs + @("--all-targets", "--locked", "--", "-D", "warnings") },
        @{ Name = "test"; Executable = "cargo"; Arguments = @("test") + $selectionArgs + @("--locked") },
        @{ Name = "docs"; Executable = "$PSScriptRoot\docs-checks.ps1"; Arguments = @() }
    )

    foreach ($step in $steps) {
        Write-Host "==> $($step.Name)"
        $stepArgs = $step.Arguments
        if ($Plan) {
            Write-Output ((@($step.Executable) + $stepArgs) -join " ")
            continue
        }
        & $step.Executable @stepArgs
        if ($LASTEXITCODE -ne 0) {
            exit $LASTEXITCODE
        }
    }
}
finally {
    Pop-Location
}
