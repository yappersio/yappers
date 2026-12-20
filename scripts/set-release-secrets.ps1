#requires -Version 5.1
<#
Puts the secrets of the Release workflow, from a folder of plain files, into the GitHub environment
`release`, or checks that environment. The owner of the repository runs it.

    powershell -File scripts\set-release-secrets.ps1 -From <folder>
    powershell -File scripts\set-release-secrets.ps1 -Check

Everyone with write access can read a repository secret through a workflow of their own. A job gets
the secrets of this environment only from `master` and only after the owner approved it. So -From
first creates or corrects the environment, reads it back, and sets no secret unless both rules are
there; it never falls back to repository secrets. It ends by deleting the old repository secret
RELEASES_TOKEN. -Check shows the rules and the names of the secrets, never a value.

Files still holding their REPLACE_ME line are skipped. Values go to `gh` over stdin only: they are
never an argument, never printed and never written anywhere. Only secret names are printed, also
on failure: not what `gh` wrote (it was given the value) nor a file's name (Apple puts the key ID
in it). Every file is checked before anything is changed.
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
$environment = "release"
$branch = "master"
$latin1 = [System.Text.Encoding]::GetEncoding(28591)

# Text: NAME.txt, one line, sent trimmed. KeyFile: one line of text in a named file. Binary: the
# one file with that extension, whatever its name, sent as base64. Looks: a cheap test that the
# right kind of file was dropped in.
$isDer = { param($bytes) $bytes[0] -eq 0x30 }
$secrets = @(
    @{ Name = "APPLE_CERTIFICATE"; Binary = "*.p12"; Looks = $isDer }
    @{ Name = "APPLE_CERTIFICATE_PASSWORD" }
    @{ Name = "APPLE_PROVISIONING_PROFILE"; Binary = "*.provisionprofile"
        Looks = { param($bytes) $latin1.GetString($bytes).Contains("P2U76XY7TY.io.yappers.app.beta") } }
    @{ Name = "APPLE_API_KEY_P8"; Binary = "*.p8"; Group = "key"
        Looks = { param($bytes) $latin1.GetString($bytes).TrimStart().StartsWith("-----BEGIN PRIVATE KEY-----") } }
    @{ Name = "APPLE_API_KEY_ID"; Group = "key" }
    @{ Name = "APPLE_API_ISSUER"; Group = "key" }
    @{ Name = "APPLE_ID"; Group = "login" }
    @{ Name = "APPLE_APP_PASSWORD"; Group = "login" }
    @{ Name = "TAURI_SIGNING_PRIVATE_KEY"; KeyFile = @("TAURI_SIGNING_PRIVATE_KEY.key", "updater.key") }
    @{ Name = "TAURI_SIGNING_PRIVATE_KEY_PASSWORD" }
    @{ Name = "ANDROID_KEYSTORE"; Binary = "*.jks"
        Looks = { param($bytes) (& $isDer $bytes) -or ($bytes[0] -eq 0xFE -and $bytes[1] -eq 0xED) } }
    @{ Name = "ANDROID_KEYSTORE_PASSWORD" }
    @{ Name = "ANDROID_KEY_ALIAS" }
    @{ Name = "ANDROID_KEY_PASSWORD" }
    @{ Name = "GOOGLE_SERVICES_JSON"; Binary = "*.json"
        Looks = { param($bytes) $latin1.GetString($bytes).Contains('"io.yappers.app"') } }
    @{ Name = "RELEASES_TOKEN" }
)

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

function Get-Field($Object, [string]$Name) {
    if ($null -eq $Object -or $null -eq $Object.PSObject.Properties[$Name]) { return $null }
    return $Object.$Name
}

