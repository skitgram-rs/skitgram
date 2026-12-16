param([string]$Cache = "$env:TEMP/SkitGram-tdlib")
$ErrorActionPreference = 'Stop'
$root = "$(Split-Path $PSScriptRoot)/target"
$hashes = @{
    'android-aarch64' = 'db2b2d5ca0c983e2dbacdb312e1cc997ef6b537a118f546ff0d772d930c83957'
    'windows-x86_64' = '20f226518578b040028556bb862668f6802d16d3a5726df3dccb867dca4e9de1'
}
New-Item -ItemType Directory -Force $Cache,"$root/tdlib/bin","$root/tdlib/lib" | Out-Null
foreach ($platform in $hashes.Keys) {
    $name = "tdlib-1.8.61-$platform.zip"
    $file = "$Cache/$name"
    if (!(Test-Path $file)) {
        curl.exe -fLsS --retry 2 -o "$file.part" "https://github.com/FedericoBruzzone/tdlib-rs/releases/download/v1.4.0/$name"
        if ($LASTEXITCODE) { throw "Download failed: $name" }
        Move-Item "$file.part" $file
    }
    if ((Get-FileHash $file -Algorithm SHA256).Hash -ne $hashes[$platform]) { throw "SHA256 mismatch: $name" }
    $zip = [IO.Compression.ZipFile]::OpenRead($file)
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [IO.Compression.ZipFile]::OpenRead($file)
    try {
        foreach ($entry in $zip.Entries) {
            if ($entry.FullName -match '^tdlib/(bin/[\w.-]+\.dll|lib/libtdjson\.so)$') {
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry,"$root/$($entry.FullName)",$true)
            }
        }
    } finally { $zip.Dispose() }
}
