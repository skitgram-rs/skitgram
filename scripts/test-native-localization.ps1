# Fresh synthetic inputs only; no device, shell notifications or application.
[CmdletBinding()]
param([string]$ScratchRoot = [IO.Path]::GetTempPath())
$ErrorActionPreference = 'Stop'
$root = Join-Path (Resolve-Path -LiteralPath $ScratchRoot).Path ('skitgram-native-copy-test-' + [Guid]::NewGuid().ToString('N'))
$checker = Join-Path $PSScriptRoot 'check-native-localization.ps1'
$utf8 = [Text.UTF8Encoding]::new($false)
$lf = [char]10

function Write-Fixture([string]$Relative, [string]$Content) {
    $file = Join-Path $root $Relative
    $null = [IO.Directory]::CreateDirectory((Split-Path -Parent $file))
    [IO.File]::WriteAllText($file, $Content, $utf8)
}
function Expect-Failure([string]$Name, [string]$Message, [scriptblock]$Run) {
    $failure = $null
    try { $null = & $Run } catch { $failure = $_ }
    if (!$failure -or !("$failure").Contains($Message)) { throw "Expected $Name failure [$Message], got [$failure]." }
    "PASS rejection: $Name"
}

$java = @'
private static final String DEFAULT_NOTICE_LOCALE = "ru";
    static void setAppLocale(String tag) {
        appLocaleTag = "en".equals(tag) ? tag : DEFAULT_NOTICE_LOCALE;
    }
'@
for ($i = 1; $i -le 20; $i++) { $java += $lf + ('text(context, "notice_{0:00}", "stub");' -f $i) }
$rust = @'
enum Language {
    #[default]
    Russian,
    English,
    German,
}
pub(crate) const RELEASE_LANGUAGES: &[Language] = &[Language::Russian];
impl Language {
    pub(crate) fn tag(self) -> &'static str {
        match self {
            Self::Russian => "ru",
            Self::English => "en",
            Self::German => "de",
        }
    }
}
'@
$window = @'
export global WindowsShellCopy {
    out property <string> new-message: @tr("native.windows.notice.new-message" => "Message {}");
    out property <string> open-app: @tr("native.windows.tray.open-app" => "Open");
    out property <string> quit-app: @tr("native.windows.tray.quit-app" => "Quit");
}
'@
$template = @'
msgctxt "native.windows.notice.new-message"
msgid "Message {}"
msgstr ""

msgctxt "native.windows.tray.open-app"
msgid "Open"
msgstr ""

msgctxt "native.windows.tray.quit-app"
msgid "Quit"
msgstr ""
'@
$po = @'
msgctxt "native.windows.notice.new-message"
msgid "Message {}"
msgstr ""
"Translated {}"

msgctxt "native.windows.tray.open-app"
msgid "Open"
msgstr "Translated Open"

msgctxt "native.windows.tray.quit-app"
msgid "Quit"
msgstr "Translated Quit"
'@
$xml = '<resources>' + $lf + '<string name="notice_01">Found %1$s: %2$d</string>'
for ($i = 2; $i -le 20; $i++) { $xml += $lf + ('<string name="notice_{0:00}">Item</string>' -f $i) }
$xml += $lf + '</resources>'
$translated = $xml.Replace('Found %1$s: %2$d', 'Number %2$d, name %1$s')
$appXml = '<resources>'
$appJavaA = ''; $appJavaM = ''
for ($i = 1; $i -le 8; $i++) {
    $name = 'app_media_{0:00}' -f $i
    $appXml += $lf + ('<string name="{0}">App caption</string>' -f $name)
    if ($i -le 3) { $appJavaA += $lf + ('appText(this, "{0}");' -f $name) }
    else { $appJavaM += $lf + ('toast("{0}");' -f $name) }
}
$appXml += $lf + '</resources>'

