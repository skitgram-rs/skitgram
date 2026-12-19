# Native Android notice/app captions and Windows tray/toast only. Never runs the app.
[CmdletBinding(DefaultParameterSetName = 'Production')]
param(
    [string]$Root = (Split-Path -Parent $PSScriptRoot),
    [Parameter(ParameterSetName = 'Production')]
    [ValidatePattern('^[a-z]{2}$')]
    [string]$RequireReleaseLocale,
    [Parameter(Mandatory, ParameterSetName = 'Stage')]
    [ValidatePattern('^[a-z]{2}$')]
    [string]$StageLocale,
    [Parameter(Mandatory, ParameterSetName = 'Stage')]
    [string]$AndroidDraft,
    [Parameter(ParameterSetName = 'Stage')]
    [string]$AndroidAppDraft,
    [Parameter(ParameterSetName = 'Stage')]
    [string]$WindowsDraft
)
$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path -LiteralPath $Root).Path
$utf8 = [Text.UTF8Encoding]::new($false, $true)
$windowsPrefix = 'native.windows.'

function Text([string]$Path) {
    [IO.File]::ReadAllText((Resolve-Path -LiteralPath $Path).Path, $utf8)
}
function Map {
    ,([Collections.Generic.Dictionary[string, string]]::new([StringComparer]::Ordinal))
}
function Compare-Keys($Expected, $Actual, [string]$Label) {
    $missing = @($Expected.Keys | Where-Object { !$Actual.ContainsKey($_) } | Sort-Object)
    $extra = @($Actual.Keys | Where-Object { !$Expected.ContainsKey($_) } | Sort-Object)
    if ($missing.Count -or $extra.Count) {
        throw "$Label keys differ; missing=[$($missing -join ', ')] extra=[$($extra -join ', ')]."
    }
}
function Require-One([string]$Source, [string]$Pattern, [string]$Label) {
    $found = [regex]::Matches($Source, $Pattern)
    if ($found.Count -ne 1) { throw "$Label expected exactly one matching source declaration." }
    $found[0]
}
function Nonempty([string]$Value, [string]$Label) {
    if ([string]::IsNullOrWhiteSpace($Value) -or $Value.Trim() -cin @('""', "''", '@empty', '@null')) {
        throw "$Label is explicitly empty."
    }
}

# Compare argument positions and conversions. Explicit indexes can be reordered
# by translators; changing which argument owns a conversion still fails.
function Android-Signature([string]$Value) {
    $pattern = '%(?:(?<index>[1-9]\d*)\$)?(?<flags>[-#+ 0,(<]*)(?<size>\d*(?:\.\d+)?)(?<type>[tT][a-zA-Z]|[bBhHsScCdoxXeEfgGaA%n])'
    $implicit = 0
    $previous = 0
    $tokens = foreach ($m in [regex]::Matches($Value, $pattern)) {
        $type = $m.Groups['type'].Value
        $flags = $m.Groups['flags'].Value
        if ($type -cin @('%', 'n')) { "literal:$type"; continue }
        if ($flags.Contains('<')) {
            if (!$previous -or $m.Groups['index'].Success) { throw "Invalid relative Android format token: $($m.Value)" }
            $index = $previous
        } elseif ($m.Groups['index'].Success) {
            $index = [int]$m.Groups['index'].Value
        } else {
            $implicit++
            $index = $implicit
        }
        $previous = $index
        '{0}:{1}:{2}:{3}' -f $index, $type, $flags.Replace('<',''), $m.Groups['size'].Value
    }
    (@($tokens | Sort-Object -CaseSensitive) -join '|')
}
function Slint-Signature([string]$Value) {
    $next = 0
    $tokens = foreach ($m in [regex]::Matches($Value, '\{\{|\}\}|\{(?<key>[0-9]*|[A-Za-z_][A-Za-z_0-9]*)\}')) {
        if (!$m.Groups['key'].Success) { continue }
        $key = $m.Groups['key'].Value
        if ($key -eq '') { $key = [string]$next; $next++ }
        $key
    }
    (@($tokens | Sort-Object -CaseSensitive) -join '|')
}

