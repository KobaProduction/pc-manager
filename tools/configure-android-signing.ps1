#Requires -Version 7.4
[CmdletBinding()]
param(
    [ValidateSet('Nightly','Stable')][string]$Channel = 'Nightly',
    [switch]$Create,
    [string]$SigningKeyStore,
    [string]$SigningKeyAlias,
    [string]$SigningProfile,
    [Security.SecureString]$StorePassword,
    [Security.SecureString]$KeyPassword,
    [string]$JavaHome = $env:JAVA_HOME
)
$ErrorActionPreference = 'Stop'
if (!$IsWindows) { throw 'Local Android signing profiles require Windows.' }
$root = (Resolve-Path "$PSScriptRoot/..").Path
. "$root/packaging/android/signing.ps1"
$Channel = $Channel.ToLowerInvariant()
if (!$SigningKeyAlias) { $SigningKeyAlias = "pc-manager-$Channel" }
if (!$SigningProfile) { $SigningProfile = "$env:LOCALAPPDATA/Koba Production/Signing/PCManager-$Channel.signing.json" }
$SigningProfile = [IO.Path]::GetFullPath($SigningProfile,$PWD.Path)
if (!$SigningKeyStore) { $SigningKeyStore = Join-Path (Split-Path $SigningProfile) "PCManager-$Channel.p12" }
$SigningKeyStore = [IO.Path]::GetFullPath($SigningKeyStore,$PWD.Path)
foreach ($path in @($SigningProfile,$SigningKeyStore)) {
    if ($path.StartsWith("$root\",[StringComparison]::OrdinalIgnoreCase)) {
        throw 'Keep Android keys and profiles outside this repository.'
    }
}
if ($SigningKeyAlias -eq 'androiddebugkey' -or !$SigningKeyAlias) { throw 'Choose a release alias.' }
if (Test-Path -LiteralPath $SigningProfile) { throw 'Signing profile already exists. Choose a new profile path.' }
if ($Create -and (Test-Path -LiteralPath $SigningKeyStore)) { throw 'Refusing to overwrite an existing keystore.' }
if ($Create -and $KeyPassword) { throw 'New PKCS12 stores use one password.' }
if (!$StorePassword) { $StorePassword = Read-Host 'Android keystore password' -AsSecureString }
if (!$StorePassword.Length) { throw 'The password cannot be empty.' }
$secret = [Net.NetworkCredential]::new('', $StorePassword).Password
if ($Create) {
    if ($StorePassword.Length -lt 16) { throw 'Use at least 16 characters for the new keystore.' }
    [IO.Directory]::CreateDirectory((Split-Path $SigningKeyStore)) | Out-Null
    $arguments = @('-genkeypair','-storetype','PKCS12','-keystore',$SigningKeyStore,
        '-alias',$SigningKeyAlias,'-storepass:env','APK_STORE_PASS','-keyalg','RSA',
        '-keysize','3072','-validity','12000','-dname','CN=Koba PC Manager,O=Koba Production')
    $null = Invoke-SigningTool "$JavaHome/bin/keytool.exe" $arguments @{APK_STORE_PASS=$secret}
}
$certificate = Get-AndroidCertificate $JavaHome $SigningKeyStore $SigningKeyAlias $secret
$record = [ordered]@{
    Channel=$Channel
    Store=$SigningKeyStore
    KeyAlias=$SigningKeyAlias
    Fingerprint=$certificate
    StorePassword=ConvertFrom-SecureString $StorePassword
    KeyPassword=if ($KeyPassword) { ConvertFrom-SecureString $KeyPassword }
}
[IO.Directory]::CreateDirectory((Split-Path $SigningProfile)) | Out-Null
$stream = [IO.File]::Open($SigningProfile,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write)
try { $stream.Write([Text.Encoding]::UTF8.GetBytes(($record | ConvertTo-Json))) }
finally { $stream.Dispose() }
Write-Host "Signing profile: $SigningProfile"
Write-Host "Certificate SHA-256: $certificate"
