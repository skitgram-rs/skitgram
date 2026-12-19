# Settings reference audit

Local reference capture basenames below have prefix photo_2026-12-12_; (2) is part of the name. The originals stay local. The audit compares screen paths and shipped bindings, not any account's values. Both release targets use public-client and the same live TelegramPage → AccountPane → Details; compact reaches SettingsMenu through ProfilePage, Windows wide keeps the master column. The offline demo is not evidence that a TDLib action works.

| iOS captures | Feature | Current SkitGram binding / gap |
|---|---|---|
| 04-28-02 | Settings overview | Live navigation, profile and eight routes. Grouped cards, section IDs and wide/compact behavior are separate from iOS system chrome. |
| 04-28-24 (2), 04-28-26 | Appearance | Real four dark presets, two custom colours with contrast validation, chat preview, three text sizes, graphics level and transition motion. Ref design encourages visible presets, grouped choices and a close preview. No light/system schedule, image wallpaper picker or OS-specific home icon selector. |
| 04-28-18, 04-28-20 | Notifications | Real TDLib account mutes for personal chats/groups/channels, unread badge and platform notification controls. No in-app exceptions/tone editor or reset-all. Do not copy iOS OS permission surfaces. |
| 04-28-20 (2), 04-28-21, 04-28-24 | Privacy | Local auto-read toggle. Account phone visibility and inactivity interval are read-only; editors for visibility/activity/photo/forwarding/calls, blocked list and 2FA are absent here. Face ID is not a Windows/Android feature. |
| 04-28-22 (2), 04-28-22 | Data and storage | Real GIF/video-note autoplay and preload, fast storage total and Windows explicit save destination. Missing per-network usage, Wi‑Fi/mobile download rules, cache policy and Android gallery export rule. The current stats are not equivalent to clearable cache. |
| 04-28-15, 04-28-16 | Devices | Real active-session read/refresh and confirmed local sign-out. Sessions are serialized into one fixed row; no per-device rows, remote termination or QR linking. |
| 04-28-16 (2), 04-28-17, 04-28-18 (2), 04-28-19 | Folders | Live TDLib list and navigation. No folder creation, membership editor, reordering or sharing from this settings screen. |
| 04-28-29 | Language | Tracked independently in item 18; the original row displayed only Russian. Interface language is not chat translation or keyboard language. |
| 04-28-28, 04-28-29 (2), 04-28-31 | Premium/Stars | Real read-only Premium flag; no Stars purchases or management here. iOS purchasing screens are not a target. |

## Staged changes

1. **Appearance:** group theme, chat typography and graphics; show the saved selections and the same palette in the preview; keep the existing colour validation, persistence and Back/IME focus paths. Do not add dummy choices.
2. **Data and storage:** use a readable breakdown and separate app-local controls from retrieved statistics, keep permissions, downloads and destructive cache actions unchanged.
3. **Devices:** render a typed read-only list of the current/other devices instead of a fixed-height text blob, with refresh and honest loading/error states. Test with synthetic sessions only, and do not add termination or QR linking in this stage.

Keep gesture/scroll mechanics, system notifications, the tray, toggle optics and localization in their own work items. Prefer real route tests with simulated geometry and input; an offscreen Android-layout fixture is not a physical Android or high-refresh performance measurement.

## Progress after this baseline

- **Appearance:** Theme, chat text and graphics now have separate groups. The preview follows the saved theme and text size; custom colours are validated and do not leave a focused field behind when the editor closes. Verified in three isolated Slint layouts. Light/system themes and image wallpaper selection are still absent.
- **Data and storage:** The existing approximate TDLib figures have their own refresh, explicit loading/error and separate file-size, database-size and file-count rows. Unknown is not zero. Existing autoplay/preload and Windows save preferences remain separate. Verified with synthetic TDLib responses and two software-rendered layouts; no disk scan or clearing feature was added. Per-network statistics and download rules and cache policies remain gaps.
- **Devices:** The new read-only list uses individual rows in TDLib order, marks the current session, and handles empty/error/retry without forwarding session IDs, IPs or locations to the UI. Local sign-out confirmation is unchanged. Verified with synthetic sessions and two software-rendered layouts; QR linking and remote session actions remain absent.

- **Privacy:** Local auto-read is unchanged. The separate account values show phone-visibility categories and account inactivity days, with independent read/error/unknown states and no stale value displayed while refreshing. Neither field edits the account; phone numbers and exception IDs are not passed to the view. Four synthetic TDLib tests and two software-rendered layouts passed.

Full Windows/Android settings acceptance and Android system Back/IME checks are still open. Account privacy editors, folder editors, notification exceptions and Premium management remain gaps. Localization is tracked separately.
