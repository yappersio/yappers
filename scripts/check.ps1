$ErrorActionPreference = "Stop"

Push-Location (Join-Path $PSScriptRoot "..")

try {
    $steps = @(
        @{ Name = "format"; Command = { cargo fmt --all -- --check } },
        @{ Name = "check"; Command = { cargo check --workspace --locked } },
        @{ Name = "clippy"; Command = { cargo clippy --workspace --all-targets --locked -- -D warnings } },
        @{ Name = "test"; Command = { cargo test --workspace --locked } },
        @{ Name = "docs"; Command = { & "$PSScriptRoot\docs-checks.ps1" } }
    )

    foreach ($step in $steps) {
        Write-Host "==> $($step.Name)"
        & $step.Command
        if ($LASTEXITCODE -ne 0) {
            exit $LASTEXITCODE
        }
    }
}
finally {
    Pop-Location
}
