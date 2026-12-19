# PowerShell 7. Packages the selected Windows client and pinned native DLLs.
param([string]$Target = $env:CARGO_TARGET_DIR, [switch]$DebugBuild, [switch]$PublicClient, [ValidateRange(1,9999)][int]$BuildNumber, [switch]$AnimatedTgs, [switch]$RequirePrebuiltSkia)
$ErrorActionPreference = 'Stop'
function Get-SkitGramPrebuiltSkia([bool]$Enabled, [bool]$Public, [bool]$Windows) {
    if (!$Enabled) { return }
    if (!$Public -or !$Windows) { throw 'RequirePrebuiltSkia is only for the Public Windows package.' }
    $cache = 'Z:\SkitGram-build-staging\windows-0.9.0-b1-de2cd78629994b49933946764b7bbac6\skia-cache'
    $archive = "$cache\skia-binaries-da4579b39b75fa2187c5-x86_64-pc-windows-msvc-d3d-gl-pdf-textlayout.tar.gz"
    $expectedSha = '5B9979D83D6D6DD702AA1293C0ECC1A2A742C8107E08E8AD3C131BA259F64CAF'
    $dir = Get-Item -LiteralPath $cache -Force -ErrorAction SilentlyContinue
    if ($null -eq $dir -or !$dir.PSIsContainer -or ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Approved local Skia cache directory is missing or redirected.'
    }
    $item = Get-Item -LiteralPath $archive -Force -ErrorAction SilentlyContinue
    if ($null -eq $item -or $item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        $item.FullName -cne $archive -or $item.Length -ne 23435799) {
        throw 'Approved local Skia archive is missing, redirected, or has the wrong size.'
    }
    $alternatives = @(Get-ChildItem -LiteralPath $cache -Force -Filter 'skia-binaries-*.tar.gz' -ErrorAction Stop)
    if ($alternatives.Count -ne 1 -or $alternatives[0].FullName -cne $archive) {
        throw 'Approved local Skia cache must contain exactly the pinned ABI archive.'
    }
    if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256 -ErrorAction Stop).Hash -cne $expectedSha) {
        throw 'Approved local Skia archive SHA-256 does not match.'
    }
    [pscustomobject]@{
        CargoFeature = 'i-slint-renderer-skia/prebuilt-skia-only'
        Environment = [ordered]@{
            SKIA_BINARIES_URL = 'file://' + $cache.Replace('\','/') + '/skia-binaries-{key}.tar.gz'
            CARGO_NET_OFFLINE = 'true'
            SKIA_DEBUG = $null
            FORCE_SKIA_BINARIES_DOWNLOAD = $null
            FORCE_SKIA_BUILD = $null
            SKIA_SOURCE_DIR = $null
            SKIA_LIBRARY_SEARCH_PATH = $null
            DOCS_RS = $null
        }
    }
}
$skia = Get-SkitGramPrebuiltSkia $RequirePrebuiltSkia.IsPresent $PublicClient.IsPresent $IsWindows
Push-Location (Split-Path $PSScriptRoot)
try {
    if (!$Target) { $Target = 'target' }
    $Target = [IO.Path]::GetFullPath($Target)
    $edition = if ($PublicClient) {'Public'} else {'Private'}
    $checks = @('--tdlib-check')
    if (!$PublicClient) { $checks += '--session-check' }
    $feature = if ($PublicClient) {'public-client'} else {'private-client'}
    if ($skia) { $feature += ",$($skia.CargoFeature)" }
    $profile = if ($DebugBuild) { 'debug' } else { 'release' }
    $rlottie = $null
    if ($AnimatedTgs) {
        . "$PSScriptRoot\rlottie-windows-notices.ps1"
        $rlottie = Get-SkitGramWindowsTgsAssets
        $feature += ',animated-tgs'
    }
    . "$PSScriptRoot\release-version.ps1"
    $release = Get-SkitGramRelease (Split-Path $PSScriptRoot) $BuildNumber
    $resource = New-SkitGramVersionResource $release $Target
    Write-Host "Windows $($release.Label), file version $($release.FileVersion)"
    $flags = @('rustc','--bin','telegram-rust-desktop','--locked','--features',$feature,'--target-dir',$Target)
    if (!$DebugBuild) { $flags += '--release' }
    if ($AnimatedTgs -or $skia) { $flags += '--offline' }
    if (!(Test-Path 'target/tdlib/bin/tdjson.dll')) { throw 'Run scripts/fetch-tdlib.ps1 first' }
    $flags += @('--','-C',"link-arg=$resource")
    $savedSkiaEnv = $null
    try {
        if ($skia) {
            $skia = Get-SkitGramPrebuiltSkia $true $PublicClient.IsPresent $IsWindows
            $savedSkiaEnv = @{}
            foreach ($entry in $skia.Environment.GetEnumerator()) {
                $savedSkiaEnv[$entry.Key] = [Environment]::GetEnvironmentVariable($entry.Key, 'Process')
                if ($null -eq $entry.Value) {
                    [Environment]::SetEnvironmentVariable($entry.Key, [NullString]::Value, 'Process')
                } else {
                    [Environment]::SetEnvironmentVariable($entry.Key, $entry.Value, 'Process')
                }
            }
        }
        & cargo @flags
        if ($LASTEXITCODE) { throw 'Build failed' }
    } finally {
        if ($null -ne $savedSkiaEnv) {
            foreach ($entry in $savedSkiaEnv.GetEnumerator()) {
                if ($null -eq $entry.Value) {
                    [Environment]::SetEnvironmentVariable($entry.Key, [NullString]::Value, 'Process')
                } else {
                    [Environment]::SetEnvironmentVariable($entry.Key, $entry.Value, 'Process')
                }
            }
        }
    }
    $out = Join-Path $Target "$edition-windows"
    New-Item -ItemType Directory -Force $out | Out-Null
    $exe = Join-Path $out 'SkitGram.exe'
    Copy-Item "$Target/$profile/telegram-rust-desktop.exe" $exe
    Assert-SkitGramPEVersion $exe $release
    $files = @($exe)
    foreach ($dll in 'tdjson.dll','libcrypto-3-x64.dll','libssl-3-x64.dll','zlib1.dll','legacy.dll') {
        Copy-Item "target/tdlib/bin/$dll" $out
        $files += Join-Path $out $dll
    }
    foreach ($check in $checks) {
        & $exe $check
        if ($LASTEXITCODE) { throw "Failed $check" }
    }
    if ($PublicClient) {
        $notice = Join-Path $out 'README.txt'
        'Unofficial Telegram client. Uses the Telegram API. Sign in with your phone number. Extract the archive before running. TDLib license: https://github.com/tdlib/td/blob/master/LICENSE_1_0.txt' | Set-Content -Encoding utf8 $notice
    } else {
        $notice = Join-Path $out 'PRIVATE.txt'
        'Private test build. Do not share. Extract all files before running SkitGram.exe. TDLib license: https://github.com/tdlib/td/blob/master/LICENSE_1_0.txt' | Set-Content -Encoding utf8 $notice
    }
    $files += $notice
    Copy-Item 'ui/fonts/OFL.txt' $out
    $files += Join-Path $out 'OFL.txt'
    Copy-Item 'ui/emoji/Emoji-LICENSE.txt' $out
    $files += Join-Path $out 'Emoji-LICENSE.txt'
    if ($AnimatedTgs) {
        $rlottieBundle = New-SkitGramWindowsTgsNoticeBundle $rlottie $out
        $files += $rlottieBundle
    }
    $archive = Join-Path $Target "SkitGram-$edition-Windows-x64.zip"
    Compress-Archive -LiteralPath $files -DestinationPath $archive -Force
    Get-Item $archive
} finally {
    Pop-Location
}

