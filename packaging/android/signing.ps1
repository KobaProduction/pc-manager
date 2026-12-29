# Signing is deliberately independent of Cargo, the APK resources and the app.
# Only keytool and apksigner receive passwords, via their private environment.
function Invoke-SigningTool {
    param([string]$File, [string[]]$Arguments, [hashtable]$Passwords = @{})
    $start = [Diagnostics.ProcessStartInfo]::new($File)
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.RedirectStandardInput = $true
    foreach ($arg in $Arguments) { $start.ArgumentList.Add($arg) }
    foreach ($name in $Passwords.Keys) { $start.Environment[$name] = $Passwords[$name] }
    $process = [Diagnostics.Process]::Start($start)
    try {
        $process.StandardInput.Close()
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        $process.WaitForExit()
        [void]$stderr.GetAwaiter().GetResult()
        if ($process.ExitCode) {
            throw "Android signing tool $([IO.Path]::GetFileName($File)) failed ($($process.ExitCode)). Check the keystore, alias and passwords."
        }
        $stdout.GetAwaiter().GetResult()
    } finally { $process.Dispose() }
}

function Get-AndroidCertificate {
    param([string]$JavaHome, [string]$Store, [string]$KeyAlias, [string]$Password)
    $arguments = @('-exportcert','-rfc','-keystore',$Store,'-alias',$KeyAlias,'-storepass:env','APK_STORE_PASS')
    $pem = Invoke-SigningTool "$JavaHome/bin/keytool.exe" $arguments @{APK_STORE_PASS=$Password}
    $certificate = [Security.Cryptography.X509Certificates.X509Certificate2]::CreateFromPem($pem)
    try {
        $certificate.GetCertHashString([Security.Cryptography.HashAlgorithmName]::SHA256)
    } finally { $certificate.Dispose() }
}

function Resolve-AndroidSigner {
    param([string]$JavaHome, [string]$Store, [string]$KeyAlias, [string]$Fingerprint,
          [string]$StorePassword, [string]$KeyPassword)
    if (!$Store -or !$KeyAlias -or !$StorePassword -or !$Fingerprint) {
        throw 'Release requires a keystore, alias, store password and SHA-256 certificate fingerprint.'
    }
    $Fingerprint = $Fingerprint.Replace(':','').Trim()
    if ($Fingerprint -notmatch '^[a-f0-9]{64}$') { throw 'Invalid SHA-256 certificate fingerprint.' }
    if ($KeyAlias -eq 'androiddebugkey') { throw 'Cannot release with a debug key.' }
    if (!$KeyPassword) { $KeyPassword = $StorePassword }
    $Store = (Get-Item -LiteralPath $Store -ErrorAction Stop).FullName
    if ($Store -eq (Join-Path $HOME '.android/debug.keystore')) {
        throw 'Cannot release with the Android debug keystore.'
    }
    $actual = Get-AndroidCertificate $JavaHome $Store $KeyAlias $StorePassword
    if ($actual -ne $Fingerprint) { throw 'Unexpected Android signing certificate.' }
    @{
        Store=$Store
        Alias=$KeyAlias
        Certificate=$actual
        Passwords=@{APK_STORE_PASS=$StorePassword;APK_KEY_PASS=$KeyPassword}
    }
}

function Assert-AndroidSignature {
    param([string]$JavaHome,[string]$Tools,[string]$Apk,[string]$Expected)
    $result = Invoke-SigningTool "$JavaHome/bin/java.exe" @('-jar',"$Tools/lib/apksigner.jar",
        'verify','--verbose','--print-certs',$Apk)
    $digests = [regex]::Matches($result,'(?m)^Signer #\d+ certificate SHA-256 digest: ([a-fA-F0-9]{64})\s*$')
    if ($result -cnotmatch '(?m)^Number of signers: 1\s*$' -or $digests.Count -ne 1 -or
        $digests[0].Groups[1].Value -ne $Expected) {
        throw 'APK does not have exactly one expected signer.'
    }
}

function Write-VerifiedAndroidPackage {
    param([string]$JavaHome,[string]$Tools,[string]$Aligned,[string]$Destination,[hashtable]$Signer)
    $signed = Join-Path (Split-Path $Aligned) 'signed.apk'
    $arguments = @('-jar',"$Tools/lib/apksigner.jar",'sign','--ks',$Signer.Store,
        '--ks-key-alias',$Signer.Alias,'--ks-pass','env:APK_STORE_PASS','--key-pass','env:APK_KEY_PASS',
        '--v4-signing-enabled','false','--out',$signed,$Aligned)
    $null = Invoke-SigningTool "$JavaHome/bin/java.exe" $arguments $Signer.Passwords
    Assert-AndroidSignature $JavaHome $Tools $signed $Signer.Certificate
    & "$Tools/zipalign.exe" -c -P 16 4 $signed
    if ($LASTEXITCODE) { throw 'Signed APK alignment check failed.' }
    [IO.File]::Move($signed,$Destination,$true)
    Write-Host "Verified Android certificate SHA-256 $($Signer.Certificate)"
}

