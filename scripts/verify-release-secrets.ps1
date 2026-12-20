#requires -Version 5.1
<#
Proves that the filled files of the release secrets are the right ones, by using each of them, and
changes nothing. The owner runs it before set-release-secrets.ps1:

    powershell -File scripts\verify-release-secrets.ps1 -From <folder>

One line per check: OK, FAIL or SKIPPED, and why. It exits with 0 only when nothing failed. Values
are never printed and never an argument of another program: those get them through their own
environment or a file. Files are written to one temporary folder only, which is deleted at the end.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$From,
    # The checkout whose configuration holds the public half of each value; this one by default.
    [string]$Repository,
    # Asks a web address: { param($Url, $Headers) @{ Status; Body; Headers } }. For the tests.
    [scriptblock]$Request
)

# The operators below are the case-sensitive ones on purpose: the others follow the language of
# Windows, and in Turkish "I" is not in [A-Z].
Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
. (Join-Path $PSScriptRoot "release-secrets.ps1")
Add-Type -AssemblyName System.Security
if (-not $Repository) { $Repository = Split-Path -Parent $PSScriptRoot }
if (-not $Request) { $Request = { param($Url, $Headers) Invoke-WebGet $Url $Headers } }
if (-not (Test-Path -LiteralPath $From -PathType Container)) { Write-Host "FAIL     the folder does not exist"; exit 1 }
$From = (Resolve-Path -LiteralPath $From).ProviderPath
$tauri = Join-Path $Repository "apps\desktop\src-tauri"
$team = "P2U76XY7TY"
$temporary = Join-Path ([System.IO.Path]::GetTempPath()) ("verify-release-secrets-" + [guid]::NewGuid().ToString("N"))

$failed = 0
$passed = @{}
$values = @{}
$refused = @{}
$verdict = $null

function Write-Result([string]$State, [string]$What, [string]$Reason) {
    if ($State -eq "FAIL") { $script:failed++ }
    $script:passed[$What] = $State -eq "OK"
    Write-Host ("{0} {1}: {2}" -f $State.PadRight(8), $What, $Reason)
}

# End a check. Anything else that is thrown in one is reported by its type only, because a message
# can repeat what it was given.
function Stop-Check([string]$State, [string]$Reason) {
    $script:verdict = @{ State = $State; Reason = $Reason }
    throw "the check ended"
}
function Deny([string]$Reason) { Stop-Check "FAIL" $Reason }
function Skip([string]$Reason) { Stop-Check "SKIPPED" $Reason }

# Runs $Check when every value it needs is there; its last output is the reason of an OK.
function Test-Value([string]$What, [string[]]$Names, [scriptblock]$Check) {
    $bad = @($Names | Where-Object { $refused.ContainsKey($_) })
    if ($bad.Count -gt 0) { Write-Result "FAIL" $What "$($bad[0]): $($refused[$bad[0]])"; return }
    $missing = @($Names | Where-Object { -not (Test-Filled $_) })
    if ($missing.Count -gt 0) { Write-Result "FAIL" $What "not filled: $($missing -join ', ')"; return }
    $script:verdict = $null
    try { $reason = & $Check | Select-Object -Last 1; Write-Result "OK" $What $reason }
    catch {
        if ($null -ne $verdict) { Write-Result $verdict.State $What $verdict.Reason; return }
        $cause = $_.Exception
        while ($null -ne $cause.InnerException) { $cause = $cause.InnerException }
        Write-Result "FAIL" $What "unexpected $($cause.GetType().Name)"
    }
}
function Test-Filled([string]$Name) { return $null -ne $values[$Name] }
function Get-Text([string]$Name) { return [System.Text.Encoding]::UTF8.GetString($values[$Name]) }

function Get-Field($Object, [string]$Name) {
    if ($null -eq $Object -or $null -eq $Object.PSObject.Properties[$Name]) { return $null }
    return $Object.$Name
}
function Format-Date([DateTime]$Date) { return $Date.ToString("yyyy-MM-dd", [cultureinfo]::InvariantCulture) }
function Read-Json([string]$Path) { return [System.IO.File]::ReadAllText($Path) | ConvertFrom-Json }

