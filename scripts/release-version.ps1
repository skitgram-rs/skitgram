# Shared by the release packagers. Ordinary Cargo builds never allocate an ID.
function Get-SkitGramVersion([string]$Root) {
    $cargo = [IO.File]::ReadAllText((Join-Path $Root 'Cargo.toml'))
    $package = [regex]::Match($cargo, '(?ms)^\[package\]\s*$(?<body>.*?)(?=^\[|\z)')
    $semver = [regex]::Match($package.Groups['body'].Value, '(?m)^version\s*=\s*"(?<v>[^"]+)"\s*$')
    if (!$semver.Success) { throw 'Missing [package].version in Cargo.toml' }
    $version = $semver.Groups['v'].Value
    if ($version -notmatch '^(0|[1-9]\d?)\.(0|[1-9]\d?)\.(0|[1-9]\d?)$' -or [int]($version.Split('.')[0]) -gt 20) {
        throw "Unsupported release version '$version' (use major 0..20, minor/patch 0..99)."
    }
    return $version
}

function Get-SkitGramBuildNumber {
    param([string]$Version, [ValidateRange(0,9999)][int]$BuildNumber = 0,
          [string]$StateDirectory = (Join-Path $env:LOCALAPPDATA 'SkitGram\release-ids'))
    if ($Version -notmatch '^\d{1,2}\.\d{1,2}\.\d{1,2}$') { throw 'Invalid version key' }
    [void][IO.Directory]::CreateDirectory($StateDirectory)
    $state = Join-Path $StateDirectory "$Version.txt"
    # Exclusive filesystem lock also covers different shells/worktrees using this state.
    # Do NOT unlink the lock file: that can race a process acquiring it.
    $lock = $null
    $until = [DateTime]::UtcNow.AddSeconds(15)
    while (!$lock) {
        try {
            $lock = [IO.File]::Open("$state.lock", [IO.FileMode]::OpenOrCreate,
                [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
        } catch [IO.IOException] {
            if ([DateTime]::UtcNow -ge $until) { throw }
            Start-Sleep -Milliseconds 50
        }
    }
    try {
        $last = 0
        if ([IO.File]::Exists($state)) {
            $raw = [IO.File]::ReadAllText($state).Trim()
            if ($raw -notmatch '^[1-9][0-9]{0,3}$') { throw "Invalid release counter in $state; restore it, don't reset it." }
            $last = [int]$raw
        }
        $next = if ($BuildNumber) { $BuildNumber } else { $last + 1 }
        if ($next -gt 9999) { throw "No remaining build numbers for $Version; increase Cargo.toml's version." }
        # Explicit numbers can be replayed for a pair or retry. Never lower high-water mark.
        if ($next -gt $last) {
            $temp = "$state.$([Guid]::NewGuid().ToString('N')).tmp"
            [IO.File]::WriteAllText($temp, [string]$next)
            try {
                if ([IO.File]::Exists($state)) { [IO.File]::Replace($temp, $state, [NullString]::Value) }
                else { [IO.File]::Move($temp, $state) }
            } finally { if ([IO.File]::Exists($temp)) { [IO.File]::Delete($temp) } }
        }
        return $next
    } finally { $lock.Dispose() }
}

function Get-SkitGramRelease([string]$Root, [ValidateRange(0,9999)][int]$BuildNumber = 0) {
    $version = Get-SkitGramVersion $Root
    $n = Get-SkitGramBuildNumber $version $BuildNumber
    $v = [version]$version
    [pscustomobject]@{
        Version = $version
        Number = $n
        FileVersion = "$version.$n"
        Label = "$version-b$n"
        AndroidCode = ((($v.Major * 100 + $v.Minor) * 100 + $v.Build) * 10000 + $n)
    }
}

function New-SkitGramVersionResource($Release, [string]$Target) {
    # All callers with this tuple produce identical bytes; each invocation has its
    # own temp source. Publish the immutable .res once (safe across simultaneous builds).
    $dir = Join-Path $Target 'resources\version'
    [void][IO.Directory]::CreateDirectory($dir)
    $iconDir = Join-Path (Split-Path $PSScriptRoot) 'ui\icons'
    $iconHash = (Get-FileHash -LiteralPath (Join-Path $iconDir 'skitgram.ico')).Hash.Substring(0,12)
    $res = Join-Path $dir ("SkitGram-" + $Release.FileVersion + "-$iconHash.res")
    $rc = (Get-Command rc.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
    $stem = Join-Path $dir ([Guid]::NewGuid().ToString('N'))
    $numeric = $Release.FileVersion.Replace('.', ',')
    $product = $Release.Version
    $productNumeric = $product.Replace('.', ',')
    $source = @"
1 ICON "skitgram.ico"
1 VERSIONINFO
FILEVERSION $numeric
PRODUCTVERSION $productNumeric,0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0
FILEOS 0x40004L
FILETYPE 1
FILESUBTYPE 0
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040904B0"
  BEGIN
   VALUE "FileDescription", "SkitGram\0"
   VALUE "FileVersion", "$($Release.FileVersion)\0"
   VALUE "ProductName", "SkitGram\0"
   VALUE "ProductVersion", "$product\0"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x0409, 0x04b0
 END
END
"@
    try {
        [IO.File]::WriteAllText("$stem.rc", $source, [Text.Encoding]::ASCII)
        & $rc /nologo /i $iconDir /fo "$stem.res" "$stem.rc" | Out-Host
        if ($LASTEXITCODE -or ![IO.File]::Exists("$stem.res")) { throw 'Cannot compile SkitGram version resource.' }
        try { [IO.File]::Move("$stem.res", $res) } catch [IO.IOException] {
            if (![IO.File]::Exists($res) -or (Get-FileHash $res).Hash -ne (Get-FileHash "$stem.res").Hash) { throw }
        }
        return $res
    } finally {
        foreach ($file in "$stem.rc", "$stem.res") { if ([IO.File]::Exists($file)) { [IO.File]::Delete($file) } }
    }
}

function Assert-SkitGramPEVersion([string]$Path, $Release) {
    $pe = [Diagnostics.FileVersionInfo]::GetVersionInfo($Path)
    if ($pe.FileVersion -ne $Release.FileVersion -or $pe.ProductVersion -ne $Release.Version -or
        ("{0}.{1}.{2}.{3}" -f $pe.FileMajorPart,$pe.FileMinorPart,$pe.FileBuildPart,$pe.FilePrivatePart) -ne $Release.FileVersion) {
        throw "Wrong version in $Path (found '$($pe.FileVersion)' / '$($pe.ProductVersion)'; expected $($Release.FileVersion) / $($Release.Version))."
    }
}
