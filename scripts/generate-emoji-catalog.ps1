<#
.SYNOPSIS
  Rebuild the static ordinary emoji catalogue from pinned Unicode/CLDR data.
  No Telegram or graphic assets. Releases are pinned; SourceDirectory supports
  fully offline regeneration from official files downloaded independently.
#>
[CmdletBinding()]
param(
    [string] $Output = "$PSScriptRoot/../ui/emoji/catalog-data.rs",
    [string] $SourceDirectory
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$utf8 = [Text.UTF8Encoding]::new($false,$true)
$hash = [ordered]@{}
$source = [ordered]@{
    'emoji-test.txt' = 'https://www.unicode.org/Public/18.0.0/emoji/emoji-test.txt'
    'annotations-en.xml' = 'https://raw.githubusercontent.com/unicode-org/cldr/release-49/common/annotations/en.xml'
    'annotations-ru.xml' = 'https://raw.githubusercontent.com/unicode-org/cldr/release-49/common/annotations/ru.xml'
    'derived-en.xml' = 'https://raw.githubusercontent.com/unicode-org/cldr/release-49/common/annotationsDerived/en.xml'
    'derived-ru.xml' = 'https://raw.githubusercontent.com/unicode-org/cldr/release-49/common/annotationsDerived/ru.xml'
}
$expected = @{
    'emoji-test.txt' = '8f3735cda1f92a779d78af67cf86066bb1f07143dc22f2ac29394d9bc57ab21a'
    'annotations-en.xml' = '14d0e9bb5003c085250df4ac7bd7ba1e26d92e74174d7a3a2f42dc16e07fb155'
    'annotations-ru.xml' = '4567afe74b0b65a1f07ce259867cd9b4b30901d56b8464be5d748873f97e792c'
    'derived-en.xml' = 'a4a6c1a4c341d94179cb116623c5f44c47400a5bc55da483423ef7430ecf622e'
    'derived-ru.xml' = '509fc079decc3ae19a0fbdd7426d5cdd8dfc3d3038dc473115882f052b23f5f3'
}
$client = [Net.Http.HttpClient]::new()
$client.Timeout = [TimeSpan]::FromSeconds(25)
function Source([string] $name) {
    $data = if ($SourceDirectory) {
        [IO.File]::ReadAllBytes((Join-Path $SourceDirectory $name))
    } else {
        $client.GetByteArrayAsync($source[$name]).GetAwaiter().GetResult()
    }
    # PowerShell can enumerate byte arrays returned by a command expression.
    [byte[]] $bytes = $data
    $sum = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes)).ToLowerInvariant()
    if ($sum -ne $expected[$name]) { throw "Unexpected SHA256 for $name; review source provenance" }
    $hash[$name] = $sum
    return $utf8.GetString($bytes).TrimStart([char]0xfeff)
}
$vs = [string][char]0xfe0f
function Annotations([string] $lang) {
    $map = [Collections.Generic.Dictionary[string,object]]::new([StringComparer]::Ordinal)
    foreach ($container in "derived-$lang.xml", "annotations-$lang.xml") {
        $settings = [Xml.XmlReaderSettings]::new()
        $settings.DtdProcessing = [Xml.DtdProcessing]::Ignore
        $reader = [Xml.XmlReader]::Create([IO.StringReader]::new((Source $container)),$settings)
        $xml = [Xml.XmlDocument]::new()
        $xml.XmlResolver = $null
        try { $xml.Load($reader) } finally { $reader.Dispose() }
        foreach ($node in $xml.SelectNodes('/ldml/annotations/annotation')) {
            $cp = $node.GetAttribute('cp').Replace($vs,'')
            $value = $node.InnerText.Trim()
            if (!$cp -or !$value -or $value -eq '↑↑↑') { continue }
            if (!$map.ContainsKey($cp)) { $map[$cp] = @{Name='';Terms=''} }
            if ($node.GetAttribute('type') -eq 'tts') { $map[$cp].Name = $value }
            else { $map[$cp].Terms = $value }
        }
    }
    return ,$map
}
function RustString([string] $str) {
    '"'+$str.Replace('\','\\').Replace('"','\"').Replace([string][char]10,'\n').Replace([string][char]13,'\r').Replace([string][char]9,'\t')+'"'
}
$groups = [ordered]@{
    'Smileys & Emotion' = @('smileys','Смайлы и эмоции','😀')
    'People & Body' = @('people','Люди и жесты','👋')
    'Component' = @('components','Оттенки и компоненты','🎨')
    'Animals & Nature' = @('nature','Животные и природа','🐻')
    'Food & Drink' = @('food','Еда и напитки','🍎')
    'Travel & Places' = @('travel','Путешествия и места','🚗')
    'Activities' = @('activities','Занятия и спорт','⚽')
    'Objects' = @('objects','Предметы','💡')
    'Symbols' = @('symbols','Символы','❤️')
    'Flags' = @('flags','Флаги','🏁')
}
try {
    $list = Source 'emoji-test.txt'
    if ($list -notmatch '(?m)^# Version: 18\.0\s*$') { throw 'Wrong Unicode Emoji release' }
    $en = Annotations 'en'
    $ru = Annotations 'ru'
    $group = ''
    $records = [Collections.Generic.List[string]]::new()
    $spans = [Collections.Generic.List[string]]::new()
    $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    $start = 0
    $localeRu = [Globalization.CultureInfo]::GetCultureInfo('ru')
    $tonePattern = '[\uD83C][\uDFFB-\uDFFF]'
    function GroupSpan($name, $start) {
        if (!$name) { return }
        if (!$groups.Contains($name)) {throw "Unknown Unicode group: $name"}
        $g = $groups[$name]
        $spans.Add("    ($(RustString $g[0]), $(RustString $g[1]), $(RustString $g[2]), $start, $($records.Count - $start)),")
    }
    foreach ($line in $list -split "`n") {
        if ($line -match '^# group: (.+?)\s*$') {
            GroupSpan $group $start
            $group = $Matches[1]
            $start = $records.Count
            continue
        }
        if ($line -notmatch '^([0-9A-F ]+);\s*(fully-qualified|component)\s*#\s+\S+\s+E[0-9.]+\s+(.+?)\s*$') { continue }
        $code = $Matches[1].Trim()
        $official = $Matches[3]
        $seq = -join (($code -split '\s+') | ForEach-Object {[char]::ConvertFromUtf32([Convert]::ToInt32($_,16))})
        if (!$seen.Add($seq)) { throw "Duplicate code sequence $code" }
        $k = $seq.Replace($vs,'')
        $base = [regex]::Replace($k,$tonePattern,'')
        $e = if ($en.ContainsKey($k)) {$en[$k]} elseif ($en.ContainsKey($base)) {$en[$base]} else {@{}}
        $r = if ($ru.ContainsKey($k)) {$ru[$k]} elseif ($ru.ContainsKey($base)) {$ru[$base]} else {@{}}
        $short = if ($r.Name) {$r.Name} else {$official}
        $terms = (($official, $e.Name, $e.Terms, $r.Name, $r.Terms) |
            Where-Object {$_} |
            ForEach-Object { [regex]::Matches($_.ToLower($localeRu).Replace('ё','е'),'[\p{L}\p{N}]+').Value } |
            Select-Object -Unique) -join ' '
        $records.Add("    ($(RustString $seq), $(RustString $short), $(RustString $terms)),")
    }
    GroupSpan $group $start
    if ($spans.Count -ne 10 -or $records.Count -ne 3972) { throw "Unexpected data: $($spans.Count) groups and $($records.Count) rows" }
    $result = [Collections.Generic.List[string]]::new()
    $result.Add('// Generated by scripts/generate-emoji-catalog.ps1; do not edit.')
    $result.Add('// Unicode Emoji 18.0 and CLDR release-49. License: Unicode-3.0; see Emoji-LICENSE.txt.')
    foreach ($key in $source.Keys) {
        $result.Add("// $key SHA256=$($hash[$key])")
    }
    $result.Add('pub(super) const GROUPS: &[(&str, &str, &str, usize, usize)] = &[')
    $result.AddRange($spans)
    $result.Add('];')
    $result.Add('pub(super) const ROWS: &[(&str, &str, &str)] = &[')
    $result.AddRange($records)
    $result.Add('];')
    [IO.File]::WriteAllText([IO.Path]::GetFullPath($Output),($result -join "`n")+"`n",$utf8)
    "Generated $($records.Count) sequences across $($spans.Count) groups in $Output"
} finally { $client.Dispose() }