# One REST call; Status is the HTTP status of a refused one. No secret goes through here.
function Invoke-GhApi([string]$Path, [string]$Method = "GET", $Body = $null) {
    $bytes = $null
    if ($null -ne $Body) { $bytes = [System.Text.Encoding]::UTF8.GetBytes((ConvertTo-Json $Body -Depth 5 -Compress)) }
    $result = Invoke-Gh "api --method $Method $Path$(if ($bytes) { ' --input -' })" $bytes
    $json = try { $result.Output | ConvertFrom-Json } catch { $null }
    $status = if ($result.ExitCode -eq 0) { "" } else { [string](Get-Field $json "status") }
    return @{ Ok = ($result.ExitCode -eq 0); Status = $(if ($status) { "HTTP $status" } else { "no answer" }); Json = $json }
}

# The secrets' names in the environment, or in the repository.
function Get-SecretNames([switch]$InRepository) {
    $list = Invoke-Gh "secret list $(if (-not $InRepository) { "--env $environment " })-R $repository --json name"
    if ($list.ExitCode -ne 0) { Stop-WithReason "gh could not list the secrets (exit code $($list.ExitCode)); see: gh auth status" }
    return @($list.Output | ConvertFrom-Json | ForEach-Object { $_ } | ForEach-Object { $_.name })
}

$environmentPath = "repos/$repository/environments/$environment"
$policyPath = "$environmentPath/deployment-branch-policies"

# What protects the environment now. Problems is empty when only the owner can approve a job and
# only $branch may use it.
function Get-Protection([long]$OwnerId) {
    $found = Invoke-GhApi $environmentPath
    if (-not $found.Ok) { return @{ Exists = $false; Status = $found.Status; Reviewers = @(); Branches = @(); Problems = @("there is no environment named $environment ($($found.Status))") } }
    $rules = @((Get-Field $found.Json "protection_rules") | Where-Object { $null -ne $_ -and $_.type -eq "required_reviewers" })
    $reviewers = @($rules | ForEach-Object { $_.reviewers } | Where-Object { $null -ne $_ } | ForEach-Object { $_.reviewer })
    $branches = @()
    $policy = Get-Field $found.Json "deployment_branch_policy"
    if ((Get-Field $policy "custom_branch_policies") -eq $true) {
        $list = Invoke-GhApi "${policyPath}?per_page=100"
        $branches = @((Get-Field $list.Json "branch_policies") | Where-Object { $null -ne $_ })
    }
    $problems = @()
    $noReviewer = $reviewers.Count -ne 1 -or $reviewers[0].id -ne $OwnerId
    if ($noReviewer) { $problems += "the owner is not its only reviewer" }
    elseif (@($rules | Where-Object { (Get-Field $_ "prevent_self_review") -eq $true }).Count -gt 0) { $problems += "the owner may not approve a run they started" }
    if ($branches.Count -ne 1 -or -not (Test-ReleaseBranch $branches[0])) { $problems += "more than $branch may use it, or nothing" }
    return @{ Exists = $true; Reviewers = $reviewers; Branches = $branches; Problems = $problems; NoReviewer = $noReviewer }
}

function Test-ReleaseBranch($Policy) {
    return $Policy.name -ceq $branch -and (Get-Field $Policy "type") -ne "tag"
}

