#Requires -Version 7.4
# End-to-end local signing test. Creates a disposable key outside the checkout.
[CmdletBinding(DefaultParameterSetName='Local')]
param(
    [ValidateSet('Stable','Nightly')][string]$Channel = 'Nightly',
    [Parameter(Mandatory, ParameterSetName='Existing')][string]$UnsignedApk,
    [Parameter(Mandatory, ParameterSetName='Existing')][string]$ReleaseTag
)
$Channel = $Channel.ToLowerInvariant()
$other = if ($Channel -eq 'nightly') { 'stable' } else { 'nightly' }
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
foreach ($name in 'RUNNER_TEMP','GITHUB_ACTIONS','GITHUB_SHA','PRODUCT_TAG','EXPECTED_APK_SHA256','PC_MANAGER_CHANNEL','SIGNING_KEY','KEY_ALIAS','CERT_SHA256','STORE_PASSWORD','KEY_PASSWORD') {
    $previous[$name] = [Environment]::GetEnvironmentVariable($name)
}
foreach ($variant in 'NIGHTLY','STABLE') {
    foreach ($suffix in $names) {
        $name = "PC_MANAGER_ANDROID_${variant}_$suffix"
        $previous[$name] = [Environment]::GetEnvironmentVariable($name)
        [Environment]::SetEnvironmentVariable($name,$null)
    }
}
$stage = [IO.Directory]::CreateTempSubdirectory('pc-manager-signing-').FullName
$profilePath = Join-Path $stage 'test.signing.json'
$store = Join-Path $stage 'test key.p12'
$artifacts = Join-Path $stage 'signed'
try {
    if ($PSCmdlet.ParameterSetName -eq 'Local') {
        $id = (python "$root/tools/git-version.py" --source $root --component android --channel $Channel | ConvertFrom-Json).identity
        if (!$id.version) { throw 'No Android version.' }
        $ReleaseTag = $id.releaseTag
        & $builder -Unsigned -OutputDirectory $stage -Channel $Channel
        $UnsignedApk = "$stage/unsigned.apk"
    }
    $inputHash = (Get-FileHash -LiteralPath $UnsignedApk).Hash
    $fixture = Join-Path $stage 'fixture.apk'
    [IO.File]::Copy($UnsignedApk, $fixture)
    Assert-Rejected { Resolve-AndroidSigner -JavaHome $env:JAVA_HOME -KeyAlias 'test' } 'Release requires'
    $password = [Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(24))
    $secure = ConvertTo-SecureString $password -AsPlainText -Force
    $setup = @{Channel=$other; Create=$true; SigningProfile=$profilePath; SigningKeyStore=$store; SigningKeyAlias='test'; StorePassword=$secure}
    & "$root/tools/configure-android-signing.ps1" @setup
    Assert-Rejected { & "$root/tools/configure-android-signing.ps1" @setup } 'already exists'
    $profileText = Get-Content -LiteralPath $profilePath -Raw
    if ($profileText.Contains($password)) { throw 'Plaintext password in profile.' }
    $expected = ($profileText | ConvertFrom-Json).Fingerprint
    Assert-Rejected { Read-AndroidSigningProfile $profilePath $Channel } 'different channel'
    $options = Read-AndroidSigningProfile $profilePath $other
    $options.Fingerprint = '0' * 64
    Assert-Rejected { Resolve-AndroidSigner -JavaHome $env:JAVA_HOME @options } 'Unexpected Android signing certificate'
    $options.Fingerprint = $expected
    $options.KeyAlias = 'androiddebugkey'
    Assert-Rejected { Resolve-AndroidSigner -JavaHome $env:JAVA_HOME @options } 'debug key'

    $selected = Join-Path $stage 'selected.signing.json'
    & "$root/tools/configure-android-signing.ps1" -Channel $Channel -Create -SigningProfile $selected -StorePassword $secure
    $ciProfile = Get-Content -LiteralPath $selected -Raw | ConvertFrom-Json
    if ($ciProfile.Fingerprint -eq $expected) { throw 'Signing certificates must differ.' }
    $env:RUNNER_TEMP = $stage
    $env:GITHUB_ACTIONS = 'true'
    $env:GITHUB_SHA = git -C $root rev-parse HEAD
    $env:PC_MANAGER_CHANNEL = $Channel
    $env:PRODUCT_TAG = $ReleaseTag
    $env:EXPECTED_APK_SHA256 = $inputHash
    $env:SIGNING_KEY = [Convert]::ToBase64String([IO.File]::ReadAllBytes($ciProfile.Store))
    $env:KEY_ALIAS = $null
    $env:CERT_SHA256 = $ciProfile.Fingerprint
    $env:STORE_PASSWORD = $password
    $env:KEY_PASSWORD = $null
    & "$root/tools/sign-android-ci.ps1" -UnsignedApk $fixture -OutputDirectory $artifacts
    if (Get-ChildItem -LiteralPath $stage -Filter '*.keystore') { throw 'CI left a signing key on disk.' }
    $apk = Get-ChildItem -LiteralPath $artifacts -Filter '*.apk' -File
    if (@($apk).Count -ne 1) { throw 'Expected one release APK.' }
    $before = (Get-FileHash $apk.FullName).Hash
    $identity = Get-Content -LiteralPath "$($apk.FullName).identity.json" -Raw | ConvertFrom-Json
    if ($identity.certificateSha256 -ne $ciProfile.Fingerprint) { throw 'Incorrect signing certificate.' }
    $validate = @"
import sys
from pathlib import Path
sys.path.insert(0, sys.argv[1])
from publish_product import validate
validate(Path(sys.argv[2]), "android", *sys.argv[3:])
"@
    python -c $validate "$root/tools" $artifacts $Channel $env:GITHUB_SHA $ReleaseTag
    if ($LASTEXITCODE) { throw 'Signed APK rejected by the publisher.' }
    Assert-Rejected { Assert-AndroidSignature $env:JAVA_HOME $tools $apk.FullName $expected } 'expected signer'
    $abi = @('arm64-v8a','x86_64')
    Assert-Rejected { Assert-AndroidInput $tools $fixture ('0' * 64) $Channel $identity.version $abi } 'digest'
    Assert-Rejected { Assert-AndroidInput $tools $fixture $inputHash $other $identity.version $abi } 'release plan'
    Assert-Rejected { Assert-AndroidInput $tools $fixture $inputHash $Channel '0.0.0' $abi } 'release plan'
    Assert-Rejected { Assert-AndroidInput $tools $fixture $inputHash $Channel $identity.version @('x86_64') } 'ABI set'
    $options = Read-AndroidSigningProfile $selected $Channel
    $options.KeyPassword = 'wrong'
    $badSigner = Resolve-AndroidSigner -JavaHome $env:JAVA_HOME @options
    Assert-Rejected { Write-VerifiedAndroidPackage $env:JAVA_HOME $tools $fixture $apk.FullName $badSigner } 'signing tool'
    if ((Get-FileHash $apk.FullName).Hash -ne $before) { throw 'Invalid signing replaced the verified APK.' }
    if ((Get-FileHash $UnsignedApk).Hash -ne $inputHash -or (Get-FileHash $fixture).Hash -ne $inputHash) {
        throw 'Signing changed the unsigned input.'
    }
    Write-Host 'Android signing tests passed.'
} finally {
    foreach ($name in $previous.Keys) { [Environment]::SetEnvironmentVariable($name,$previous[$name]) }
    $temp = [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetTempPath())
    if ((Split-Path $stage) -eq $temp -and (Split-Path $stage -Leaf) -like 'pc-manager-signing-*') {
        Remove-Item -LiteralPath $stage -Recurse -Force
    }
}
