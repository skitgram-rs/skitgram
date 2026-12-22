# Windows / PowerShell 7. Local test signing only.
param(
    [string]$Sdk = $env:ANDROID_HOME,
    [string]$Ndk = $env:ANDROID_NDK_HOME,
    [switch]$GlassLab,
    [switch]$Tdlib,
    [switch]$PrivateClient,
    [switch]$PublicClient,
    [switch]$AnimatedTgs,
    [ValidateRange(1,9999)][int]$BuildNumber,
    [string]$Target = $env:CARGO_TARGET_DIR,
    [switch]$RequireExistingSigningIdentity,
    [switch]$Preview
)
$ErrorActionPreference = 'Stop'
if (!$Sdk -or !$Ndk) { throw 'Set ANDROID_HOME and ANDROID_NDK_HOME' }
function Assert-ExistingPublicSigningIdentity([string]$Key, [string]$Sidecar) {
    foreach ($path in @($Key,$Sidecar)) {
        $item = Get-Item -LiteralPath $path -Force -ErrorAction SilentlyContinue
        if ($null -eq $item -or $item.PSIsContainer -or
            ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $item.Length -le 0) {
            throw 'Existing Public signing identity unavailable. Refusing to create a different identity.'
        }
    }
}
$requiredPublicKey = $null
if ($RequireExistingSigningIdentity) {
    if (!$PublicClient -or $PrivateClient -or $GlassLab) { throw 'RequireExistingSigningIdentity is only for PublicClient.' }
    if ([string]::IsNullOrWhiteSpace($env:LOCALAPPDATA) -or
        !([IO.Path]::IsPathFullyQualified($env:LOCALAPPDATA))) { throw 'LOCALAPPDATA must be an absolute operator path.' }
    $requiredPublicKey = Join-Path $env:LOCALAPPDATA 'SkitGram\public-beta.p12'
    Assert-ExistingPublicSigningIdentity $requiredPublicKey "$requiredPublicKey.xml"
}
$project = Split-Path $PSScriptRoot
. "$project\scripts\release-version.ps1"
$release = Get-SkitGramRelease $project $BuildNumber
Write-Host "Android $($release.Label), versionCode $($release.AndroidCode)"
if (!$Target) { $Target = Join-Path $project 'target' }
$env:CARGO_TARGET_DIR = [IO.Path]::GetFullPath($Target)
$env:ANDROID_HOME = $env:ANDROID_SDK_ROOT = $Sdk
$env:ANDROID_NDK_HOME = $env:ANDROID_NDK = $Ndk
$llvm = "$Ndk\toolchains\llvm\prebuilt\windows-x86_64"
$tools = "$Sdk\build-tools\35.0.0"
$rlottie = $null
$rlottieNotices = $null
if ($AnimatedTgs) {
    if (!$env:SKITGRAM_RLOTTIE_NATIVE_DIR -or $GlassLab -or !($PublicClient -or $PrivateClient)) {
        throw 'AnimatedTgs requires PublicClient or PrivateClient and a prebuilt SKITGRAM_RLOTTIE_NATIVE_DIR. Use prepare-rlottie.ps1 offline.'
    }
    $nativeAssets = Join-Path $env:SKITGRAM_RLOTTIE_NATIVE_DIR 'aarch64-linux-android'
    $rlottie = Join-Path $nativeAssets 'librlottie.a'
    $rlottieNotices = Join-Path $nativeAssets 'rlottie-notices'
    foreach ($path in @($rlottie, "$rlottieNotices\COPYING", "$rlottieNotices\AUTHORS",
            "$llvm\sysroot\usr\lib\aarch64-linux-android\libc++_static.a",
            "$llvm\sysroot\usr\lib\aarch64-linux-android\libc++abi.a")) {
        if (!(Test-Path -LiteralPath $path -PathType Leaf)) { throw "Missing animated-tgs prerequisite: $path" }
    }
    $rlottieLicenseFiles = @(Get-ChildItem -LiteralPath "$rlottieNotices\licenses" -File -Filter 'COPYING.*')
    if ($rlottieLicenseFiles.Count -eq 0) { throw 'rlottie bundled license notices are missing' }
}
$env:PATH = "$llvm\bin;$env:JAVA_HOME\bin;$env:PATH"
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = "$llvm\bin\clang.exe"
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS = '-C link-arg=--target=aarch64-linux-android26 -C link-arg=-Wl,-z,max-page-size=16384'
$env:CC_aarch64_linux_android = "$llvm\bin\clang.exe"
$env:CFLAGS_aarch64_linux_android = '--target=aarch64-linux-android26'
$env:AR_aarch64_linux_android = "$llvm\bin\llvm-ar.exe"
function Invoke-BuildTool($Tool) {
    & $Tool @args
    if ($LASTEXITCODE -ne 0) { throw "$Tool failed ($LASTEXITCODE)" }
}
$profile = if ($Preview) { 'preview' } else { 'release' }
$out = if ($Preview) { "$env:CARGO_TARGET_DIR\apk-preview" } else { "$env:CARGO_TARGET_DIR\apk" }
New-Item -ItemType Directory -Force $out | Out-Null
Push-Location $project
try {
    $features = @()
    if ($GlassLab) {
        if ($PublicClient -or $PrivateClient -or $Tdlib) { throw 'GlassLab is an offline-only build' }
        $features = @('--features', 'glass-lab')
    }
    if ($PublicClient -and $PrivateClient) { throw 'Choose one edition' }
    if ($PublicClient -or $PrivateClient) { $Tdlib = $true }
    if ($Tdlib) {
        $features = @('--features', 'tdlib')
        if ($PrivateClient) { $features[1] = 'private-client' }
        if ($PublicClient) { $features[1] = 'public-client' }
        $native = "$project/target/tdlib/lib/libtdjson.so"
        if (!(Test-Path $native)) { throw "Run scripts/fetch-tdlib.ps1 first" }
    }
    $cargoOptions = @()
    # Optional for memory-constrained builds. Split just the application
    # (including generated Slint code), keeping the dependency cache intact.
    if (!$Preview -and $env:SKITGRAM_ANDROID_CODEGEN_UNITS) {
        $units = [int]$env:SKITGRAM_ANDROID_CODEGEN_UNITS
        if ($units -lt 1 -or $units -gt 256) { throw 'Invalid SKITGRAM_ANDROID_CODEGEN_UNITS (1..256)' }
        $cargoOptions += @('--config', "profile.release.package.telegram-rust-desktop.codegen-units=$units")
    }
    if ($AnimatedTgs) {
        $objects = @(Invoke-BuildTool "$llvm\bin\llvm-readelf.exe" -h $rlottie |
            Select-String '\bMachine:')
        if ($objects.Count -eq 0 -or @($objects | Where-Object { $_.Line -notmatch 'Machine:\s+AArch64\s*$' }).Count -ne 0) {
            throw 'rlottie archive is not exclusively Android AArch64'
        }
        $features[1] += ',animated-tgs'
        $cargoOptions += '--offline'
    }
    Invoke-BuildTool cargo rustc --locked --lib --crate-type cdylib --profile $profile --target aarch64-linux-android @cargoOptions @features
    $lib = "$env:CARGO_TARGET_DIR\aarch64-linux-android\$profile\libskitgram_core.so"
    $elf = Invoke-BuildTool "$llvm\bin\llvm-readelf.exe" --dyn-syms --dynamic --wide $lib
    if (!($elf -match 'GLOBAL.*DEFAULT\s+\d+\s+ANativeActivity_onCreate')) { throw 'Missing NativeActivity entry point' }
    # An APK shared library must use the process's initialized system Bionic.
    # Fail before packaging or signing if the linker picked static libc.
    if (!($elf -match '\(NEEDED\).*\[libc\.so\]')) {
        throw 'Android native linker selected no shared Bionic libc.so; inspect the native search paths.'
    }
    $aux = @($elf -match '^\s*\d+:.*\s(?:getauxval|__bionic_getauxval)(?:[@\s]|$)')
    $systemAux = '\bUND\s+getauxval@LIBC(?:_[A-Za-z0-9_]+)?(?:\s|$)'
    if (($aux -and @($aux -notmatch $systemAux).Count -gt 0) -or ($AnimatedTgs -and !($aux -match $systemAux))) {
        throw 'Android native library must resolve the CPU feature getauxval probe from shared Bionic.'
    }
    Invoke-BuildTool "$tools\aapt2.exe" compile --dir "$PSScriptRoot\res" -o "$out\res.zip"
    $manifest="$PSScriptRoot\AndroidManifest.xml"
    if ($GlassLab) { $manifest="$PSScriptRoot\GlassLab.xml" }
    if ($PublicClient) {
        $xml=(Get-Content -Raw $manifest).Replace('package="app.skitgram.demo"','package="app.skitgram.publicbeta"').Replace('app.skitgram.demo.photo','app.skitgram.publicbeta.photo').Replace('android:name=".SkitActivity"','android:name="app.skitgram.demo.SkitActivity"').Replace('android:label="SkitGram"','android:label="SkitGram Public"')
        $manifest="$out\AndroidManifest.xml"
        Set-Content -LiteralPath $manifest -Value $xml -Encoding utf8
    }
    Invoke-BuildTool "$tools\aapt2.exe" link -I "$Sdk\platforms\android-35\android.jar" --manifest $manifest --version-name $release.Version --version-code $release.AndroidCode -o "$out\base.apk" "$out\res.zip"
    $libs = @($lib)
    if ($Tdlib) { $libs += $native }
    if ($elf -match 'NEEDED.*libc\+\+_shared.so') {
        Invoke-BuildTool "$llvm\bin\llvm-strip.exe" --strip-unneeded -o "$out\libc++_shared.so" "$llvm\sysroot\usr\lib\aarch64-linux-android\libc++_shared.so"
        $libs += "$out\libc++_shared.so"
    }
    $jar = "$Sdk\platforms\android-35\android.jar"
    # Do not let stale inner classes from a previous build reach classes.dex.
    $classesRoot = Join-Path $out ('javac-' + [guid]::NewGuid().ToString('N'))
    $fresh = New-Item -ItemType Directory -Path $classesRoot
    try {
        Invoke-BuildTool javac -encoding UTF-8 --release 8 -classpath $jar -d $fresh.FullName "$PSScriptRoot\SkitActivity.java" "$PSScriptRoot\MediaHub.java" "$PSScriptRoot\NativeNotices.java" "$PSScriptRoot\NoticeTickets.java" "$PSScriptRoot\NoticeActionReceiver.java"
        $classes = Get-ChildItem -LiteralPath "$classesRoot\app\skitgram\demo" -Filter '*.class' -File | ForEach-Object FullName
        Invoke-BuildTool java -cp "$tools\lib\d8.jar" com.android.tools.r8.D8 --min-api 26 --lib $jar --output $out @classes
    } finally {
        if ($fresh.Parent.FullName -eq (Get-Item -LiteralPath $out).FullName -and $fresh.Name -match '^javac-[a-f0-9]{32}$') {
            Remove-Item -LiteralPath $fresh.FullName -Recurse -Force
        }
    }
    $zip = [IO.Compression.ZipFile]::Open("$out\base.apk", 'Update')
    try {
        [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip,"$project/ui/emoji/Emoji-LICENSE.txt","assets/Emoji-LICENSE.txt") | Out-Null
        [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip,"$out/classes.dex","classes.dex") | Out-Null
        [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip,"$project/ui/fonts/OFL.txt","assets/Inter-OFL.txt") | Out-Null
        if ($AnimatedTgs) {
            foreach ($name in 'COPYING','AUTHORS') {
                [IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                    $zip, (Join-Path $rlottieNotices $name), "assets/rlottie-notices/$name") | Out-Null
            }
            foreach ($notice in $rlottieLicenseFiles) {
                [IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                    $zip, $notice.FullName, ("assets/rlottie-notices/licenses/" + $notice.Name)) | Out-Null
            }
            $entry = $zip.CreateEntry('assets/rlottie-notices/SOURCE.txt')
            $writer = [IO.StreamWriter]::new($entry.Open(), [Text.UTF8Encoding]::new($false))
            try {
                $writer.WriteLine('rlottie - Samsung, pinned source required by scripts/prepare-rlottie.ps1')
                $writer.WriteLine('Source: https://github.com/Samsung/rlottie/tree/ea06d2f29ba01b8d06c00a838d107f5e484ae59b')
                $writer.WriteLine('Source archive SHA-256: A89E071A3455CCBF8F61AF67AAD0657259AE9AABDF3AFE3A0670954370CDD37A')
                $writer.WriteLine('ABI: arm64-v8a (aarch64-linux-android), API 26, static')
                $writer.WriteLine('Bundled static archive SHA-256: ' + (Get-FileHash -Algorithm SHA256 -LiteralPath $rlottie).Hash)
            } finally { $writer.Dispose() }
        }
        foreach ($file in $libs) {
            [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip,$file,"lib/arm64-v8a/$(Split-Path $file -Leaf)") | Out-Null
        }
    } finally { $zip.Dispose() }
    Invoke-BuildTool "$tools\zipalign.exe" -f -P 16 4 "$out\base.apk" "$out\aligned.apk"
    # Keep both the keystore and its per-user DPAPI secret outside the repository.
    $identity = if ($PublicClient) { 'public-beta' } else { 'demo' }
    $key = if ($RequireExistingSigningIdentity) { $requiredPublicKey } else { Join-Path $env:LOCALAPPDATA "SkitGram\$identity.p12" }
    $secret = "$key.xml"
    $apk = if ($GlassLab) { "$out\SkitGram-GlassLab.apk" } elseif ($PublicClient) { "$out\SkitGram-Public-arm64.apk" } elseif ($PrivateClient) { "$out\SkitGram-Private-arm64.apk" } else { "$out\SkitGram-arm64.apk" }
    $oldSign = $env:SKITGRAM_SIGN
    try {
        if (!(Test-Path -LiteralPath $key)) {
            if ($RequireExistingSigningIdentity -or (Test-Path -LiteralPath $secret)) { throw "Keystore missing. Restore $key before building an update." }
            New-Item -ItemType Directory -Force (Split-Path $key) | Out-Null
            $env:SKITGRAM_SIGN = [Convert]::ToBase64String([Security.Cryptography.RandomNumberGenerator]::GetBytes(32))
            ConvertTo-SecureString $env:SKITGRAM_SIGN -AsPlainText -Force | Export-Clixml -LiteralPath $secret -NoClobber
            $aliasName = if ($PublicClient) { 'publicbeta' } else { 'demo' }
            $subject = if ($PublicClient) { 'CN=SkitGram Public Beta' } else { 'CN=SkitGram Local Demo' }
            Invoke-BuildTool keytool -genkeypair -keystore $key -storetype PKCS12 '-storepass:env' SKITGRAM_SIGN -alias $aliasName -keyalg RSA -keysize 3072 -validity 12000 -dname $subject
        } elseif (!(Test-Path -LiteralPath $secret)) {
            throw "Restore the local DPAPI file $secret for your existing signing key."
        } else {
            $env:SKITGRAM_SIGN = [Net.NetworkCredential]::new('',(Import-Clixml -LiteralPath $secret)).Password
        }
        if ($RequireExistingSigningIdentity) { Assert-ExistingPublicSigningIdentity $key $secret }
        Invoke-BuildTool java -jar "$tools\lib\apksigner.jar" sign --ks $key --ks-pass 'env:SKITGRAM_SIGN' --v4-signing-enabled false --out $apk "$out\aligned.apk"
    } finally { $env:SKITGRAM_SIGN = $oldSign }
    Invoke-BuildTool java -jar "$tools\lib\apksigner.jar" verify --verbose $apk
    Invoke-BuildTool "$tools\zipalign.exe" -c -P 16 4 $apk
    $badging = & "$tools\aapt2.exe" dump badging $apk
    $packageLine = @($badging -like 'package:*')[0]
    if ($LASTEXITCODE -or !$packageLine -or !$packageLine.Contains("versionCode='$($release.AndroidCode)'") -or !$packageLine.Contains("versionName='$($release.Version)'")) {
        throw "Signed APK version mismatch: $packageLine"
    }
    Get-Item $apk
} finally { Pop-Location }
