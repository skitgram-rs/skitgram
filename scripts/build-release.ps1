# Run from Windows PowerShell or PowerShell 7. Build the current checkout as-is.
[CmdletBinding()]
param(
    [switch]$AndroidOnly,
    [switch]$AnimatedTgs,
    [switch]$CheckOnly,
    [ValidateRange(1,9999)][int]$BuildNumber,
    [string]$OutputDir
)

$ErrorActionPreference = 'Stop'
if (!$OutputDir) { $OutputDir = Join-Path (Split-Path -Parent $PSScriptRoot) 'outputs\release' }
$config = Join-Path $PSScriptRoot 'build-release.local.json'
$localBuild = if (Test-Path -LiteralPath $config) { Get-Content -LiteralPath $config -Raw | ConvertFrom-Json } else { @{} }

# The packagers require PS7. Let the usual Windows 5.1 console start it.
if ($PSVersionTable.PSVersion.Major -lt 7) {
    if ($PSVersionTable.PSEdition -eq 'Core') { throw 'PowerShell 7 or newer is required.' }
    $shell = (Get-Command pwsh.exe -ErrorAction SilentlyContinue).Source
    if (!$shell) { $shell = $localBuild.PowerShell }
    if (!$shell -or !(Test-Path -LiteralPath $shell)) { throw 'Install PowerShell 7 or set PowerShell in build-release.local.json.' }
    $options = @()
    if ($AndroidOnly) { $options += '-AndroidOnly' }
    if ($AnimatedTgs) { $options += '-AnimatedTgs' }
    if ($CheckOnly) { $options += '-CheckOnly' }
    if ($BuildNumber) { $options += @('-BuildNumber',[string]$BuildNumber) }
    & $shell -NoProfile -File $PSCommandPath -OutputDir $OutputDir @options
    if ($LASTEXITCODE) { throw "Release failed ($LASTEXITCODE)" }
    return
}
if (!$IsWindows) { throw 'The combined release requires Windows x64.' }

function Select-ReleaseValue {
    foreach ($value in $args) { if ($value) { return $value } }
}

function Require-ReleaseFile([string]$Path) {
    if (!(Test-Path -LiteralPath $Path -PathType Leaf)) { throw "Missing release prerequisite: $Path" }
}