# Runs a program without a window or input. $Variables exist in its environment alone.
function Invoke-Tool([string]$Program, [string]$Arguments, [hashtable]$Variables = @{}) {
    $start = New-Object System.Diagnostics.ProcessStartInfo($Program, $Arguments)
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardInput = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    foreach ($name in @($start.EnvironmentVariables.Keys | Where-Object { $_.StartsWith("TAURI_", "OrdinalIgnoreCase") })) { $start.EnvironmentVariables.Remove($name) }
    foreach ($name in $Variables.Keys) { $start.EnvironmentVariables[$name] = $Variables[$name] }
    $process = [System.Diagnostics.Process]::Start($start)
    $process.StandardInput.Close()
    $output = $process.StandardOutput.ReadToEndAsync()
    $process.StandardError.ReadToEndAsync() | Out-Null
    if (-not $process.WaitForExit(60000)) { $process.Kill(); return @{ Ok = $false; Output = "" } }
    return @{ Ok = ($process.ExitCode -eq 0); Output = $output.Result }
}
function Find-Program([string[]]$Candidates, [string]$Name) {
    $found = @($Candidates | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) })
    if ($found.Count -gt 0) { return $found[0] }
    $command = Get-Command $Name -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($null -ne $command) { return $command.Source }
}

# --- Apple

$apple = @{ Certificate = $null }

function Test-Certificate {
    $all = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2Collection
    # EphemeralKeySet: the private key stays in memory instead of a key file in the user's profile.
    try { $all.Import([byte[]]$values["APPLE_CERTIFICATE"], (Get-Text "APPLE_CERTIFICATE_PASSWORD"), "EphemeralKeySet") }
    catch { Deny "the .p12 does not open with this password" }
    $keys = @($all | Where-Object { $_.HasPrivateKey })
    if ($keys.Count -eq 0) { Deny "the .p12 holds no private key; export the certificate together with its key" }
    $keys = @($keys | Where-Object { $_.GetNameInfo("SimpleName", $false).StartsWith("Developer ID Application: ", "Ordinal") })
    if ($keys.Count -eq 0) { Deny "it is not a Developer ID Application certificate" }
    $keys = @($keys | Where-Object { $_.Subject -cmatch "(^|, )OU=$team(,|$)" })
    if ($keys.Count -eq 0) { Deny "it does not belong to team $team" }
    $certificate = $keys[0]
    $expires = $certificate.NotAfter.ToUniversalTime()
    if ($expires -lt [DateTime]::UtcNow) { Deny "it expired on $(Format-Date $expires)" }
    $sample = [guid]::NewGuid().ToByteArray()
    $padding = [System.Security.Cryptography.RSASignaturePadding]::Pkcs1
    $extensions = [System.Security.Cryptography.X509Certificates.RSACertificateExtensions]
    $signature = $extensions::GetRSAPrivateKey($certificate).SignData($sample, "SHA256", $padding)
    if (-not $extensions::GetRSAPublicKey($certificate).VerifyData($sample, $signature, "SHA256", $padding)) { Deny "its private key does not belong to it" }
    $apple.Certificate = $certificate
    "opens, Developer ID Application, team $team, expires $(Format-Date $expires)"
}

# The element after <key>$Key</key> in a property list's <dict>.
function Get-PlistValue($Dict, [string]$Key) {
    if ($null -eq $Dict) { return $null }
    $name = $Dict.SelectSingleNode("key[. = '$Key']")
    if ($null -eq $name) { return $null }
    return $name.SelectSingleNode("following-sibling::*[1]")
}

function Test-Profile {
    $plist = New-Object System.Xml.XmlDocument
    try {
        $cms = New-Object System.Security.Cryptography.Pkcs.SignedCms
        $cms.Decode([byte[]]$values["APPLE_PROVISIONING_PROFILE"])
        $settings = New-Object System.Xml.XmlReaderSettings
        $settings.DtdProcessing = "Ignore"
        $settings.XmlResolver = $null
        $stream = New-Object System.IO.MemoryStream(, $cms.ContentInfo.Content)
        $plist.Load([System.Xml.XmlReader]::Create($stream, $settings))
    }
    catch { Deny "it is not a signed provisioning profile" }
    $root = $plist.SelectSingleNode("/plist/dict")
    if (@((Get-PlistValue $root "TeamIdentifier") | ForEach-Object { $_.SelectNodes("string") } | ForEach-Object { $_.InnerText }) -notcontains $team) { Deny "it does not belong to team $team" }
    # The configuration the release builds the Mac app with.
    $bundle = "$team.$((Read-Json (Join-Path $tauri 'tauri.macos-beta.conf.json')).identifier)"
    $application = Get-PlistValue (Get-PlistValue $root "Entitlements") "com.apple.application-identifier"
    if ($null -eq $application -or $application.InnerText -cne $bundle) { Deny "it is not for $bundle" }
    $expires = [DateTime]::Parse((Get-PlistValue $root "ExpirationDate").InnerText, [cultureinfo]::InvariantCulture, "AdjustToUniversal")
    if ($expires -lt [DateTime]::UtcNow) { Deny "it expired on $(Format-Date $expires)" }
    if ($null -eq $apple.Certificate) { Deny "not compared with the certificate, which failed above" }
    $listed = @((Get-PlistValue $root "DeveloperCertificates").SelectNodes("data") | ForEach-Object {
        (New-Object System.Security.Cryptography.X509Certificates.X509Certificate2(, [Convert]::FromBase64String($_.InnerText))).Thumbprint })
    if ($listed -notcontains $apple.Certificate.Thumbprint) { Deny "it does not list the certificate of the .p12" }
    "for $bundle, lists the certificate, expires $(Format-Date $expires)"
}

