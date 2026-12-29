#Requires -Version 7.4
param(
    [Parameter(Mandatory)][string]$UnsignedApk,
    [string]$OutputDirectory = "$PSScriptRoot/../dist"
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/../packaging/android/signing.ps1"
$channel = $env:PC_MANAGER_CHANNEL
if ($env:GITHUB_ACTIONS -ne 'true' -or $channel -cnotin @('stable','nightly') -or
    $env:GITHUB_SHA -cnotmatch '^[a-f0-9]{40}$') {
    throw 'Select an Android channel and commit in the CI plan.'
}
$prefix = if ($channel -eq 'nightly') { 'android-nightly-' } else { 'android-v' }
if ($env:PRODUCT_TAG -cnotmatch "^$prefix(\d+\.\d+\.\d+)$") { throw 'Incorrect Android release tag.' }
$id = @{
    version=$Matches[1]; build="g$env:GITHUB_SHA"; commit=$env:GITHUB_SHA; dirty=$false
    channel=$channel; releaseTag=$env:PRODUCT_TAG; packageSuffix=''
}
if (!$env:SIGNING_KEY -or !$env:STORE_PASSWORD -or !$env:CERT_SHA256) {
    throw 'The Android channel signing key, password and certificate fingerprint are required.'
}
$tools = "$env:ANDROID_HOME/build-tools/35.0.1"
$abi = @('arm64-v8a','x86_64')
$store = Join-Path $env:RUNNER_TEMP "$([guid]::NewGuid()).keystore"
$key = $env:SIGNING_KEY
$parameters = @{
    Store=$store
    KeyAlias=$(if ($env:KEY_ALIAS) { $env:KEY_ALIAS } else { "pc-manager-$channel" })
    Fingerprint=$env:CERT_SHA256
    StorePassword=$env:STORE_PASSWORD
    KeyPassword=$env:KEY_PASSWORD
}
$env:SIGNING_KEY = $env:STORE_PASSWORD = $env:KEY_PASSWORD = $null
try {
    Assert-AndroidInput $tools $UnsignedApk $env:EXPECTED_APK_SHA256 $channel $id.version $abi
    [IO.File]::WriteAllBytes($store,[Convert]::FromBase64String($key))
    $signer = Resolve-AndroidSigner -JavaHome $env:JAVA_HOME @parameters
    Complete-AndroidPackage $env:JAVA_HOME $tools $UnsignedApk $OutputDirectory $signer $id $abi
} finally {
    if (Test-Path -LiteralPath $store) { Remove-Item -LiteralPath $store -Force }
}
