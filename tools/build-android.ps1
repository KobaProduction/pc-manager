# Local APK packaging. The release identity is always explicit.
#Requires -Version 7.4
[CmdletBinding()]
param(
    [ValidateSet('Stable','Nightly')][string]$Channel = 'Nightly',
    [string]$OutputDirectory,
    [switch]$Unsigned,
    [string]$SigningProfile,
    [string]$SigningKeyStore,
    [string]$SigningKeyAlias,
    [string]$SigningCertSha256,
    [string]$SdkRoot = $env:ANDROID_HOME,
    [string]$JavaHome = $env:JAVA_HOME,
    [string]$NdkVersion = '27.2.12479018',
    [ValidateSet('arm64-v8a','x86_64')]
    [string[]]$Abi = @('arm64-v8a','x86_64')
)
$ErrorActionPreference='Stop'
$Channel = $Channel.ToLowerInvariant()
if ($Unsigned -and (!$OutputDirectory -or $SigningProfile -or $SigningKeyStore -or $SigningKeyAlias -or $SigningCertSha256)) {
    throw 'Unsigned packaging requires a separate output directory and no signing arguments.'
}
if (!$Abi.Count -or @($Abi | Sort-Object -Unique).Count -ne $Abi.Count) {
    throw 'Specify at least one ABI, without duplicates.'
}
if (!$JavaHome -or !$SdkRoot) { throw 'Set JAVA_HOME to JDK 17+ and ANDROID_HOME to the Android SDK.' }
$JavaHome = (Resolve-Path -LiteralPath $JavaHome).Path
$compiler = Join-Path $JavaHome 'bin/javac.exe'
$versionText = (& $compiler -version 2>&1 | Out-String).Trim()
if ($LASTEXITCODE -or $versionText -notmatch '(?m)^javac (\d+)' -or [int]$Matches[1] -lt 17) {
    throw "Android packaging requires JDK 17 or newer. JAVA_HOME selected $versionText"
}
Write-Host "Android compiler: $versionText"
$root = (Resolve-Path "$PSScriptRoot/..").Path
if (!$OutputDirectory) { $OutputDirectory = Join-Path $root 'dist' }
$OutputDirectory = [IO.Path]::GetFullPath($OutputDirectory, $PWD.Path)
$tools = Join-Path $SdkRoot 'build-tools/35.0.1'
$ndk = (Resolve-Path "$SdkRoot/ndk/$NdkVersion/toolchains/llvm/prebuilt/windows-x86_64/bin").Path.Replace('\','/')
$ndkRoot = (Resolve-Path "$SdkRoot/ndk/$NdkVersion").Path.Replace('\','/')
. "$root/packaging/android/signing.ps1"
function Invoke-AndroidTool([string]$File, [string[]]$Arguments) {
    & $File @Arguments
    if ($LASTEXITCODE) {throw "Android build failed ($LASTEXITCODE) in $File"}
}
function Build-NativeLibrary([string]$Target, [string]$Folder) {
    $triple=$Target.Replace('-','_')
    $clang="$ndk/$Target"+"28-clang.cmd"
    $variables=@{
        "CC_$triple"=$clang
        "CXX_$triple"="$ndk/$Target"+"28-clang++.cmd"
        "CXXSTDLIB_$triple"="c++_static"
        "ANDROID_NDK_ROOT"=$ndkRoot
        "ANDROID_NDK"=$ndkRoot
        "CMAKE_GENERATOR"="Ninja"
        "CMAKE_TOOLCHAIN_FILE"="$ndkRoot/build/cmake/android.toolchain.cmake"
        "AR_$triple"="$ndk/llvm-ar.exe"
        "CARGO_TARGET_$($triple.ToUpperInvariant())_LINKER"=$clang
    }
    $previous=@{}
    try {
        foreach ($key in $variables.Keys) {
            $previous[$key]=[Environment]::GetEnvironmentVariable($key)
            [Environment]::SetEnvironmentVariable($key,$variables[$key])
        }
        $argsBuild=@('+1.95.0-x86_64-pc-windows-msvc','rustc','--release','--lib','--locked','-p','pc-manager-android','--target',$Target)
        # OpenH264 is linked statically. Reject missing C++ ABI symbols at link
        # time instead of letting NativeActivity fail while loading the library.
        $argsBuild+=@('--','-C','link-arg=-Wl,-z,max-page-size=16384,-z,defs',
                     '-C','link-arg=-lc++_static','-C','link-arg=-lc++abi','-C','link-arg=-lunwind')
        Invoke-AndroidTool cargo $argsBuild
        $out = Join-Path $work "lib/$Folder"
        [IO.Directory]::CreateDirectory($out) | Out-Null
        $name = 'libpc_manager_android.so'
        Invoke-AndroidTool "$ndk/llvm-strip.exe" @('--strip-unneeded',"-o","$out/$name","$root/target/$Target/release/$name")
        $segments = & "$ndk/llvm-readelf.exe" --program-headers --wide "$out/$name" | Select-String '^\s*LOAD\s'
        if ($LASTEXITCODE -or !$segments -or ($segments | Where-Object { $_.Line -notmatch '0x4000\s*$' })) {
            throw "Invalid ELF page alignment for $Folder"
        }
    } finally {
        foreach($key in $previous.Keys){[Environment]::SetEnvironmentVariable($key,$previous[$key])}
    }
}
$work = [IO.Directory]::CreateTempSubdirectory('pc-manager-apk-').FullName
$originalPath=$env:PATH
$originalTarget=$env:CARGO_TARGET_DIR
$pushed = $false
$prefix = 'PC_MANAGER_ANDROID_' + $Channel.ToUpperInvariant() + '_'
$private = @{}
foreach ($variant in 'NIGHTLY','STABLE') {
    foreach ($suffix in 'STORE_PASSWORD','KEY_PASSWORD','SIGNING_KEY') {
        $key = "PC_MANAGER_ANDROID_${variant}_$suffix"
        $private[$key] = [Environment]::GetEnvironmentVariable($key)
    }
}
try {
    foreach ($key in $private.Keys) { [Environment]::SetEnvironmentVariable($key, $null) }
    if (!$Unsigned) {
        if (!$SigningProfile) { $SigningProfile = [Environment]::GetEnvironmentVariable($prefix+'SIGNING_PROFILE') }
        if (!$SigningKeyStore) { $SigningKeyStore = [Environment]::GetEnvironmentVariable($prefix+'KEYSTORE') }
        if (!$SigningKeyAlias) { $SigningKeyAlias = [Environment]::GetEnvironmentVariable($prefix+'KEY_ALIAS') }
        if (!$SigningCertSha256) { $SigningCertSha256 = [Environment]::GetEnvironmentVariable($prefix+'CERT_SHA256') }
        $storePassword = $private[$prefix+'STORE_PASSWORD']
        $keyPassword = $private[$prefix+'KEY_PASSWORD']
        $explicit = $SigningKeyStore -or $SigningKeyAlias -or $SigningCertSha256 -or $storePassword -or $keyPassword
        if (!$SigningProfile -and !$explicit -and !$env:CI) {
            $local = "$env:LOCALAPPDATA/Koba Production/Signing/PCManager-$Channel.signing.json"
            if (Test-Path -LiteralPath $local) { $SigningProfile = $local }
        }
        if ($SigningProfile) {
            if ($explicit) { throw 'Choose either a local signing profile or explicit signing parameters.' }
            $parameters = Read-AndroidSigningProfile $SigningProfile $Channel
        } else {
            $parameters = @{
                Store=$SigningKeyStore
                KeyAlias=$SigningKeyAlias
                Fingerprint=$SigningCertSha256
                StorePassword=$storePassword
                KeyPassword=$keyPassword
            }
        }
        $signing = Resolve-AndroidSigner -JavaHome $JavaHome @parameters
    }
    Push-Location $root
    $pushed = $true
    $cmake=Get-Item 'C:/Program Files*/Microsoft Visual Studio/*/*/Common7/IDE/CommonExtensions/Microsoft/CMake' -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($cmake){$env:PATH="$($cmake.FullName)/CMake/bin;$($cmake.FullName)/Ninja;$env:PATH"}
    $env:PATH="$JavaHome/bin;$ndk;$env:PATH"
    $env:CARGO_TARGET_DIR="$root/target"
    $id=(python tools/git-version.py --source . --component android --channel $Channel | ConvertFrom-Json).identity
    if (!$id.version) {throw 'Cannot determine Git version'}
    if ($env:GITHUB_ACTIONS -and ($id.dirty -or $id.commit -cne $env:GITHUB_SHA)) {
        throw 'Android build must match the clean workflow checkout.'
    }
    $code = Get-AndroidVersionCode $id.version
    [IO.Directory]::CreateDirectory("$work/res/drawable-nodpi") | Out-Null
    [IO.Directory]::CreateDirectory($OutputDirectory) | Out-Null
    Copy-Item -LiteralPath 'packaging/android/icon.png' -Destination "$work/res/drawable-nodpi/pc_manager.png"
    $template=Get-Content 'packaging/android/AndroidManifest.xml' -Raw
    $package = Get-AndroidPackageName $Channel
    $label = 'Koba PC Manager'
    if ($Channel -eq 'nightly') { $label += ' Nightly' }
    $manifest = $template.Replace('@PACKAGE@',$package).Replace('@LABEL@',$label)
    [IO.File]::WriteAllText("$work/AndroidManifest.xml",$manifest.Replace('@VERSION_CODE@',"$code").Replace('@VERSION_NAME@',$id.version))
    $targets=@{'arm64-v8a'='aarch64-linux-android'; 'x86_64'='x86_64-linux-android'}
    foreach ($arch in $Abi){Build-NativeLibrary $targets[$arch] $arch}
    $target=$targets[$Abi[0]]
    & cargo +1.95.0-x86_64-pc-windows-msvc metadata --locked --format-version 1 --filter-platform $target |
        Set-Content -LiteralPath "$work/metadata.json" -Encoding utf8NoBOM
    if ($LASTEXITCODE) {throw 'Android dependency resolution failed'}
    [IO.Directory]::CreateDirectory("$work/assets") | Out-Null
    Invoke-AndroidTool python @('tools/package-rust-notices.py',"$work/metadata.json","$work/assets/third-party-notices.txt",'pc-manager-android')
    $platform="$SdkRoot/platforms/android-35/android.jar"
    Copy-Item -Path "$root/packaging/android/res/*" -Destination "$work/res" -Recurse -Force
    $generated="$work/generated"
    [void][IO.Directory]::CreateDirectory($generated)
    Invoke-AndroidTool "$tools/aapt.exe" @('package','-f','-M',"$work/AndroidManifest.xml",'-S',"$work/res",'-A',"$work/assets",'-I',$platform,'-J',$generated,'--custom-package','com.kobaproduction.remote','-F',"$work/unsigned.apk")
    $classes="$work/classes"
    [void][IO.Directory]::CreateDirectory($classes)
    $sources=@(Get-ChildItem "$root/packaging/android/java" -Recurse -Filter '*.java' -File | ForEach-Object FullName)
    $sources+=@(Get-ChildItem -LiteralPath $generated -Recurse -Filter 'R.java' -File | ForEach-Object FullName)
    Invoke-AndroidTool $compiler (@('--release','17','-encoding','UTF-8','-classpath',$platform,'-d',$classes)+$sources)
    [IO.Compression.ZipFile]::CreateFromDirectory($classes,"$work/client.jar")
    Invoke-AndroidTool "$JavaHome/bin/java.exe" @('-cp',"$tools/lib/d8.jar",'com.android.tools.r8.D8','--min-api','28','--lib',$platform,'--output',$work,"$work/client.jar")
    Set-Location $work
    Invoke-AndroidTool "$tools/aapt.exe" @('add','unsigned.apk','classes.dex')
    foreach ($arch in $Abi){Invoke-AndroidTool "$tools/aapt.exe" @('add','unsigned.apk',"lib/$arch/libpc_manager_android.so")}
    Invoke-AndroidTool "$tools/zipalign.exe" @('-P','16','-f','4','unsigned.apk','aligned.apk')
    if ($Unsigned) {
        [IO.File]::Copy("$work/aligned.apk", "$OutputDirectory/unsigned.apk", $true)
    } else {
        Complete-AndroidPackage $JavaHome $tools "$work/aligned.apk" $OutputDirectory $signing $id $Abi
    }
} finally {
    $env:PATH=$originalPath
    $env:CARGO_TARGET_DIR=$originalTarget
    if ($pushed) { Pop-Location }
    foreach ($key in $private.Keys) { [Environment]::SetEnvironmentVariable($key, $private[$key]) }
    $temp = [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetTempPath())
    if ((Split-Path $work) -eq $temp -and (Split-Path $work -Leaf) -like 'pc-manager-apk-*') {
        Remove-Item -LiteralPath $work -Recurse -Force
    }
}
