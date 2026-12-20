# The secrets of the Release workflow and the files they come from. Loaded by
# set-release-secrets.ps1 and verify-release-secrets.ps1.
$latin1 = [System.Text.Encoding]::GetEncoding(28591)

# Text: NAME.txt, one line, used trimmed. KeyFile: one line of text in a named file. Binary: the
# one file with that extension, whatever its name, set on GitHub as base64. Looks: a cheap test that the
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

# The one filled file of a secret, or $null when it is missing or still a placeholder.
function Find-SecretFile($Secret, [string]$Folder) {
    $patterns = if ($Secret.ContainsKey("Binary")) { @($Secret.Binary) }
        elseif ($Secret.ContainsKey("KeyFile")) { $Secret.KeyFile }
        else { @("$($Secret.Name).txt") }
    $files = @($patterns | ForEach-Object { Get-ChildItem -LiteralPath $Folder -File -Filter $_ } |
        Where-Object { -not (Test-Placeholder $_.FullName) })
    if ($files.Count -eq 0) { return $null }
    if ($files.Count -gt 1) { throw $reasons.Duplicate }
    return $files[0]
}

# The value of a secret as bytes, the file itself for a Binary one, or $null when it is not filled.
# Throws one of the fixed reasons above, which name neither the file nor the value.
function Read-Secret($Secret, [string]$Folder) {
    $file = Find-SecretFile $Secret $Folder
    if ($null -eq $file) { return $null }
    if ($Secret.ContainsKey("Binary")) {
        $bytes = [System.IO.File]::ReadAllBytes($file.FullName)
        if ($bytes.Length -lt 64 -or -not (& $Secret.Looks $bytes)) {
            throw $reasons.WrongKind
        }
        return , $bytes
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
    return , [System.Text.Encoding]::UTF8.GetBytes($text)
}

# One GET. Status is 0 when nobody answered; nothing is followed or printed.
function Invoke-WebGet([string]$Url, [hashtable]$Headers) {
    [System.Net.ServicePointManager]::SecurityProtocol = [System.Net.SecurityProtocolType]::Tls12
    $request = [System.Net.WebRequest]::CreateHttp($Url)
    $request.UserAgent = "release-secrets-check"
    $request.Timeout = 30000
    $request.AllowAutoRedirect = $false
    foreach ($name in $Headers.Keys) { $request.Headers[$name] = $Headers[$name] }
    $response = try { $request.GetResponse() }
        catch [System.Net.WebException] { $_.Exception.Response }
    if ($null -eq $response) { return @{ Status = 0; Body = ""; Headers = @{} } }
    try {
        $reader = New-Object System.IO.StreamReader($response.GetResponseStream())
        $received = @{}
        foreach ($name in $response.Headers.AllKeys) { $received[$name] = $response.Headers[$name] }
        return @{ Status = [int]$response.StatusCode; Body = $reader.ReadToEnd(); Headers = $received }
    }
    finally { $response.Close() }
}
