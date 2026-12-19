# Reserve once for separate jobs; repeat -BuildNumber N to rebuild the same release.
[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\release-version.ps1"
$version = Get-SkitGramVersion (Split-Path -Parent $PSScriptRoot)
Get-SkitGramBuildNumber $version
