# Windows / PowerShell 7. Local test signing only.
param(
    [string]$Sdk = $env:ANDROID_HOME,
    [string]$Ndk = $env:ANDROID_NDK_HOME,
    [switch]$GlassLab,
    [switch]$Tdlib,
    [switch]$PrivateClient,
    [switch]$PublicClient,
    [string]$Target = $env:CARGO_TARGET_DIR
)
$ErrorActionPreference = 'Stop'
if (!$Sdk -or !$Ndk) { throw 'Set ANDROID_HOME and ANDROID_NDK_HOME' }
$project = Split-Path $PSScriptRoot
if (!$Target) { $Target = Join-Path $project 'target' }
$env:CARGO_TARGET_DIR = [IO.Path]::GetFullPath($Target)
$env:ANDROID_HOME = $env:ANDROID_SDK_ROOT = $Sdk
$env:ANDROID_NDK_HOME = $env:ANDROID_NDK = $Ndk
$llvm = "$Ndk\toolchains\llvm\prebuilt\windows-x86_64"
$tools = "$Sdk\build-tools\35.0.0"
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
$out = "$env:CARGO_TARGET_DIR\apk"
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
    Invoke-BuildTool cargo build --locked --lib --release --target aarch64-linux-android @features
    $lib = "$env:CARGO_TARGET_DIR\aarch64-linux-android\release\libskitgram_core.so"
    $elf = Invoke-BuildTool "$llvm\bin\llvm-readelf.exe" --dyn-syms --dynamic --wide $lib
    if (!($elf -match 'GLOBAL.*DEFAULT\s+\d+\s+ANativeActivity_onCreate')) { throw 'Missing NativeActivity entry point' }
    Invoke-BuildTool "$tools\aapt2.exe" compile --dir "$PSScriptRoot\res" -o "$out\res.zip"
    $manifest="$PSScriptRoot\AndroidManifest.xml"
    if ($GlassLab) { $manifest="$PSScriptRoot\GlassLab.xml" }
    if ($PublicClient) {
        $xml=(Get-Content -Raw $manifest).Replace('package="app.skitgram.demo"','package="app.skitgram.publicbeta"').Replace('app.skitgram.demo.photo','app.skitgram.publicbeta.photo').Replace('android:name=".SkitActivity"','android:name="app.skitgram.demo.SkitActivity"').Replace('android:label="SkitGram"','android:label="SkitGram Public"')
        $manifest="$out\AndroidManifest.xml"
        Set-Content -LiteralPath $manifest -Value $xml -Encoding utf8
    }
    Invoke-BuildTool "$tools\aapt2.exe" link -I "$Sdk\platforms\android-35\android.jar" --manifest $manifest -o "$out\base.apk" "$out\res.zip"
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
        Invoke-BuildTool javac -encoding UTF-8 --release 8 -classpath $jar -d $fresh.FullName "$PSScriptRoot\SkitActivity.java" "$PSScriptRoot\MediaHub.java"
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
        foreach ($file in $libs) {
            [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip,$file,"lib/arm64-v8a/$(Split-Path $file -Leaf)") | Out-Null
        }
    } finally { $zip.Dispose() }
    Invoke-BuildTool "$tools\zipalign.exe" -f -P 16 4 "$out\base.apk" "$out\aligned.apk"
    # Keep both the keystore and its per-user DPAPI secret outside the repository.
    $identity = if ($PublicClient) { 'public-beta' } else { 'demo' }
    $key = Join-Path $env:LOCALAPPDATA "SkitGram\$identity.p12"
    $secret = "$key.xml"
    $apk = if ($GlassLab) { "$out\SkitGram-GlassLab.apk" } elseif ($PublicClient) { "$out\SkitGram-Public-arm64.apk" } elseif ($PrivateClient) { "$out\SkitGram-Private-arm64.apk" } else { "$out\SkitGram-arm64.apk" }
    $oldSign = $env:SKITGRAM_SIGN
    try {
        if (!(Test-Path -LiteralPath $key)) {
            if (Test-Path -LiteralPath $secret) { throw "Keystore missing. Restore $key before building an update." }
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
        Invoke-BuildTool java -jar "$tools\lib\apksigner.jar" sign --ks $key --ks-pass 'env:SKITGRAM_SIGN' --v4-signing-enabled false --out $apk "$out\aligned.apk"
    } finally { $env:SKITGRAM_SIGN = $oldSign }
    Invoke-BuildTool java -jar "$tools\lib\apksigner.jar" verify --verbose $apk
    Invoke-BuildTool "$tools\zipalign.exe" -c -P 16 4 $apk
    Get-Item $apk
} finally { Pop-Location }
