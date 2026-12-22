# The caller restores PATH/LIB/INCLUDE when it leaves the build scope.
function Set-SkitGramWindowsToolchain($Settings) {
    if (!$Settings.Msvc) { return }
    $vc = $Settings.Msvc
    $kit = $Settings.WindowsKit
    $v = $Settings.WindowsKitVersion
    foreach ($file in "$vc\bin\Hostx64\x64\link.exe", "$kit\Lib\$v\um\x64\kernel32.lib") {
        if (!(Test-Path -LiteralPath $file -PathType Leaf)) { throw "Missing Windows build prerequisite: $file" }
    }
    $env:PATH = "$vc\bin\Hostx64\x64;$kit\bin\$v\x64;$env:PATH"
    $env:LIB = "$vc\lib\x64;$kit\Lib\$v\um\x64;$kit\Lib\$v\ucrt\x64"
    $env:INCLUDE = "$vc\include;$kit\Include\$v\ucrt;$kit\Include\$v\shared;$kit\Include\$v\um;$kit\Include\$v\winrt"
}
