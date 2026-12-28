#Requires -Version 7.4
param([string]$OutputDirectory)
$ErrorActionPreference = 'Stop'
if (!$env:GITHUB_ACTIONS -or $env:PC_MANAGER_CHANNEL -notin @('stable','nightly')) {
    throw 'Select an Android channel in the CI plan.'
}
if (!$env:SIGNING_KEY -or !$env:STORE_PASSWORD -or !$env:CERT_SHA256) {
    throw 'The Android channel signing key, password and certificate fingerprint are required.'
}
$channel = $env:PC_MANAGER_CHANNEL
$prefix = 'PC_MANAGER_ANDROID_' + $channel.ToUpperInvariant() + '_'
$aliasName = if ($env:KEY_ALIAS) { $env:KEY_ALIAS } else { "pc-manager-$channel" }
$store = Join-Path $env:RUNNER_TEMP "$([guid]::NewGuid()).keystore"
try {
    [IO.File]::WriteAllBytes($store,[Convert]::FromBase64String($env:SIGNING_KEY))
    $env:SIGNING_KEY = $null
    [Environment]::SetEnvironmentVariable($prefix+'STORE_PASSWORD',$env:STORE_PASSWORD)
    [Environment]::SetEnvironmentVariable($prefix+'KEY_PASSWORD',$env:KEY_PASSWORD)
    $env:STORE_PASSWORD = $env:KEY_PASSWORD = $null
    & "$PSScriptRoot/build-android.ps1" -Channel $channel -OutputDirectory $OutputDirectory -SigningKeyStore $store -SigningKeyAlias $aliasName -SigningCertSha256 $env:CERT_SHA256
} finally {
    [Environment]::SetEnvironmentVariable($prefix+'STORE_PASSWORD',$null)
    [Environment]::SetEnvironmentVariable($prefix+'KEY_PASSWORD',$null)
    if (Test-Path -LiteralPath $store) { Remove-Item -LiteralPath $store -Force }
}
