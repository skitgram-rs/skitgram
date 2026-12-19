# Tests only the release-number contract; no Cargo, Android SDK, signing key or device.
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\release-version.ps1"
$base = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$leaf = 'skitgram-release-version-test-' + [Guid]::NewGuid().ToString('N')
$temp = Join-Path $base $leaf
$null = [IO.Directory]::CreateDirectory($temp)
$oldData = $env:LOCALAPPDATA
function Assert-Equal($Actual, $Expected) {
    if ($Actual -ne $Expected) { throw "Expected [$Expected], got [$Actual]" }
}
function Set-TestVersion([string]$Version) {
    [IO.File]::WriteAllLines((Join-Path $temp 'Cargo.toml'), @('[package]', ('version = "' + $Version + '"')))
}
function Assert-Fails([scriptblock]$Action) {
    $caught = $false
    try { $null = & $Action } catch { $caught = $true }
    if (!$caught) { throw 'Expected failure, but operation succeeded.' }
}
$jobs = @()
try {
    $env:LOCALAPPDATA = $temp
    Set-TestVersion '0.9.0'
    $release = Get-SkitGramRelease $temp
    Assert-Equal $release.Label '0.9.0-b1'
    Assert-Equal $release.FileVersion '0.9.0.1'
    Assert-Equal $release.AndroidCode 9000001
    Assert-Equal (Get-SkitGramRelease $temp 4).Number 4
    Assert-Equal (Get-SkitGramRelease $temp 1).Number 1
    Assert-Equal (Get-SkitGramRelease $temp).Number 5

    $jobs = @(1..4 | ForEach-Object { Start-Job -ScriptBlock {
        param($Helper,$Temp); $ErrorActionPreference='Stop'
        . $Helper
        Get-SkitGramBuildNumber '0.9.0' 0 $Temp
    } -ArgumentList "$PSScriptRoot\release-version.ps1", $temp })
    $ids = @($jobs | Wait-Job | Receive-Job -ErrorAction Stop | Sort-Object)
    Assert-Equal ($ids -join ',') '1,2,3,4'

    Set-TestVersion '0.8.99'
    if ((Get-SkitGramRelease $temp 9999).AndroidCode -ge $release.AndroidCode) { throw 'Android release ordering failed' }
    Set-TestVersion '20.99.99'
    Assert-Equal (Get-SkitGramRelease $temp 9999).AndroidCode 2099999999
    Assert-Fails { Get-SkitGramRelease $temp }
    Set-TestVersion '21.0.0'; Assert-Fails { Get-SkitGramRelease $temp }
    Set-TestVersion '0.100.0'; Assert-Fails { Get-SkitGramRelease $temp }
    Set-TestVersion '0.9.0-rc.1'; Assert-Fails { Get-SkitGramRelease $temp }
    [IO.File]::WriteAllText((Join-Path $temp '0.9.0.txt'), 'not a number')
    Assert-Fails { Get-SkitGramBuildNumber '0.9.0' 0 $temp }
    'PASS: version mapping, ordering, retries, concurrent allocation, bounds and corrupt state.'
} finally {
    $env:LOCALAPPDATA = $oldData
    if ($jobs.Count) { $jobs | Remove-Job -Force }
    $resolved = (Resolve-Path -LiteralPath $temp).Path
    if ([IO.Path]::GetFullPath($resolved) -eq [IO.Path]::GetFullPath((Join-Path $base $leaf)) -and
        (Split-Path $resolved -Leaf) -match '^skitgram-release-version-test-[0-9a-f]{32}$') {
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