function Read-Android([string]$Path, [string]$IdPattern) {
    $options = [Xml.XmlReaderSettings]::new()
    $options.DtdProcessing = [Xml.DtdProcessing]::Prohibit
    $options.XmlResolver = $null
    $options.MaxCharactersInDocument = 1048576
    $reader = [Xml.XmlReader]::Create((Resolve-Path -LiteralPath $Path).Path, $options)
    $doc = [Xml.XmlDocument]::new()
    $doc.XmlResolver = $null
    try { $doc.Load($reader) } finally { $reader.Dispose() }
    if ($doc.DocumentElement.PSBase.LocalName -cne 'resources') { throw "$Path needs a resources root." }
    $copy = Map
    foreach ($node in $doc.DocumentElement.ChildNodes) {
        if ($node.PSBase.NodeType -ne [Xml.XmlNodeType]::Element) { continue }
        $id = $node.GetAttribute('name')
        if ($node.PSBase.LocalName -cne 'string' -or $id -cnotmatch $IdPattern) {
            throw "$Path unexpected Android resource <$($node.PSBase.LocalName)> '$id' for this scope."
        }
        if ($copy.ContainsKey($id)) { throw "$Path duplicate Android resource '$id'." }
        $value = $node.PSBase.InnerText
        Nonempty $value "$Path resource '$id'"
        if ($value.Trim() -cmatch '^[@?](?:[A-Za-z0-9_.]+:)?[A-Za-z]+/') {
            throw "$Path resource '$id' is an alias, not explicit notice copy."
        }
        $formatted = $node.GetAttribute('formatted')
        if ($formatted -cnotin @('', 'true', 'false')) { throw "$Path invalid formatted attribute on '$id'." }
        $signature = if ($formatted -ceq 'false') { 'literal' } else { 'formatted:' + (Android-Signature $value) }
        $copy.Add($id, $signature)
    }
    ,$copy
}

function Po-Field([string]$Block, [string]$Name, [string]$Label) {
    $fields = [regex]::Matches($Block, ('(?m)^' + $Name + '[ \t]+(?<quoted>"[^\r\n]*")[ \t]*(?<tail>(?:\r?\n[ \t]*"[^\r\n]*")*)'))
    if ($fields.Count -ne 1) { throw "$Label expected exactly one $Name." }
    $entry = $fields[0]
    $parts = @($entry.Groups['quoted'].Value) + @(
        [regex]::Matches($entry.Groups['tail'].Value, '(?m)^[ \t]*"[^\r\n]*"') | ForEach-Object { $_.Value.Trim() }
    )
    (($parts | ForEach-Object { [string](ConvertFrom-Json -InputObject $_ -ErrorAction Stop) }) -join '')
}
function Read-WindowsPo([string]$Path, $Expected, [switch]$Template) {
    $copy = Map
    foreach ($block in [regex]::Split((Text $Path), '\r?\n[ \t]*\r?\n')) {
        if ($block -cnotmatch '(?m)^msgctxt[ \t]+') { continue }
        $context = Po-Field $block 'msgctxt' $Path
        if (!$context.StartsWith($windowsPrefix, [StringComparison]::Ordinal)) { continue }
        $label = "$Path context '$context'"
        if ($copy.ContainsKey($context)) { throw "$label is duplicated." }
        if (!$Expected.ContainsKey($context)) { throw "$label has no source in WindowsShellCopy." }
        if ($block -cmatch '(?m)^msgid_plural\b') { throw "$label must be a singular native label." }
        foreach ($flag in [regex]::Matches($block, '(?m)^#,\s*(?<flags>[^\r\n]+)')) {
            if (($flag.Groups['flags'].Value -split ',' | ForEach-Object { $_.Trim() }) -ccontains 'fuzzy') {
                throw "$label is fuzzy."
            }
        }
        $src = Po-Field $block 'msgid' $label
        if ($src -cne $Expected[$context]) { throw "$label has a stale msgid; sync the canonical Slint copy." }
        $target = Po-Field $block 'msgstr' $label
        if (!$Template) {
            Nonempty $target $label
            if ((Slint-Signature $target) -cne (Slint-Signature $src)) {
                throw "$label does not preserve Slint placeholders."
            }
        }
        $copy.Add($context, $target)
    }
    Compare-Keys $Expected $copy $Path
}

function Confirm-Android([string]$Locale, [string]$Path, $Baseline, [string]$IdPattern, [string]$Scope) {
    $copy = Read-Android $Path $IdPattern
    Compare-Keys $Baseline $copy "$Locale Android $Scope XML"
    foreach ($id in $Baseline.Keys) {
        if ($Baseline[$id] -cne $copy[$id]) { throw "$Locale Android resource '$id' does not preserve placeholders or formatted." }
    }
}