# Creates or corrects the environment, or stops: before the first secret, and without leaving an
# environment behind that this run made.
function Set-Protection {
    $user = Invoke-GhApi "user"
    $repo = Invoke-GhApi "repos/$repository"
    if (-not $user.Ok -or -not $repo.Ok) { Stop-WithReason "gh cannot read your account or $repository; nothing was changed. See: gh auth status" }
    $owner = $repo.Json.owner
    if ($user.Json.id -ne $owner.id) { Stop-WithReason "Run this as $($owner.login), the owner of the repository; nothing was changed" }
    if ($repo.Json.private -and (Get-Field (Get-Field $user.Json "plan") "name") -eq "free") {
        Stop-WithReason "Environments need GitHub Pro for a private repo; nothing was changed"
    }
    $before = Get-Protection $owner.id
    if (-not $before.Exists -and $before.Status -ne "HTTP 404") { Stop-WithReason "GitHub did not show the environment ($($before.Status)); nothing was changed" }

    $stop = {
        param([string]$Reason)
        $left = "no secret was set"
        if (-not $before.Exists) {
            Invoke-GhApi $environmentPath "DELETE" | Out-Null
            if ((Invoke-GhApi $environmentPath).Status -eq "HTTP 404") { $left = "nothing was changed" }
        }
        Stop-WithReason "$Reason; $left"
    }
    $noReviewers = "Required reviewers in a private repo need GitHub Enterprise, GitHub Pro is not enough"
    $result = Invoke-GhApi $environmentPath "PUT" @{
        wait_timer = 0
        prevent_self_review = $false
        reviewers = @(@{ type = "User"; id = $user.Json.id })
        deployment_branch_policy = @{ protected_branches = $false; custom_branch_policies = $true }
    }
    if ($result.Status -eq "HTTP 422" -and $repo.Json.private) { & $stop $noReviewers }
    if (-not $result.Ok) { & $stop "GitHub refused the environment ($($result.Status))" }

    $now = Get-Protection $owner.id
    # A rule the plan lacks may also be dropped without an error.
    if ($now.NoReviewer -and $repo.Json.private) { & $stop $noReviewers }
    foreach ($policy in $now.Branches) {
        if (-not (Test-ReleaseBranch $policy)) { Invoke-GhApi "$policyPath/$($policy.id)" "DELETE" | Out-Null }
    }
    if (@($now.Branches | Where-Object { Test-ReleaseBranch $_ }).Count -eq 0) {
        $result = Invoke-GhApi $policyPath "POST" @{ name = $branch; type = "branch" }
        if (-not $result.Ok) { & $stop "GitHub refused to allow only $branch ($($result.Status))" }
    }
    $now = Get-Protection $owner.id
    if ($now.Problems.Count -gt 0) { & $stop "The environment is not protected: $($now.Problems -join '; ')" }
    Write-Host "environment $environment is ready: reviewer $($owner.login), branch $branch"
}

$reasons = @{
    Duplicate = "more than one file for it; keep one"
    WrongKind = "its file is not the expected kind"
    Empty = "its file is empty"
    Lines = "its file must hold one line"
    Encoding = "save its file as UTF-8"
}

function Test-Placeholder([string]$Path) {
    return ([System.IO.File]::ReadAllText($Path)).TrimStart().StartsWith("REPLACE_ME")
}

# The bytes to send for one secret, or $null when its file is missing or still a placeholder.
# Throws one of the fixed reasons below; the caller adds the secret's name.
function Read-Secret($Secret) {
    $name = $Secret.Name
    $patterns = if ($Secret.ContainsKey("Binary")) { @($Secret.Binary) }
        elseif ($Secret.ContainsKey("KeyFile")) { $Secret.KeyFile }
        else { @("$name.txt") }
    $files = @($patterns | ForEach-Object { Get-ChildItem -LiteralPath $From -File -Filter $_ } |
        Where-Object { -not (Test-Placeholder $_.FullName) })
    if ($files.Count -eq 0) { return $null }
    if ($files.Count -gt 1) { throw $reasons.Duplicate }
    $file = $files[0]
    if ($Secret.ContainsKey("Binary")) {
        $bytes = [System.IO.File]::ReadAllBytes($file.FullName)
        if ($bytes.Length -lt 64 -or -not (& $Secret.Looks $bytes)) {
            throw $reasons.WrongKind
        }
        return [System.Text.Encoding]::ASCII.GetBytes([Convert]::ToBase64String($bytes))
    }
    $text = [System.IO.File]::ReadAllText($file.FullName).Trim()
    if ($text.Length -eq 0) { throw $reasons.Empty }
    if ($text -match "[\r\n]") { throw $reasons.Lines }
    if ($text.Contains([string][char]0xFFFD)) { throw $reasons.Encoding }
    if ($Secret.ContainsKey("KeyFile")) {
        $decoded = try { $latin1.GetString([Convert]::FromBase64String($text)) } catch { "" }
        if (-not $decoded.StartsWith("untrusted comment:") -or -not $decoded.Contains("secret key")) {
            throw $reasons.WrongKind
        }
    }
    return [System.Text.Encoding]::UTF8.GetBytes($text)
}