# Embed a validated payload. The launcher extracts into a private, per-run folder.
$env:SKITGRAM_PAYLOAD = $out
$portable = Join-Path $Target "SkitGram-$edition-Portable.exe"
$portableFlags = @('-C',"link-arg=$resource")
if ($AnimatedTgs) {
    $env:SKITGRAM_RLOTTIE_NOTICES = $rlottieBundle
    $portableFlags += @('--cfg','skitgram_animated_tgs')
}
& rustc @portableFlags --edition 2021 -C opt-level=s -C strip=symbols -C target-feature=+crt-static "$PSScriptRoot/portable.rs" -o $portable
if ($LASTEXITCODE) {throw 'Portable build failed'}
Assert-SkitGramPEVersion $portable $release
foreach ($check in $checks) {
    $job = Start-Process -FilePath $portable -ArgumentList $check -WindowStyle Hidden -Wait -PassThru
    if ($job.ExitCode) { throw "Portable failed $check" }
}
if ($AnimatedTgs) {
    $export = Join-Path $Target ('verify-rlottie-notices-'+[guid]::NewGuid().ToString('N')+'.zip')
    $job = Start-Process -FilePath $portable -ArgumentList @('--export-rlottie-notices', ('"{0}"' -f $export)) -WindowStyle Hidden -Wait -PassThru
    if ($job.ExitCode -or !(Test-Path -LiteralPath $export -PathType Leaf) -or
        (Get-FileHash -LiteralPath $rlottieBundle).Hash -ne (Get-FileHash -LiteralPath $export).Hash) {
        throw 'Portable embedded rlottie notices failed verification.'
    }
    Write-Host "Portable rlottie notice archive verified: $export"
}
Get-Item $portable