$sourceJava = Text (Join-Path $Root 'android/NativeNotices.java')
$androidSource = Map
foreach ($m in [regex]::Matches($sourceJava, '\btext\(\s*[a-zA-Z_]\w*,\s*"(?<id>notice_[a-z0-9_]+)"')) {
    $id = $m.Groups['id'].Value
    $androidSource[$id] = ''
}
$androidRes = Join-Path $Root 'android/res'
$noticeId = '^notice_[a-z0-9_]+$'
$androidBase = Read-Android (Join-Path $androidRes 'values/strings-notices.xml') $noticeId
Compare-Keys $androidSource $androidBase 'NativeNotices source and base Android XML'
if ($androidBase.Count -ne 20) { throw "Expected 20 native Android notice strings, got $($androidBase.Count). Review this scope when adding new notices." }

# These action-facing labels live outside NativeNotices. Resource IDs are
# derived from the exact string literals passed through the Java copy paths.
$appId = '^app_(?:share|media|record)_[a-z0-9_]+$'
$appSource = Map
foreach ($file in 'android/SkitActivity.java', 'android/MediaHub.java') {
    $java = Text (Join-Path $Root $file)
    foreach ($m in [regex]::Matches($java, '"(?<id>app_(?:share|media|record)_[a-z0-9_]+)"')) {
        $appSource[$m.Groups['id'].Value] = ''
    }
}
$appBase = Read-Android (Join-Path $androidRes 'values/strings-app-native.xml') $appId
Compare-Keys $appSource $appBase 'SkitActivity/MediaHub source and base Android app XML'
if ($appBase.Count -ne 8) { throw "Expected 8 Android app captions, got $($appBase.Count). Review this scope when adding new captions." }
$androidCount = $androidBase.Count + $appBase.Count

$winSource = Map
$slintCopy = Text (Join-Path $Root 'ui/windows-shell-copy.slint')
foreach ($m in [regex]::Matches($slintCopy, '@tr\(\s*"(?<key>native\.windows\.[a-z0-9.-]+)"\s*=>\s*(?<source>"(?:\\.|[^"\\])*")\s*\)')) {
    $id = $m.Groups['key'].Value
    if ($winSource.ContainsKey($id)) { throw "Duplicate WindowsShellCopy context '$id'." }
    $winSource.Add($id, [string](ConvertFrom-Json -InputObject $m.Groups['source'].Value))
}
if ($winSource.Count -ne 3) { throw "Expected 3 Windows toast/tray contexts in WindowsShellCopy, got $($winSource.Count)." }
Read-WindowsPo (Join-Path $Root 'i18n/telegram-rust-desktop.pot') $winSource -Template

