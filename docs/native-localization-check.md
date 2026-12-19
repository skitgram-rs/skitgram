# Native localization check

Run the static check from the repository root with PowerShell 7:

    pwsh -NoProfile -File scripts/check-native-localization.ps1

The default **production** check reads the Rust release list, the Android notice
copy gate and resources, and WindowsShellCopy plus its POT/PO entries. It checks
28 Android IDs (20 notice + 8 app-facing) and 3 Windows toast/tray contexts.
English uses the source
Slint copy and the default Android resources. To require a particular locale to
already be enabled, add `-RequireReleaseLocale <tag>`. A locale listed in Rust
that still falls back through the Java notice gate fails this check.

Check explicitly selected **drafts** without shipping anything:

    pwsh -NoProfile -File scripts/check-native-localization.ps1 -StageLocale de -AndroidDraft docs/localization-drafts/android/values-de/strings-notices.xml -AndroidAppDraft docs/localization-drafts/android/values-de/strings-app-native.xml -WindowsDraft docs/localization-drafts/de.po

Omitting `-AndroidAppDraft` still checks the notice XML and Windows labels, but
reports **STAGE PARTIAL**: the eight app-facing Android captions were not
checked. A full staged PASS still does not make a locale release-ready or select
it; the result reports whether it is blocked by the Java or Rust gate. Windows
drafts without their three current native contexts fail: sync the POT and
translate those contexts rather than copying blank/fuzzy entries. Only English
may omit a staged PO.

The checker compares exact Android resource IDs and format arguments, empty or
duplicate copy, and exact Windows contexts, English source text, placeholders
and fuzzy flags. Review the bounded Java language expression in the same change
that updates its policy. Do not widen it before a candidate's Android XML is
complete. These checks do **not** attest translation quality, app coverage,
restart behavior, focus changes, displayed notifications or native channel
names. Existing Android channel names remain unchanged.

Synthetic tests (temporary files only):

    pwsh -NoProfile -File scripts/test-native-localization.ps1

Pass `-ScratchRoot <existing-folder>` to put the small fixtures on another drive.
No Android SDK, package build, operating-system setting changes, or app needed.