function ConvertTo-Base64Url([byte[]]$Bytes) { return [Convert]::ToBase64String($Bytes).TrimEnd("=").Replace("+", "-").Replace("/", "_") }

function Test-AppStoreConnectKey {
    # .NET Framework has no ImportPkcs8PrivateKey; CngKey reads the same bytes and keeps them in memory.
    $key = $null
    try {
        $der = [Convert]::FromBase64String(((Get-Text "APPLE_API_KEY_P8") -creplace "-----[A-Z ]+-----", "" -creplace "\s", ""))
        $key = [System.Security.Cryptography.CngKey]::Import($der, [System.Security.Cryptography.CngKeyBlobFormat]::Pkcs8PrivateBlob)
    }
    catch { Deny "the .p8 holds no readable private key" }
    if ($key.AlgorithmGroup.AlgorithmGroup -cnotlike "EC*" -or $key.KeySize -ne 256) { Deny "the .p8 is not an App Store Connect key" }
    $signer = New-Object System.Security.Cryptography.ECDsaCng($key)
    $signer.HashAlgorithm = [System.Security.Cryptography.CngAlgorithm]::Sha256
    $now = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    $utf8 = [System.Text.Encoding]::UTF8
    $parts = @(
        [ordered]@{ alg = "ES256"; kid = (Get-Text "APPLE_API_KEY_ID"); typ = "JWT" }
        [ordered]@{ iss = (Get-Text "APPLE_API_ISSUER"); iat = $now; exp = $now + 600; aud = "appstoreconnect-v1" }
    ) | ForEach-Object { ConvertTo-Base64Url $utf8.GetBytes((ConvertTo-Json $_ -Compress)) }
    $body = $parts -join "."
    $token = "$body.$(ConvertTo-Base64Url $signer.SignData($utf8.GetBytes($body)))"
    $answer = & $Request "https://api.appstoreconnect.apple.com/v1/apps?limit=1" @{ Authorization = "Bearer $token" }
    switch ($answer.Status) {
        200 { return "App Store Connect accepts it" }
        401 { Deny "App Store Connect refuses it (401): key, key ID and issuer do not belong together, or the key is revoked" }
        403 { Deny "App Store Connect knows it but refuses it (403): its role, or an agreement waiting to be signed" }
        0 { Deny "not proven: App Store Connect did not answer" }
        default { Deny "not proven: App Store Connect answered $($answer.Status)" }
    }
}

# --- Updater