$root = Split-Path -Parent $PSScriptRoot
$destination = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDir)
$shell = Join-Path $PSHOME 'pwsh.exe'
$saved = @{}
foreach ($key in 'PATH','JAVA_HOME','RUSTUP_TOOLCHAIN','CARGO_BUILD_JOBS','ANDROID_BUILD_TOOLS_VERSION','LIB','INCLUDE') {
    $saved[$key] = [Environment]::GetEnvironmentVariable($key)
}
Push-Location -LiteralPath $root
try {
    $sdk = Select-ReleaseValue $localBuild.Sdk $env:ANDROID_HOME $env:ANDROID_SDK_ROOT
    if (!$sdk) { throw 'Set ANDROID_HOME or Sdk in build-release.local.json.' }
    $ndk = Select-ReleaseValue $localBuild.Ndk $env:ANDROID_NDK_HOME $env:ANDROID_NDK "$sdk\android-ndk-r28c"
    $env:JAVA_HOME = Select-ReleaseValue $localBuild.JavaHome $env:JAVA_HOME
    if (!$env:JAVA_HOME) { throw 'Set JAVA_HOME or JavaHome in build-release.local.json.' }
    $android = Select-ReleaseValue $localBuild.AndroidTarget $env:CARGO_TARGET_DIR "$root\target"
    $windows = Select-ReleaseValue $localBuild.WindowsTarget $env:CARGO_TARGET_DIR "$root\target"
    $env:RUSTUP_TOOLCHAIN = 'stable-x86_64-pc-windows-msvc'
    $env:ANDROID_BUILD_TOOLS_VERSION = '35.0.0'
    $env:CARGO_BUILD_JOBS = Select-ReleaseValue $env:CARGO_BUILD_JOBS '4'
    $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:JAVA_HOME\bin;$env:PATH"

    # Optional explicit MSVC paths for shells without a developer environment.
    if ($localBuild.Msvc) {
        $vc = $localBuild.Msvc
        $kit = $localBuild.WindowsKit
        $v = $localBuild.WindowsKitVersion
        Require-ReleaseFile "$vc\bin\Hostx64\x64\link.exe"
        Require-ReleaseFile "$kit\Lib\$v\um\x64\kernel32.lib"
        $env:PATH = "$vc\bin\Hostx64\x64;$kit\bin\$v\x64;$env:PATH"
        $env:LIB = "$vc\lib\x64;$kit\Lib\$v\um\x64;$kit\Lib\$v\ucrt\x64"
        $env:INCLUDE = "$vc\include;$kit\Include\$v\ucrt;$kit\Include\$v\shared;$kit\Include\$v\um;$kit\Include\$v\winrt"
    }
    Require-ReleaseFile '.secrets'
    Require-ReleaseFile 'target\tdlib\lib\libtdjson.so'
    if (!$AndroidOnly) {
        foreach ($dll in 'tdjson.dll','libcrypto-3-x64.dll','libssl-3-x64.dll','legacy.dll','zlib1.dll') {
            Require-ReleaseFile "target\tdlib\bin\$dll"
        }
    }
    foreach ($tool in 'java.exe','javac.exe','keytool.exe') { Require-ReleaseFile "$env:JAVA_HOME\bin\$tool" }
    Require-ReleaseFile "$sdk\platforms\android-35\android.jar"
    foreach ($tool in 'aapt2.exe','zipalign.exe','lib\apksigner.jar','lib\d8.jar') {
        Require-ReleaseFile "$sdk\build-tools\35.0.0\$tool"
    }
    Require-ReleaseFile "$ndk\toolchains\llvm\prebuilt\windows-x86_64\bin\clang.exe"
    if ($AnimatedTgs) {
        if (!$AndroidOnly) {
            . "$PSScriptRoot\rlottie-windows-notices.ps1"
            $null = Get-SkitGramWindowsTgsAssets
        }
        if (!$env:SKITGRAM_RLOTTIE_NATIVE_DIR) { throw 'Set SKITGRAM_RLOTTIE_NATIVE_DIR to the offline pinned build.' }
        $assets = Join-Path $env:SKITGRAM_RLOTTIE_NATIVE_DIR 'aarch64-linux-android'
        foreach ($file in 'librlottie.a','rlottie-notices\COPYING','rlottie-notices\AUTHORS') {
            Require-ReleaseFile (Join-Path $assets $file)
        }
        if (@(Get-ChildItem -LiteralPath (Join-Path $assets 'rlottie-notices\licenses') -File -Filter 'COPYING.*').Count -eq 0) {
            throw 'rlottie license notices not found'
        }
    }
    $key = "$env:LOCALAPPDATA\SkitGram\public-beta.p12"
    if ((Test-Path -LiteralPath $key) -ne (Test-Path -LiteralPath "$key.xml")) {
        throw 'Restore the matching Public keystore and .p12.xml before signing.'
    }
    $targets = rustup target list --installed --toolchain $env:RUSTUP_TOOLCHAIN
    if ($LASTEXITCODE -or $targets -notcontains 'aarch64-linux-android') {
        throw 'Run rustup target add aarch64-linux-android --toolchain stable-x86_64-pc-windows-msvc'
    }
    $meta = cargo metadata --format-version 1 --no-deps --locked
    if ($LASTEXITCODE) { throw 'Cannot read Cargo metadata.' }
    $version = (($meta | ConvertFrom-Json).packages | Where-Object name -eq 'telegram-rust-desktop').version
    if (!$version) { throw 'Missing SkitGram version.' }
    . "$PSScriptRoot\release-version.ps1"
    if ((Get-SkitGramVersion $root) -ne $version) { throw 'Cargo metadata version mismatch.' }
    Write-Host "SkitGram $version -> $destination"
    Write-Host "Android SDK $sdk, NDK $ndk"
    if ($CheckOnly) { return }
    $release = Get-SkitGramRelease $root $BuildNumber
    $name = "SkitGram-$($release.Label)-Public"
    Write-Host "Packaging $name (Android versionCode $($release.AndroidCode))"

    # Use isolated processes so Android's linker settings cannot affect Windows.
    $files = [ordered]@{}
    if (!$AndroidOnly) {
        $windowsArgs = @('-PublicClient','-Target',$windows,'-BuildNumber',[string]$release.Number)
        if ($AnimatedTgs) { $windowsArgs += '-AnimatedTgs' }
        & $shell -NoProfile -File "$PSScriptRoot\package-private.ps1" @windowsArgs
        if ($LASTEXITCODE) { throw 'Windows packaging or smoke tests failed.' }
        $files['Portable.exe'] = "$windows\SkitGram-Public-Portable.exe"
        $files['Windows-x64.zip'] = "$windows\SkitGram-Public-Windows-x64.zip"
    }
    $androidArgs = @('-PublicClient','-Sdk',$sdk,'-Ndk',$ndk,'-Target',$android,'-BuildNumber',[string]$release.Number)
    if ($AnimatedTgs) { $androidArgs += '-AnimatedTgs' }
    & $shell -NoProfile -File "$root\android\build.ps1" @androidArgs
    if ($LASTEXITCODE) { throw 'APK build or signature verification failed.' }
    $files['arm64.apk'] = "$android\apk\SkitGram-Public-arm64.apk"

    # Only update the release folder after all requested builds have passed.
    foreach ($path in $files.Values) { Require-ReleaseFile $path }
    [IO.Directory]::CreateDirectory($destination) | Out-Null
    foreach ($suffix in $files.Keys) {
        $file = Join-Path $destination "$name-$suffix"
        Copy-Item -LiteralPath $files[$suffix] -Destination $file -Force
        if ((Get-FileHash -LiteralPath $file).Hash -ne (Get-FileHash -LiteralPath $files[$suffix]).Hash) {
            throw "Release copy mismatch: $file"
        }
        Get-Item -LiteralPath $file
    }
} finally {
    Pop-Location
    foreach ($key in $saved.Keys) { [Environment]::SetEnvironmentVariable($key, $saved[$key]) }
}