Write-Fixture 'src/i18n.rs' $rust
Write-Fixture 'android/NativeNotices.java' $java
Write-Fixture 'android/SkitActivity.java' $appJavaA
Write-Fixture 'android/MediaHub.java' $appJavaM
Write-Fixture 'ui/windows-shell-copy.slint' $window
Write-Fixture 'i18n/telegram-rust-desktop.pot' $template
Write-Fixture 'i18n/ru/LC_MESSAGES/telegram-rust-desktop.po' $po
Write-Fixture 'android/res/values/strings-notices.xml' $xml
Write-Fixture 'android/res/values-ru/strings-notices.xml' $translated
Write-Fixture 'android/res/values/strings-app-native.xml' $appXml
Write-Fixture 'android/res/values-ru/strings-app-native.xml' $appXml
$xmlDraft = 'draft/strings-notices.xml'
$appDraft = 'draft/strings-app-native.xml'
$poDraft = 'draft/de.po'
Write-Fixture $xmlDraft $translated
Write-Fixture $appDraft $appXml
Write-Fixture $poDraft $po
$stage = { & $checker -Root $root -StageLocale de -AndroidDraft (Join-Path $root $xmlDraft) -WindowsDraft (Join-Path $root $poDraft) }
$stageFull = { & $checker -Root $root -StageLocale de -AndroidDraft (Join-Path $root $xmlDraft) -AndroidAppDraft (Join-Path $root $appDraft) -WindowsDraft (Join-Path $root $poDraft) }
$prod = { & $checker -Root $root }
$production = (& $prod) -join $lf
if (!$production.Contains('PRODUCTION NATIVE COPY PASS: shipped [ru]; 28 Android IDs (20 notice + 8 app-facing)')) {
    throw 'Expected full production baseline PASS.'
}
$partial = (& $stage) -join $lf
if (!$partial.Contains('STAGE PARTIAL: de') -or !$partial.Contains('8 Android app captions NOT CHECKED') -or !$partial.Contains('not shipped')) {
    throw 'A notice-only staged result must not claim full native copy or production readiness.'
}
$staged = (& $stageFull) -join $lf
if (!$staged.Contains('STAGE PASS: de (28 Android IDs') -or !$staged.Contains('not shipped; Android Java gate excludes it')) {
    throw 'Full native stage validation must not claim production readiness.'
}
'PASS production baseline, legacy partial stage and full stage (incl. reordered Android placeholders and multiline PO)'

Write-Fixture $xmlDraft ($translated.Replace('<string name="notice_02">Item</string>', ''))
Expect-Failure 'missing Android id' 'missing=[notice_02]' $stage
Write-Fixture $xmlDraft ($translated.Replace('</resources>', '<string name="notice_02">Again</string></resources>'))
Expect-Failure 'duplicate Android id' "duplicate Android resource 'notice_02'" $stage
Write-Fixture $xmlDraft ($translated.Replace('<string name="notice_02">Item</string>', '<string name="notice_02">@empty</string>'))
Expect-Failure 'explicitly empty Android copy' "'notice_02' is explicitly empty" $stage
Write-Fixture $xmlDraft ($translated.Replace('%1$s','%1$d'))
Expect-Failure 'Android placeholder drift' 'does not preserve placeholders' $stage

Write-Fixture $xmlDraft $translated
Write-Fixture $poDraft ('#, fuzzy' + $lf + $po)
Expect-Failure 'fuzzy Windows copy' "context 'native.windows.notice.new-message' is fuzzy" $stage
Write-Fixture $poDraft ($po.Replace('Translated {}', 'Translated'))
Expect-Failure 'Windows placeholder drift' 'does not preserve Slint placeholders' $stage
Write-Fixture $poDraft $po
Write-Fixture $appDraft ($appXml.Replace('<string name="app_media_02">App caption</string>', ''))
Expect-Failure 'missing Android app id' 'missing=[app_media_02]' $stageFull
Write-Fixture $appDraft ($appXml.Replace('</resources>', '<string name="app_media_02">Again</string></resources>'))
Expect-Failure 'duplicate Android app id' "duplicate Android resource 'app_media_02'" $stageFull
Write-Fixture $appDraft $appXml
Expect-Failure 'staged locale not shipped' 'not in RELEASE_LANGUAGES' { & $checker -Root $root -RequireReleaseLocale de }
Write-Fixture 'src/i18n.rs' ($rust.Replace('&[Language::Russian]', '&[Language::Russian, Language::German]'))
Expect-Failure 'Rust list ahead of Java gate' "Released locale 'de' falls back through the Java notice gate" $prod
'Native copy fixture: 3 positive paths, 8 malformed copy cases, 2 release-gate rejections.'
