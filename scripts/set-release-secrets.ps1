#requires -Version 5.1
<#
Sets the GitHub Actions secrets of the Release workflow from a folder of plain files, or lists
which of them GitHub already has and who has write access to the repository.

    powershell -File scripts\set-release-secrets.ps1 -From <folder>
    powershell -File scripts\set-release-secrets.ps1 -Check

These are repository secrets: everyone with write access can read them through a workflow of their
own. Who has that access is the owner's decision; -Check shows the accounts.

Files still holding their REPLACE_ME line are skipped. Values go to `gh` over stdin only: they are
never an argument, never printed and never written anywhere. Only secret names are printed, also
on failure: not what `gh` wrote (it was given the value) nor a file's name (Apple puts the key ID
in it). Every file is checked before the first secret is set.
#>
[CmdletBinding(DefaultParameterSetName = "Set")]
param(
    [Parameter(Mandatory = $true, ParameterSetName = "Set")]
    [string]$From,
    [Parameter(Mandatory = $true, ParameterSetName = "Check")]
    [switch]$Check
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
$repository = "executionreverted/the-web"
. (Join-Path $PSScriptRoot "release-secrets.ps1")

function Stop-WithReason([string]$Reason) {
    Write-Host $Reason
    exit 1
}

function Invoke-Gh([string]$Arguments, [byte[]]$InputBytes) {
    $start = New-Object System.Diagnostics.ProcessStartInfo
    $start.FileName = (Get-Command gh -CommandType Application | Select-Object -First 1).Source
    $start.Arguments = $Arguments
    $start.UseShellExecute = $false
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    # .NET Framework writes the console encoding's BOM to a child's stdin (code page 65001), which
    # would become part of the secret. An encoding without a preamble prevents it.
    $previous = [Console]::InputEncoding
    [Console]::InputEncoding = New-Object System.Text.UTF8Encoding($false)
    try { $process = [System.Diagnostics.Process]::Start($start) }
    finally { [Console]::InputEncoding = $previous }
    $process.StandardError.ReadToEndAsync() | Out-Null
    if ($InputBytes) { $process.StandardInput.BaseStream.Write($InputBytes, 0, $InputBytes.Length) }
    $process.StandardInput.Close()
    $output = $process.StandardOutput.ReadToEnd()
    $process.WaitForExit()
    return @{ ExitCode = $process.ExitCode; Output = $output }
}

if ($Check) {
    $list = Invoke-Gh "secret list -R $repository --json name"
    if ($list.ExitCode -ne 0) { Stop-WithReason "gh could not list the secrets (exit code $($list.ExitCode)); see: gh auth status" }
    $present = @($list.Output | ConvertFrom-Json | ForEach-Object { $_ } | ForEach-Object { $_.name })
    # For information: it never changes the result below.
    $access = Invoke-Gh "api repos/$repository/collaborators?per_page=100"
    if ($access.ExitCode -ne 0) { Write-Host "write access: gh could not list the accounts (exit code $($access.ExitCode))" }
    else {
        Write-Host "These accounts have write access and can read the secrets through a workflow:"
        foreach ($account in @($access.Output | ConvertFrom-Json | ForEach-Object { $_ } | Where-Object { $_.permissions.push })) {
            Write-Host "access   $($account.login) ($($account.role_name))"
        }
    }
    $missing = @($secrets | Where-Object { $present -notcontains $_.Name })
    foreach ($secret in $secrets) {
        $state = if ($present -contains $secret.Name) { "present" } else { "missing" }
        $note = if ($secret.ContainsKey("Group")) { "  (notarization: APPLE_API_* or APPLE_ID + APPLE_APP_PASSWORD)" } else { "" }
        Write-Host ("{0}  {1}{2}" -f $state, $secret.Name, $note)
    }
    $groups = @($missing | Where-Object { $_.ContainsKey("Group") } | ForEach-Object { $_.Group } | Select-Object -Unique)
    $required = @($missing | Where-Object { -not $_.ContainsKey("Group") })
    if ($required.Count -gt 0 -or $groups.Count -eq 2) {
        Write-Host "Not ready: a release needs the missing secrets."
        exit 1
    }
    Write-Host "Ready: every required secret is set."
    exit 0
}

$From = (Resolve-Path -LiteralPath $From).ProviderPath
$values = @{}
foreach ($secret in $secrets) {
    try {
        $bytes = Read-Secret $secret $From
        if ($null -ne $bytes -and $secret.ContainsKey("Binary")) {
            $bytes = [System.Text.Encoding]::ASCII.GetBytes([Convert]::ToBase64String($bytes))
        }
        $values[$secret.Name] = $bytes
    }
    catch {
        $reason = if ($reasons.Values -contains $_.Exception.Message) { $_.Exception.Message } else { "its file cannot be read" }
        Stop-WithReason "$($secret.Name): $reason. Nothing was set."
    }
}
foreach ($secret in $secrets) {
    if ($null -eq $values[$secret.Name]) {
        Write-Host "skipped  $($secret.Name)"
        continue
    }
    $result = Invoke-Gh "secret set $($secret.Name) -R $repository" $values[$secret.Name]
    if ($result.ExitCode -ne 0) {
        Stop-WithReason "$($secret.Name): gh could not set it (exit code $($result.ExitCode)); see: gh auth status"
    }
    Write-Host "set      $($secret.Name)"
}