function Test-UpdaterKey {
    $node = Find-Program @() "node"
    if (-not $node) { Skip "Node.js is not installed" }
    $cli = "apps\desktop\node_modules\@tauri-apps\cli\tauri.js"
    $checkouts = @($Repository)
    # A worktree has no node_modules of its own; the main checkout may.
    $git = Find-Program @() "git"
    if ($git) {
        $common = Invoke-Tool $git "-C `"$Repository`" rev-parse --path-format=absolute --git-common-dir"
        if ($common.Ok) { $checkouts += Split-Path -Parent $common.Output.Trim() }
    }
    $installed = @($checkouts | ForEach-Object { Join-Path $_ $cli } | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf })
    if ($installed.Count -eq 0) { Skip "the tauri CLI is not installed here (npm ci in apps\desktop)" }
    $since = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    $sample = Join-Path $temporary "updater-sample.bin"
    [System.IO.File]::WriteAllBytes($sample, [guid]::NewGuid().ToByteArray())
    $signed = Invoke-Tool $node "`"$($installed[0])`" signer sign `"$sample`"" @{
        TAURI_SIGNING_PRIVATE_KEY = (Get-Text "TAURI_SIGNING_PRIVATE_KEY")
        TAURI_SIGNING_PRIVATE_KEY_PASSWORD = (Get-Text "TAURI_SIGNING_PRIVATE_KEY_PASSWORD")
        CI = "true"
    }
    if (-not $signed.Ok -or -not (Test-Path -LiteralPath "$sample.sig")) { Deny "the key does not open with this password" }
    $check = Join-Path $PSScriptRoot "verify-updater-signature.mjs"
    if (-not (Invoke-Tool $node "`"$check`" `"$(Join-Path $tauri 'tauri.conf.json')`" `"$sample`" $since").Ok) {
        Deny "it is not the key of the public key in tauri.conf.json; installed apps would refuse every update"
    }
    "signs, and the updater public key of the installed apps accepts it"
}

# --- Android

function Test-Keystore {
    $keytool = Find-Program @(
        $(if ($env:JAVA_HOME) { Join-Path $env:JAVA_HOME "bin\keytool.exe" })
        $(if ($env:ProgramFiles) { Join-Path $env:ProgramFiles "Android\Android Studio\jbr\bin\keytool.exe" })
    ) "keytool"
    if (-not $keytool) { Skip "keytool not found; it comes with Android Studio or a JDK" }
    $store = (Find-SecretFile ($secrets | Where-Object { $_.Name -eq "ANDROID_KEYSTORE" }) $From).FullName
    $alias = Get-Text "ANDROID_KEY_ALIAS"
    $variables = @{
        RELEASE_STORE = (Get-Text "ANDROID_KEYSTORE_PASSWORD"); RELEASE_KEY = (Get-Text "ANDROID_KEY_PASSWORD")
        RELEASE_COPY = [guid]::NewGuid().ToString("N")
    }
    # English output, and no performance file of Java's own in the temporary folder.
    $java = "-J-Duser.language=en -J-XX:-UsePerfData"
    # Every entry, because -alias would put the alias on the command line.
    $list = Invoke-Tool $keytool "$java -list -rfc -keystore `"$store`" -storepass:env RELEASE_STORE" $variables
    if (-not $list.Ok) { Deny "the keystore does not open with this password" }
    $entry = @([regex]::Split($list.Output, "(?m)^Alias name: ") | Select-Object -Skip 1 |
        Where-Object { ($_ -csplit "\r?\n")[0] -eq $alias -and $_ -cmatch "(?m)^Entry type: PrivateKeyEntry" })
    if ($entry.Count -ne 1) { Deny "the keystore has no key under this alias" }
    $pem = [regex]::Match($entry[0], "-----BEGIN CERTIFICATE-----([^-]+)-----END").Groups[1].Value
    $digest = [System.Security.Cryptography.SHA256]::Create().ComputeHash([Convert]::FromBase64String(($pem -creplace "\s", "")))
    # The certificate installed apps accept updates from.
    $links = Read-Json (Join-Path $Repository "apps\site\src\contact\assetlinks.json")
    $expected = [string](@($links)[0].target.sha256_cert_fingerprints | Select-Object -First 1)
    $short = "$($expected.Substring(0, 5))...$($expected.Substring($expected.Length - 5))"
    if ([BitConverter]::ToString($digest).Replace("-", ":") -ne $expected) { Deny "it is not the release key $short; installed apps would refuse every update" }
    # Only a copy needs the key's own password. The alias goes into a file keytool reads its options from.
    $options = Join-Path $temporary "keytool.conf"
    $escaped = -join ($alias.ToCharArray() | ForEach-Object { "\u{0:x4}" -f [int]$_ })
    [System.IO.File]::WriteAllText($options, "keytool.importkeystore = -srcalias `"$escaped`"`n", [System.Text.Encoding]::ASCII)
    $copy = Invoke-Tool $keytool ("$java -conf `"$options`" -importkeystore -noprompt -srckeystore `"$store`" -srcstorepass:env RELEASE_STORE " +
        "-srckeypass:env RELEASE_KEY -destkeystore `"$(Join-Path $temporary 'copy.p12')`" -deststoretype PKCS12 -deststorepass:env RELEASE_COPY") $variables
    if (-not $copy.Ok) { Deny "the key does not open with ANDROID_KEY_PASSWORD" }
    "opens, the alias and both passwords fit, it is the release key $short"
}

function Test-GoogleServices {
    $gradle = [System.IO.File]::ReadAllText((Join-Path $tauri "gen\android\app\build.gradle.kts"))
    $application = [regex]::Match($gradle, 'applicationId = [^\r\n]*"([A-Za-z0-9_.]+)"').Groups[1].Value
    $config = $null
    try { $config = Get-Text "GOOGLE_SERVICES_JSON" | ConvertFrom-Json } catch { Deny "it is not valid JSON" }
    $packages = @((Get-Field $config "client") | Where-Object { $null -ne $_ } | ForEach-Object {
        Get-Field (Get-Field (Get-Field $_ "client_info") "android_client_info") "package_name" })
    if ($packages -notcontains $application) { Deny "it has no client for $application" }
    "has a client for $application"
}

# --- Releases repository

function Test-ReleasesToken {
    $endpoint = [string]@((Read-Json (Join-Path $tauri "tauri.conf.json")).plugins.updater.endpoints)[0]
    $name = [regex]::Match($endpoint, "^https://github\.com/([^/]+/[^/]+)/releases/").Groups[1].Value
    $answer = & $Request "https://api.github.com/repos/$name" @{ Authorization = "Bearer $(Get-Text 'RELEASES_TOKEN')" }
    switch ($answer.Status) {
        200 { }
        401 { Deny "GitHub refuses it (401): wrong, revoked or expired" }
        0 { Deny "not proven: GitHub did not answer" }
        default { Deny "GitHub answered $($answer.Status) for $name" }
    }
    $push = Get-Field (Get-Field ($answer.Body | ConvertFrom-Json) "permissions") "push"
    if ($push -ne $true) { Deny "it may not push to $name" }
    $expires = [string]$answer.Headers["github-authentication-token-expiration"]
    "may push to $name, $(if ($expires -cmatch '^\d{4}-\d\d-\d\d') { "expires $($Matches[0])" } else { 'GitHub names no expiry date' })"
}

try {
    New-Item -ItemType Directory -Path $temporary | Out-Null
    foreach ($secret in $secrets) {
        try { $values[$secret.Name] = Read-Secret $secret $From }
        catch { $refused[$secret.Name] = if ($reasons.Values -contains $_.Exception.Message) { $_.Exception.Message } else { "its file cannot be read" } }
    }
    Test-Value "Apple certificate" @("APPLE_CERTIFICATE", "APPLE_CERTIFICATE_PASSWORD") { Test-Certificate }
    Test-Value "Apple provisioning profile" @("APPLE_PROVISIONING_PROFILE") { Test-Profile }
    $key = @("APPLE_API_KEY_P8", "APPLE_API_KEY_ID", "APPLE_API_ISSUER")
    $login = @("APPLE_ID", "APPLE_APP_PASSWORD")
    $hasLogin = @($login | Where-Object { Test-Filled $_ }).Count -eq 2
    if (@($key | Where-Object { (Test-Filled $_) -or $refused.ContainsKey($_) }).Count -gt 0) { Test-Value "App Store Connect key" $key { Test-AppStoreConnectKey } }
    elseif ($hasLogin) { Write-Result "SKIPPED" "App Store Connect key" "not filled; the Apple ID is used instead" }
    else { Write-Result "FAIL" "App Store Connect key" "not filled: $($key -join ', '), or $($login -join ' and ')" }
    Write-Result "SKIPPED" "Apple ID" $(if ($passed["App Store Connect key"]) { "not needed, the App Store Connect key works" }
        elseif ($hasLogin) { "only notarytool on a Mac can prove it" } else { "not filled" })
    Test-Value "Updater key" @("TAURI_SIGNING_PRIVATE_KEY", "TAURI_SIGNING_PRIVATE_KEY_PASSWORD") { Test-UpdaterKey }
    Test-Value "Android keystore" @("ANDROID_KEYSTORE", "ANDROID_KEYSTORE_PASSWORD", "ANDROID_KEY_ALIAS", "ANDROID_KEY_PASSWORD") { Test-Keystore }
    Test-Value "Google services file" @("GOOGLE_SERVICES_JSON") { Test-GoogleServices }
    Test-Value "Releases token" @("RELEASES_TOKEN") { Test-ReleasesToken }
}
finally {
    if (Test-Path -LiteralPath $temporary) { Remove-Item -LiteralPath $temporary -Recurse -Force }
}
exit $(if ($failed -gt 0) { 1 } else { 0 })
