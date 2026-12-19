# Local opt-in Windows rlottie assets. Neither this helper nor Cargo fetches source.
function Get-SkitGramWindowsTgsAssets {
    if (!$env:SKITGRAM_RLOTTIE_NATIVE_DIR) {
        throw 'Set SKITGRAM_RLOTTIE_NATIVE_DIR to the offline pinned build; see scripts/prepare-rlottie.ps1.'
    }
    $native = Join-Path $env:SKITGRAM_RLOTTIE_NATIVE_DIR 'x86_64-pc-windows-msvc'
    $archive = Join-Path $native 'rlottie.lib'
    $notices = Join-Path $native 'rlottie-notices'
    foreach ($name in @($archive, "$notices\COPYING", "$notices\AUTHORS")) {
        if (!(Test-Path -LiteralPath $name -PathType Leaf)) { throw "Missing Windows animated-tgs prerequisite: $name" }
    }
    $licenseDir = Join-Path $notices 'licenses'
    foreach ($ext in 'FTL','MIT','MPL','PIX','RPD','SKIA','STB') {
        if (!(Test-Path -LiteralPath (Join-Path $licenseDir "COPYING.$ext") -PathType Leaf)) {
            throw "Missing pinned rlottie third-party notice: COPYING.$ext"
        }
    }
    # Exclude upstream win32Player's small DLL import-only archive.
    if ((Get-Item -LiteralPath $archive).Length -lt 100000) {
        throw 'Expected the static Windows x64 rlottie.lib, not an upstream demo import library.'
    }
    [pscustomobject]@{ Archive=$archive; Notices=$notices }
}

function New-SkitGramWindowsTgsNoticeBundle($Assets, [string]$Destination) {
    $payload = Join-Path $Destination 'rlottie-notices'
    $licenses = Join-Path $payload 'licenses'
    [IO.Directory]::CreateDirectory($licenses) | Out-Null
    Copy-Item -LiteralPath (Join-Path $Assets.Notices 'AUTHORS'),(Join-Path $Assets.Notices 'COPYING') -Destination $payload -Force
    Get-ChildItem -LiteralPath (Join-Path $Assets.Notices 'licenses') -Filter 'COPYING.*' -File |
        ForEach-Object { Copy-Item -LiteralPath $_.FullName -Destination $licenses -Force }
    @(
        'rlottie by Samsung and associated upstream contributors',
        'Pinned source: https://github.com/Samsung/rlottie/tree/ea06d2f29ba01b8d06c00a838d107f5e484ae59b',
        'COPYING lists components and their respective notices; the licenses directory contains their verbatim texts.',
        "Bundled Windows x64 static archive SHA-256: $((Get-FileHash -LiteralPath $Assets.Archive).Hash)"
    ) | Set-Content -Encoding utf8 -LiteralPath (Join-Path $payload 'SOURCE.txt')
    $bundle = Join-Path $Destination 'rlottie-notices.zip'
    Compress-Archive -LiteralPath $payload -DestinationPath $bundle -Force
    if (!(Test-Path -LiteralPath $bundle -PathType Leaf)) { throw 'rlottie notice archive was not written.' }
    $bundle
}