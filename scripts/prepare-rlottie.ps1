# Prep is explicit and offline: supply the pinned, audited upstream archive.
param(
    [Parameter(Mandatory)][string]$Archive,
    [Parameter(Mandatory)][string]$Work,
    [ValidateSet('Windows','Android')][string]$Platform = 'Windows',
    [string]$Ndk = $env:ANDROID_NDK_HOME,
    [string]$VsDevCmd
)
$ErrorActionPreference = 'Stop'
$revision = 'ea06d2f29ba01b8d06c00a838d107f5e484ae59b'
$sha256 = 'A89E071A3455CCBF8F61AF67AAD0657259AE9AABDF3AFE3A0670954370CDD37A'
$archivePath = (Resolve-Path -LiteralPath $Archive).ProviderPath
if ((Get-FileHash -Algorithm SHA256 -LiteralPath $archivePath).Hash -ne $sha256) {
    throw 'rlottie source archive does not match the pinned SHA-256'
}
$base = [IO.Path]::GetFullPath($Work)
$source = Join-Path $base "rlottie-$revision"
$triple = if ($Platform -eq 'Windows') { 'x86_64-pc-windows-msvc' } else { 'aarch64-linux-android' }
$build = Join-Path $base "obj/$triple"
$out = Join-Path $base "lib/$triple"
function Invoke-Native($Tool) {
    & $Tool @args
    if ($LASTEXITCODE -ne 0) { throw "$Tool failed ($LASTEXITCODE)" }
}
New-Item -ItemType Directory -Force $base,$out | Out-Null
# Re-extract the verified archive so a stale tree cannot be used accidentally.
# Work is a dedicated build directory. We do not delete files or edit the NDK.
Invoke-Native tar -xf $archivePath -C $base
# The pinned renderer reserves 1024 points for every animated path. In
# Telegram's heart that drops the entire second pose. Charge the largest
# actual keyframe (including tangents) against the same global point budget.
$item = Join-Path $source 'src/lottie/lottieitem.cpp'
$code = [IO.File]::ReadAllText($item)
$before = '        return size_t(kMaxPolyPoints);'
if ([regex]::Matches($code, [regex]::Escape($before)).Count -ne 1) {
    throw 'Unexpected rlottie path budget implementation'
}
$after = @'
        // SkitGram: bound the per-frame geometry of animated paths.
        size_t points = 1;
        for (const auto &frame : data->mShape.animation().frames_) {
            points = std::max(points, frame.value_.start_.mPoints.size());
            points = std::max(points, frame.value_.end_.mPoints.size());
        }
        return points;
'@
[IO.File]::WriteAllText($item, $code.Replace($before, $after), [Text.UTF8Encoding]::new($false))
$common = @('-S', $source, '-B', $build, '-DBUILD_SHARED_LIBS=OFF', '-DLOTTIE_MODULE=OFF',
    '-DLOTTIE_THREAD=OFF', '-DLOTTIE_CACHE=OFF','-DLOTTIE_TEST=OFF','-DLOTTIE_CCACHE=OFF',
    '-DCMAKE_POSITION_INDEPENDENT_CODE=ON','-DCMAKE_POLICY_VERSION_MINIMUM=3.5')
if ($Platform -eq 'Windows') {
    # MinSizeRel uses MSVC dynamic CRT, as Rust's default Windows target does.
    # Upstream appends /MT explicitly only for Release (/MTd for Debug).
    if ($VsDevCmd) {
        $vs = (Resolve-Path -LiteralPath $VsDevCmd).ProviderPath
        $lines = & "$env:SystemRoot/System32/cmd.exe" /d /c ('call "' + $vs + '" -no_logo -arch=amd64 && set')
        if ($LASTEXITCODE -ne 0) { throw 'Unable to enter the MSVC x64 developer environment' }
        foreach ($line in $lines) {
            if ($line -match '^([^=]+)=(.*)$') { [Environment]::SetEnvironmentVariable($Matches[1], $Matches[2], 'Process') }
        }
    }
    if (Get-Command cl.exe -ErrorAction SilentlyContinue) {
        Invoke-Native cmake @common -G 'Ninja' '-DCMAKE_BUILD_TYPE=MinSizeRel'
        $lib = Join-Path $build 'rlottie.lib'
    } else {
        Invoke-Native cmake @common -G 'Visual Studio 17 2022' -A x64
        $lib = Join-Path $build 'MinSizeRel/rlottie.lib'
    }
    Invoke-Native cmake --build $build --config MinSizeRel --target rlottie --parallel 1
} else {
    if (!$Ndk) { throw 'Set -Ndk to a local Android NDK' }
    $ndkPath = (Resolve-Path -LiteralPath $Ndk).ProviderPath
    $toolchain = Join-Path $ndkPath 'build/cmake/android.toolchain.cmake'
    $android = @('-G', 'Ninja','-DCMAKE_BUILD_TYPE=MinSizeRel')
    if (Test-Path -LiteralPath $toolchain -PathType Leaf) {
        $android += @("-DCMAKE_TOOLCHAIN_FILE=$toolchain", '-DANDROID_ABI=arm64-v8a',
            '-DANDROID_PLATFORM=android-26','-DANDROID_STL=c++_static')
    } else {
        # The project's trimmed NDK retains LLVM and sysroot, not its CMake
        # wrapper. Explicitly cross-compile the static library with NDK clang.
        $llvm = Join-Path $ndkPath 'toolchains/llvm/prebuilt/windows-x86_64'
        $bin = Join-Path $llvm 'bin'
        if (!(Test-Path -LiteralPath "$bin/clang++.exe" -PathType Leaf) -or
            !(Test-Path -LiteralPath "$llvm/sysroot/usr/lib/aarch64-linux-android" -PathType Container)) {
            throw 'NDK arm64 compiler and sysroot not found'
        }
        $android += @('-DCMAKE_SYSTEM_NAME=Linux','-DCMAKE_SYSTEM_PROCESSOR=aarch64',
            '-DCMAKE_TRY_COMPILE_TARGET_TYPE=STATIC_LIBRARY',
            "-DCMAKE_C_COMPILER=$bin/clang.exe", "-DCMAKE_CXX_COMPILER=$bin/clang++.exe",
            "-DCMAKE_ASM_COMPILER=$bin/clang.exe", "-DCMAKE_AR=$bin/llvm-ar.exe",
            "-DCMAKE_RANLIB=$bin/llvm-ranlib.exe", "-DCMAKE_SYSROOT=$llvm/sysroot",
            '-DCMAKE_C_COMPILER_TARGET=aarch64-linux-android26',
            '-DCMAKE_CXX_COMPILER_TARGET=aarch64-linux-android26',
            '-DCMAKE_ASM_COMPILER_TARGET=aarch64-linux-android26')
    }
    Invoke-Native cmake @common @android
    Invoke-Native cmake --build $build --target rlottie --parallel 1
    $lib = Join-Path $build 'librlottie.a'
}
if (!(Test-Path -LiteralPath $lib -PathType Leaf)) { throw "Missing static rlottie archive: $lib" }
Copy-Item -LiteralPath $lib -Destination $out
$notices = Join-Path $out 'rlottie-notices'
New-Item -ItemType Directory -Force $notices | Out-Null
Copy-Item -LiteralPath (Join-Path $source 'COPYING'),(Join-Path $source 'AUTHORS') -Destination $notices
Copy-Item -LiteralPath (Join-Path $source 'licenses') -Recurse -Destination $notices -Force
Write-Output "SKITGRAM_RLOTTIE_NATIVE_DIR=$(Join-Path $base 'lib')"