$rust = Text (Join-Path $Root 'src/i18n.rs')
$rustTags = Map
$arms = Require-One $rust '(?ms)^\s*pub\(crate\) fn tag\(self\).*?match self \{(?<body>.*?)^\s*\}' 'Rust Language::tag'
foreach ($m in [regex]::Matches($arms.Groups['body'].Value, 'Self::(?<variant>[A-Za-z]+)\s*=>\s*"(?<tag>[a-z]{2})"')) {
    $rustTags.Add($m.Groups['variant'].Value, $m.Groups['tag'].Value)
}
$defaultVariant = (Require-One $rust '(?m)^\s*#\[default\]\s*\r?\n\s*(?<variant>[A-Za-z]+),' 'Rust default Language').Groups['variant'].Value
if (!$rustTags.ContainsKey($defaultVariant)) { throw 'Default Language does not have a Rust locale tag.' }
$release = Map
$list = (Require-One $rust '(?s)\bconst RELEASE_LANGUAGES\s*:\s*&\[Language\]\s*=\s*&\[(?<body>.*?)\]\s*;' 'RELEASE_LANGUAGES').Groups['body'].Value.Trim().TrimEnd(',')
foreach ($item in $list -split ',') {
    $name = $item.Trim()
    $variant = [regex]::Match($name, '^Language::(?<name>[A-Za-z]+)$')
    if (!$variant.Success -or !$rustTags.ContainsKey($variant.Groups['name'].Value)) {
        throw "Unrecognized RELEASE_LANGUAGES entry '$name'; update this check with the release policy."
    }
    $release.Add($rustTags[$variant.Groups['name'].Value], '')
}
$javaDefault = (Require-One $sourceJava '(?m)^\s*private static final String DEFAULT_NOTICE_LOCALE\s*=\s*"(?<tag>[a-z]{2})"\s*;' 'Java default notice locale').Groups['tag'].Value
if ($javaDefault -cne $rustTags[$defaultVariant] -or !$release.ContainsKey($javaDefault)) {
    throw 'Java and released Rust default locales disagree.'
}
$javaGate = Map
$javaGate.Add($javaDefault, '')
# Fail closed when the temporary Java allow-expression changes shape; re-review
# the contract in this checker rather than guessing what a new policy accepts.
$gate = (Require-One $sourceJava '(?m)^\s*appLocaleTag\s*=\s*(?<allow>[^?;\r\n]+)\?\s*tag\s*:\s*DEFAULT_NOTICE_LOCALE\s*;' 'Java notice allow expression').Groups['allow'].Value.Trim()
$allow = '"(?<tag>[a-z]{2})"\s*\.equals\(\s*tag\s*\)'
$withoutOuter = $gate
if ($gate.StartsWith('(') -and $gate.EndsWith(')')) { $withoutOuter = $gate.Substring(1, $gate.Length - 2).Trim() }
if ($withoutOuter -cnotmatch ('^' + $allow + '(?:\s*\|\|\s*' + $allow + ')*$')) {
    throw 'Unrecognized Java notice allow expression; review Android XML parity before widening it.'
}
foreach ($m in [regex]::Matches($withoutOuter, $allow)) {
    $tag = $m.Groups['tag'].Value
    if ($tag -notin $rustTags.Values) { throw "Java notice gate accepts unknown app locale '$tag'." }
    $javaGate[$tag] = ''
}
foreach ($tag in $release.Keys) {
    if (!$javaGate.ContainsKey($tag)) {
        throw "Released locale '$tag' falls back through the Java notice gate. Complete Android XML and review the Java gate before enabling it."
    }
    # English originates in Slint and default Android resources, not in an EN PO.
    if ($tag -ceq 'en') { continue }
    Confirm-Android $tag (Join-Path $androidRes "values-$tag/strings-notices.xml") $androidBase $noticeId 'notice'
    Confirm-Android $tag (Join-Path $androidRes "values-$tag/strings-app-native.xml") $appBase $appId 'app'
    Read-WindowsPo (Join-Path $Root "i18n/$tag/LC_MESSAGES/telegram-rust-desktop.po") $winSource
}

if ($PSCmdlet.ParameterSetName -eq 'Stage') {
    if ($StageLocale -notin $rustTags.Values) { throw "Unknown candidate locale '$StageLocale'." }
    Confirm-Android $StageLocale $AndroidDraft $androidBase $noticeId 'notice'
    if ($AndroidAppDraft) {
        Confirm-Android $StageLocale $AndroidAppDraft $appBase $appId 'app'
    }
    if ($WindowsDraft) {
        Read-WindowsPo $WindowsDraft $winSource
    } elseif ($StageLocale -cne 'en') {
        throw '-WindowsDraft is required for a non-English staged locale.'
    }
    $state = if ($release.ContainsKey($StageLocale)) { 'locale is already listed in production; these files were checked only as drafts' } elseif (!$javaGate.ContainsKey($StageLocale)) { 'not shipped; Android Java gate excludes it' } else { 'not shipped; Rust release list excludes it' }
    if ($AndroidAppDraft) {
        "STAGE PASS: $StageLocale ($androidCount Android IDs: $($androidBase.Count) notice + $($appBase.Count) app-facing; $($winSource.Count) Windows labels); $state."
    } else {
        "STAGE PARTIAL: $StageLocale ($($androidBase.Count) Android notice IDs + $($winSource.Count) Windows labels; $($appBase.Count) Android app captions NOT CHECKED); $state."
    }
} else {
    if ($RequireReleaseLocale -and !$release.ContainsKey($RequireReleaseLocale)) {
        throw "Locale '$RequireReleaseLocale' is not in RELEASE_LANGUAGES. A staged check does not enable it."
    }
    "PRODUCTION NATIVE COPY PASS: shipped [$(@($release.Keys | Sort-Object) -join ', ')]; $androidCount Android IDs ($($androidBase.Count) notice + $($appBase.Count) app-facing) and $($winSource.Count) Windows labels."
}
'Static native copy only: no app launch, System locale check, delivery or full-interface coverage.'