if ($Check) {
    $repo = Invoke-GhApi "repos/$repository"
    if (-not $repo.Ok) { Stop-WithReason "gh cannot read $repository ($($repo.Status)); see: gh auth status" }
    $protection = Get-Protection $repo.Json.owner.id
    Write-Host "environment $environment"
    foreach ($reviewer in $protection.Reviewers) { Write-Host "reviewer  $(Get-Field $reviewer 'login')" }
    foreach ($policy in $protection.Branches) { Write-Host "$(([string](Get-Field $policy 'type')).PadRight(6))    $($policy.name)" }
    $present = @(if ($protection.Exists) { Get-SecretNames })
    $names = @($secrets | ForEach-Object { $_.Name })
    $exposed = @(Get-SecretNames -InRepository | Where-Object { $names -contains $_ })
    $missing = @($secrets | Where-Object { $present -notcontains $_.Name })
    foreach ($secret in $secrets) {
        $state = if ($present -contains $secret.Name) { "present" } else { "missing" }
        $note = if ($secret.ContainsKey("Group")) { "  (notarization: APPLE_API_* or APPLE_ID + APPLE_APP_PASSWORD)" } else { "" }
        Write-Host ("{0}  {1}{2}" -f $state, $secret.Name, $note)
    }
    $groups = @($missing | Where-Object { $_.ContainsKey("Group") } | ForEach-Object { $_.Group } | Select-Object -Unique)
    $required = @($missing | Where-Object { -not $_.ContainsKey("Group") })
    $problems = @($protection.Problems)
    foreach ($name in $exposed) { $problems += "$name is also a repository secret, which every collaborator can read; delete it there" }
    if ($required.Count -gt 0 -or $groups.Count -eq 2) { $problems += "a release needs the missing secrets" }
    if ($problems.Count -gt 0) {
        foreach ($problem in $problems) { Write-Host "Not ready: $problem." }
        exit 1
    }
    Write-Host "Ready: the environment is protected and every required secret is in it."
    exit 0
}

$From = (Resolve-Path -LiteralPath $From).ProviderPath
$values = @{}
foreach ($secret in $secrets) {
    try { $values[$secret.Name] = Read-Secret $secret }
    catch {
        $reason = if ($reasons.Values -contains $_.Exception.Message) { $_.Exception.Message } else { "its file cannot be read" }
        Stop-WithReason "$($secret.Name): $reason. Nothing was changed."
    }
}
Set-Protection
foreach ($secret in $secrets) {
    if ($null -eq $values[$secret.Name]) {
        Write-Host "skipped  $($secret.Name)"
        continue
    }
    $result = Invoke-Gh "secret set $($secret.Name) --env $environment -R $repository" $values[$secret.Name]
    if ($result.ExitCode -ne 0) {
        Stop-WithReason "$($secret.Name): gh could not set it (exit code $($result.ExitCode)); see: gh auth status"
    }
    Write-Host "set      $($secret.Name)"
}
# Set before 2026-12-20, when this script used repository secrets.
if ((Get-SecretNames -InRepository) -contains "RELEASES_TOKEN") {
    $result = Invoke-Gh "secret delete RELEASES_TOKEN -R $repository"
    if ($result.ExitCode -ne 0) { Stop-WithReason "The old repository secret RELEASES_TOKEN could not be deleted (exit code $($result.ExitCode)); delete it by hand" }
    Write-Host "deleted  RELEASES_TOKEN from the repository secrets"
}
