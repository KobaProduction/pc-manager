#Requires -Version 7.4
# End-to-end local signing test. Creates a disposable key outside the checkout.
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot/..").Path
$builder = "$root/tools/build-android.ps1"
$tools = "$env:ANDROID_HOME/build-tools/35.0.1"
. "$root/packaging/android/signing.ps1"

function Assert-Rejected([scriptblock]$Action, [string]$Expected) {
    try { & $Action } catch {
        if ($_.Exception.Message -notlike "*$Expected*") { throw }
        return
    }
    throw "Expected a rejection for $Expected"
}

$names = @('SIGNING_PROFILE','KEYSTORE','KEY_ALIAS','CERT_SHA256','STORE_PASSWORD','KEY_PASSWORD')
$previous = @{}
foreach ($name in 'RUNNER_TEMP','GITHUB_ACTIONS','PC_MANAGER_CHANNEL','SIGNING_KEY','KEY_ALIAS','CERT_SHA256','STORE_PASSWORD','KEY_PASSWORD') {
    $previous[$name] = [Environment]::GetEnvironmentVariable($name)
}
foreach ($channel in 'NIGHTLY','STABLE') {
    foreach ($suffix in $names) {
        $name = "PC_MANAGER_ANDROID_${channel}_$suffix"
        $previous[$name] = [Environment]::GetEnvironmentVariable($name)
        [Environment]::SetEnvironmentVariable($name,$null)
    }
}
$stage = [IO.Directory]::CreateTempSubdirectory('pc-manager-signing-').FullName
$profilePath = Join-Path $stage 'test.signing.json'
$store = Join-Path $stage 'test key.p12'
$artifacts = Join-Path $stage 'signed'
try {
    Assert-Rejected { & $builder -Channel Stable -SigningKeyAlias 'test' } 'Release requires'
    $password = [Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(24))
    $secure = ConvertTo-SecureString $password -AsPlainText -Force
    $setup = @{Channel='Stable'; Create=$true; SigningProfile=$profilePath; SigningKeyStore=$store; SigningKeyAlias='test'; StorePassword=$secure}
    & "$root/tools/configure-android-signing.ps1" @setup
    Assert-Rejected { & "$root/tools/configure-android-signing.ps1" @setup } 'already exists'
    $profileText = Get-Content -LiteralPath $profilePath -Raw
    if ($profileText.Contains($password)) { throw 'Plaintext password in profile.' }
    $expected = ($profileText | ConvertFrom-Json).Fingerprint
    Assert-Rejected { & $builder -Channel Nightly -SigningProfile $profilePath } 'different channel'
    $options = @{Channel='Stable'; OutputDirectory=$artifacts; Abi='x86_64'}
    & $builder @options -SigningProfile $profilePath
    $apk = Get-ChildItem -LiteralPath $artifacts -Filter '*.apk' -File
    if (@($apk).Count -ne 1) { throw 'Expected one release APK.' }
    Assert-AndroidSignature $env:JAVA_HOME $tools $apk.FullName $expected
    $manifest = & "$tools/aapt.exe" dump badging $apk.FullName
    if ($LASTEXITCODE -or $manifest[0] -notlike "package: name='com.kobaproduction.pcmanager' *") {
        throw 'Incorrect release package identity.'
    }

    $before = (Get-FileHash $apk.FullName).Hash
    $identity = Get-Content -LiteralPath "$($apk.FullName).identity.json" -Raw | ConvertFrom-Json
    if ($identity.certificateSha256 -ne $expected -or $identity.artifactSha256 -ne $before) {
        throw 'APK identity does not match the signed file.'
    }
    $env:PC_MANAGER_ANDROID_STABLE_STORE_PASSWORD = $password
    $env:PC_MANAGER_ANDROID_STABLE_KEYSTORE = $store
    $env:PC_MANAGER_ANDROID_STABLE_KEY_ALIAS = 'test'
    $env:PC_MANAGER_ANDROID_STABLE_CERT_SHA256 = '0' * 64
    Assert-Rejected { & $builder @options } 'Unexpected Android signing certificate'
    Assert-Rejected { Assert-AndroidSignature $env:JAVA_HOME $tools $apk.FullName ('0' * 64) } 'expected signer'
    $env:PC_MANAGER_ANDROID_STABLE_CERT_SHA256 = $expected
    $env:PC_MANAGER_ANDROID_STABLE_KEY_ALIAS = 'androiddebugkey'
    Assert-Rejected { & $builder @options } 'debug key'
    $env:PC_MANAGER_ANDROID_STABLE_KEY_ALIAS = 'test'
    $env:PC_MANAGER_ANDROID_STABLE_KEY_PASSWORD = 'wrong'
    Assert-Rejected { & $builder @options } 'signing tool'
    if ((Get-FileHash $apk.FullName).Hash -ne $before) { throw 'Invalid signing replaced the verified APK.' }
    if ($env:PC_MANAGER_ANDROID_STABLE_STORE_PASSWORD -cne $password) { throw 'Caller environment changed.' }
    $nightly = Join-Path $stage 'nightly.signing.json'
    & "$root/tools/configure-android-signing.ps1" -Channel Nightly -Create -SigningProfile $nightly -StorePassword $secure
    $ciProfile = Get-Content -LiteralPath $nightly -Raw | ConvertFrom-Json
    $env:RUNNER_TEMP = $stage
    $env:GITHUB_ACTIONS = 'true'
    $env:PC_MANAGER_CHANNEL = 'nightly'
    $env:SIGNING_KEY = [Convert]::ToBase64String([IO.File]::ReadAllBytes($ciProfile.Store))
    $env:KEY_ALIAS = $null
    $env:CERT_SHA256 = $ciProfile.Fingerprint
    $env:STORE_PASSWORD = $password
    $env:KEY_PASSWORD = $null
    & "$root/tools/sign-android-ci.ps1" -OutputDirectory $artifacts
    if (Get-ChildItem -LiteralPath $stage -Filter '*.keystore') { throw 'CI left a signing key on disk.' }
    $second = Get-ChildItem -LiteralPath $artifacts -Filter '*-nightly-*.apk'
    $metadata = Get-Content "$($second.FullName).identity.json" -Raw | ConvertFrom-Json
    $manifest = & "$tools/aapt.exe" dump badging $second.FullName
    if ($LASTEXITCODE -or $manifest[0] -notlike "package: name='com.kobaproduction.pcmanager.nightly' *" -or
         $metadata.certificateSha256 -ne $ciProfile.Fingerprint -or $metadata.certificateSha256 -eq $expected -or $metadata.channel -ne 'nightly') {
        throw 'Channel identities were not separated.'
    }
    Write-Host 'Android signing tests passed.'
} finally {
    foreach ($name in $previous.Keys) { [Environment]::SetEnvironmentVariable($name,$previous[$name]) }
    $temp = [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetTempPath())
    if ((Split-Path $stage) -eq $temp -and (Split-Path $stage -Leaf) -like 'pc-manager-signing-*') {
        Remove-Item -LiteralPath $stage -Recurse -Force
    }
}
