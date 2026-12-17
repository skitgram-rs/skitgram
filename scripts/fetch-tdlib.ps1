param([string]$Cache = (Join-Path ([IO.Path]::GetTempPath()) 'SkitGram-tdlib'))
$ErrorActionPreference = 'Stop'
$root = "$(Split-Path $PSScriptRoot)/target"
$hashes = @{
    'android-aarch64' = 'db2b2d5ca0c983e2dbacdb312e1cc997ef6b537a118f546ff0d772d930c83957'
    'windows-x86_64' = '20f226518578b040028556bb862668f6802d16d3a5726df3dccb867dca4e9de1'
    'linux-x86_64' = '997069633f54306ada33776d2c4a530017d2e7325a22e0f12701d52438c37383'
}
# PowerShell 7 resolves curl to curl.exe on Windows and to curl elsewhere.
$curl = if ($IsWindows -or $PSVersionTable.PSVersion.Major -lt 6) { 'curl.exe' } else { 'curl' }
New-Item -ItemType Directory -Force $Cache,"$root/tdlib/bin","$root/tdlib/lib","$root/tdlib/linux" | Out-Null
foreach ($platform in $hashes.Keys) {
    $name = "tdlib-1.8.61-$platform.zip"
    $file = "$Cache/$name"
    if (!(Test-Path $file)) {
        & $curl -fLsS --retry 2 -o "$file.part" "https://github.com/FedericoBruzzone/tdlib-rs/releases/download/v1.4.0/$name"
        if ($LASTEXITCODE) { throw "Download failed: $name" }
        Move-Item "$file.part" $file
    }
    if ((Get-FileHash $file -Algorithm SHA256).Hash -ne $hashes[$platform]) { throw "SHA256 mismatch: $name" }
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [IO.Compression.ZipFile]::OpenRead($file)
    try {
        foreach ($entry in $zip.Entries) {
            # Android and Linux both ship lib/libtdjson.so; keep Linux apart.
            if ($platform -eq 'linux-x86_64') {
                if ($entry.FullName -eq 'tdlib/lib/libtdjson.so') {
                    [IO.Compression.ZipFileExtensions]::ExtractToFile($entry,"$root/tdlib/linux/libtdjson.so",$true)
                }
            } elseif ($entry.FullName -match '^tdlib/(bin/[\w.-]+\.dll|lib/libtdjson\.so)$') {
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry,"$root/$($entry.FullName)",$true)
            }
        }
    } finally { $zip.Dispose() }
}
