# Windows PowerShell 7. Packages only the private client and pinned native DLLs.
param([string]$Target = $env:CARGO_TARGET_DIR, [switch]$DebugBuild, [switch]$PublicClient)
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path $PSScriptRoot)
try {
    if (!$Target) { $Target = 'target' }
    $Target = [IO.Path]::GetFullPath($Target)
    $edition = if ($PublicClient) {'Public'} else {'Private'}
    $feature = if ($PublicClient) {'public-client'} else {'private-client'}
    $profile = if ($DebugBuild) { 'debug' } else { 'release' }
    $flags = @('build','--locked','--features',$feature,'--target-dir',$Target)
    if (!$DebugBuild) { $flags += '--release' }
    if (!(Test-Path 'target/tdlib/bin/tdjson.dll')) { throw 'Run scripts/fetch-tdlib.ps1 first' }
    & cargo @flags
    if ($LASTEXITCODE) { throw 'Build failed' }
    $out = Join-Path $Target "$edition-windows"
    New-Item -ItemType Directory -Force $out | Out-Null
    $exe = Join-Path $out 'SkitGram.exe'
    Copy-Item "$Target/$profile/telegram-rust-desktop.exe" $exe
    $files = @($exe)
    foreach ($dll in 'tdjson.dll','libcrypto-3-x64.dll','libssl-3-x64.dll','zlib1.dll','legacy.dll') {
        Copy-Item "target/tdlib/bin/$dll" $out
        $files += Join-Path $out $dll
    }
    foreach ($check in '--tdlib-check','--session-check') {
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
    $archive = Join-Path $Target "SkitGram-$edition-Windows-x64.zip"
    Compress-Archive -LiteralPath $files -DestinationPath $archive -Force
    Get-Item $archive
} finally {
    Pop-Location
}

# Embed a validated payload. The launcher extracts into a private, per-run folder.
$env:SKITGRAM_PAYLOAD = $out
$portable = Join-Path $Target "SkitGram-$edition-Portable.exe"
& rustc --edition 2021 -C opt-level=s -C strip=symbols -C target-feature=+crt-static "$PSScriptRoot/portable.rs" -o $portable
if ($LASTEXITCODE) {throw 'Portable build failed'}
foreach ($check in '--tdlib-check','--session-check') {
    $job = Start-Process -FilePath $portable -ArgumentList $check -WindowStyle Hidden -Wait -PassThru
    if ($job.ExitCode) { throw "Portable failed $check" }
}
Get-Item $portable
