# Creates the Android release signing key OUTSIDE the repository. Run it once, by hand.
# It writes a PKCS12 keystore and the properties file app/build.gradle.kts reads
# (storeFile, storePassword, keyAlias, keyPassword). It never overwrites an existing file.
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$KeystorePath,
    [string]$Alias = 'yappers',
    [string]$PropertiesPath = (Join-Path $env:USERPROFILE '.yappers\android-signing.properties'),
    [string]$DistinguishedName = 'CN=Yappers, O=Yappers'
)

$ErrorActionPreference = 'Stop'
$workspace = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path.TrimEnd('\') + '\'
$paths = $ExecutionContext.SessionState.Path
$keystore = $paths.GetUnresolvedProviderPathFromPSPath($KeystorePath)
$properties = $paths.GetUnresolvedProviderPathFromPSPath($PropertiesPath)
foreach ($path in @($keystore, $properties)) {
    if ($path.StartsWith($workspace, [StringComparison]::OrdinalIgnoreCase)) {
        throw "$path is inside the repository. Choose a path outside it."
    }
    if (Test-Path -LiteralPath $path) { throw "$path already exists. It is never overwritten." }
}
if ($Alias -notmatch '^[A-Za-z0-9._-]+$') { throw 'Use letters, digits, dot, dash or underscore.' }

if ($env:JAVA_HOME) {
    $keytool = Join-Path $env:JAVA_HOME 'bin\keytool.exe'
    if (!(Test-Path -LiteralPath $keytool)) { throw "No keytool under JAVA_HOME ($env:JAVA_HOME)." }
} elseif (Get-Command keytool -ErrorAction SilentlyContinue) {
    $keytool = 'keytool'
} else {
    throw 'keytool not found. Set JAVA_HOME to a JDK (Android Studio ships one in its jbr folder).'
}

function ConvertTo-PlainText([Security.SecureString]$Secure) {
    $pointer = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($Secure)
    try { [Runtime.InteropServices.Marshal]::PtrToStringBSTR($pointer) }
    finally { [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($pointer) }
}

# Java properties files are ISO-8859-1 with backslash escapes; write pure ASCII.
function ConvertTo-PropertyValue([string]$Value) {
    $builder = New-Object Text.StringBuilder
    for ($index = 0; $index -lt $Value.Length; $index++) {
        $character = $Value[$index]
        $code = [int]$character
        if ($character -eq '\') { [void]$builder.Append('\') }
        elseif ($index -eq 0 -and $character -eq ' ') { [void]$builder.Append('\ ') }
        elseif ($code -lt 0x20 -or $code -gt 0x7e) { [void]$builder.Append(('\u{0:x4}' -f $code)) }
        else { [void]$builder.Append($character) }
    }
    $builder.ToString()
}

$password = ConvertTo-PlainText (Read-Host 'New keystore password (6+ characters)' -AsSecureString)
if ($password -ne (ConvertTo-PlainText (Read-Host 'Repeat the password' -AsSecureString))) {
    throw 'The passwords differ. Nothing was created.'
}
if ($password.Length -lt 6) { throw 'keytool needs at least 6 characters. Nothing was created.' }

foreach ($directory in @((Split-Path -Parent $keystore), (Split-Path -Parent $properties))) {
    New-Item -ItemType Directory -Force -Path $directory | Out-Null
}
# keytool reads the password from the environment, never from the command line.
$env:YAPPERS_KEYTOOL_PASSWORD = $password
try {
    & $keytool -genkeypair -storetype PKCS12 -keystore $keystore -alias $Alias -keyalg RSA `
        -keysize 4096 -validity 10000 -dname $DistinguishedName `
        '-storepass:env' YAPPERS_KEYTOOL_PASSWORD '-keypass:env' YAPPERS_KEYTOOL_PASSWORD
    if ($LASTEXITCODE -ne 0) { throw 'keytool failed. No properties file was written.' }
    $fingerprint = & $keytool -list -v -keystore $keystore -alias $Alias `
        '-storepass:env' YAPPERS_KEYTOOL_PASSWORD | Select-String 'SHA256:' | Select-Object -First 1
} finally {
    Remove-Item Env:YAPPERS_KEYTOOL_PASSWORD -ErrorAction SilentlyContinue
}

# PKCS12 keeps one password for the store and the key.
$value = ConvertTo-PropertyValue $password
@(
    "storeFile=$(ConvertTo-PropertyValue ($keystore -replace '\', '/'))",
    "storePassword=$value",
    "keyAlias=$Alias",
    "keyPassword=$value"
) | Set-Content -LiteralPath $properties -Encoding ASCII
$password = $null
$value = $null

$defaultProperties = Join-Path $env:USERPROFILE '.yappers\android-signing.properties'
Write-Output ''
Write-Output "Keystore:   $keystore"
Write-Output "Properties: $properties"
Write-Output "Alias:      $Alias"
if ($fingerprint) { Write-Output "Certificate $($fingerprint.Line.Trim())" }
if ($properties -ne [IO.Path]::GetFullPath($defaultProperties)) {
    Write-Output "Gradle reads the default path only; set YAPPERS_ANDROID_SIGNING=$properties"
}
Write-Output ''
Write-Output 'BACK UP THE KEY NOW. If the keystore or its password is lost, no update can ever be'
Write-Output 'installed over an app signed with it; every user would have to reinstall and lose'
Write-Output 'their local data. Keep at least two copies, offline and in different places:'
Write-Output '  1. Copy the keystore file to an encrypted USB drive or another offline medium.'
Write-Output '  2. Store the password in a password manager, not next to the keystore copy.'
Write-Output '  3. Record the alias and the SHA256 fingerprint above with the backup.'
Write-Output 'The properties file holds the password in plain text: keep it only on the build'
Write-Output 'machine, never commit it, and never put the keystore inside the repository.'