function Read-AndroidSigningProfile([string]$Path, [string]$Channel) {
    if (!$IsWindows) { throw 'Local Android signing profiles require Windows.' }
    $profileData = Get-Content -LiteralPath $Path -Raw | ConvertFrom-Json
    if ($profileData.Channel -ne $Channel) { throw 'Signing profile belongs to a different channel.' }
    $store = ConvertTo-SecureString $profileData.StorePassword
    $key = if ($profileData.KeyPassword) { ConvertTo-SecureString $profileData.KeyPassword } else { $store }
    @{
        Store=$profileData.Store
        KeyAlias=$profileData.KeyAlias
        Fingerprint=$profileData.Fingerprint
        StorePassword=[Net.NetworkCredential]::new('', $store).Password
        KeyPassword=[Net.NetworkCredential]::new('', $key).Password
    }
}

function Get-AndroidPackageName([string]$Channel) {
    if ($Channel -eq 'nightly') { return 'com.kobaproduction.pcmanager.nightly' }
    if ($Channel -eq 'stable') { return 'com.kobaproduction.pcmanager' }
    throw 'Invalid Android channel.'
}

function Get-AndroidVersionCode([version]$Version) {
    $Version.Major * 1000000 + $Version.Minor * 10000 + $Version.Build
}

function Assert-AndroidInput {
    param([string]$Tools, [string]$Apk, [string]$Digest, [string]$Channel, [string]$Version, [string[]]$Abi)
    if ($Digest -notmatch '^[a-f0-9]{64}$' -or (Get-FileHash -LiteralPath $Apk -Algorithm SHA256).Hash -ne $Digest) {
        throw 'Unexpected unsigned APK digest.'
    }
    $package = Get-AndroidPackageName $Channel
    $code = Get-AndroidVersionCode $Version
    $manifest = & "$Tools/aapt.exe" dump badging $Apk
    $expected = "package: name='$package' versionCode='$code' versionName='$Version'"
    if ($LASTEXITCODE -or !$manifest -or !$manifest[0].StartsWith($expected, [StringComparison]::Ordinal)) {
        throw 'Android package or version does not match the release plan.'
    }
    $files = & "$Tools/aapt.exe" list $Apk
    $libraries = @($files -cmatch '^lib/[^/]+/.+')
    $wanted = @($Abi | ForEach-Object { "lib/$_/libpc_manager_android.so" })
    if ($LASTEXITCODE -or $files -cnotcontains 'classes.dex' -or !$libraries.Count -or
        (Compare-Object $wanted $libraries -CaseSensitive)) {
        throw 'Missing Android code or incorrect ABI set.'
    }
    & "$Tools/zipalign.exe" -c -P 16 4 $Apk
    if ($LASTEXITCODE) { throw 'Unsigned APK alignment check failed.' }
}

function Complete-AndroidPackage {
    param([string]$JavaHome, [string]$Tools, [string]$Aligned, [string]$OutputDirectory,
          [hashtable]$Signing, $Id, [string[]]$Abi)
    $Channel = $Id.channel
    $package = Get-AndroidPackageName $Channel
    [void][IO.Directory]::CreateDirectory($OutputDirectory)
    $architecture = if ($Abi.Count -eq 1) { "-$($Abi[0])" } else { '' }
    $output="$OutputDirectory/PCManager-$Channel-$($id.version)$architecture$($id.packageSuffix).apk"
    Write-VerifiedAndroidPackage $JavaHome $tools $Aligned $output $signing
    $identity = [ordered]@{
        version=$id.version
        build=$id.build
        commit=$id.commit
        dirty=$id.dirty
        channel=$Channel
        releaseTag=$id.releaseTag
        component='android'
        androidPackage=$package
        abi=$Abi
        certificateSha256=$signing.Certificate
        artifactSha256=(Get-FileHash -LiteralPath $output -Algorithm SHA256).Hash
    }
    $identity | ConvertTo-Json | Set-Content -LiteralPath "$output.identity.json" -Encoding utf8NoBOM
    Write-Output $output
}
