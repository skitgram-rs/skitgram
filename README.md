# SkitGram

An unofficial, cross-platform Telegram client written in Rust, with an adaptive interface modelled on iOS.

SkitGram runs on Windows x64 and Android ARM64, and builds on Linux x86_64. The interface is written in [Slint](https://slint.dev), the client logic in Rust, and all Telegram traffic goes through the official [TDLib](https://github.com/tdlib/td) library. The project is in active development.

SkitGram is not affiliated with, endorsed by or connected to Telegram.

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev)

## Highlights

- **One interface, adapted to the device.** On a phone, and in a desktop window about as narrow as a phone, SkitGram looks and behaves like the mobile app. A wide desktop window gets its own layout, with the chat list and the conversation side by side.
- **Liquid glass.** Toolbars, tab bars, buttons and menus are glass surfaces. A patched Skia renderer (`vendor/slint-skia`) blurs and refracts the content under them, using shapes and materials adapted from [rust-glass](https://github.com/MasterKPG/rust-glass). Moving glass drops stay joined by metaball necks, and pressed glass stretches towards the finger.
- **Three graphics levels**, picked from the device class like in the official Android client and adjustable in settings: flat translucent controls, lit glass with blur, and liquid glass with refraction.
- **Continuous corners.** Rounded rectangles use the curvature-continuous corner shape of iOS, while circles stay circles.
- **Smooth history.** The message list is virtualised, keeps the visible messages still while media above them loads, and scrolls with inertia under the finger or the mouse wheel.
- **Low idle cost.** The TDLib loop sleeps until a command or a network event arrives, and the renderer draws no frames while nothing moves.
- **Experimental plugin API** for data-only extensions (see `plugins/`).

## Running the demo

The demo uses made-up chats, keeps every change in memory and needs neither Telegram keys nor TDLib. From the repository root:

```sh
cargo run --locked
```

You need stable Rust 1.90 or newer. On Windows, install the MSVC toolchain with the Visual Studio Build Tools (C++ workload and Windows SDK). On Linux, install the system packages listed under [Linux](#linux).

## Building the client

Run commands from the **repository root**. Use [the demo](#running-the-demo) to work on the UI without Telegram credentials. For the real client, choose a path below.

| Goal | Start here |
| --- | --- |
| Rebuild on a configured Windows PC | [Quick build](#quick-build) |
| Set up a fresh checkout | [First build](#first-build) |
| Build only the Windows EXE and ZIP | [Windows only](#windows-only) |
| Configure the Android tools or build a demo APK | [Android setup](#android-setup) |
| Run a Linux desktop build | [Linux](#linux) |
| Fix a failed build | [Troubleshooting](#troubleshooting) |

### Quick build

On a configured Windows x64 machine, run these two commands in PowerShell. Windows PowerShell 5.1 can launch the wrapper if it can find PowerShell 7.

```powershell
.\scripts\build-release.ps1 -CheckOnly
.\scripts\build-release.ps1
```

The first command checks paths, required files, the Rust Android target and Cargo metadata without compiling. It does not validate the contents of your API credentials or try signing. The second builds **your current files**, including uncommitted edits. It does not pull from GitHub, publish a release or install anything on your phone.

For subsequent builds, pick one command per run.

| Command | Result |
| --- | --- |
| `.\scripts\build-release.ps1` | Portable EXE, x64 ZIP and signed ARM64 APK |
| `.\scripts\build-release.ps1 -AndroidOnly` | Just the APK, skipping the Windows client build and DLL checks |
| `.\scripts\build-release.ps1 -AndroidOnly -CheckOnly` | Check Android prerequisites without building |
| `.\scripts\build-release.ps1 -OutputDir Z:\SkitGram\release` | All three files in a different directory |

By default, the wrapper writes to `outputs\release`. For example, version `0.9.0`, build `1` produces:

```text
outputs/release/
  SkitGram-0.9.0-b1-Public-Portable.exe
  SkitGram-0.9.0-b1-Public-Windows-x64.zip
  SkitGram-0.9.0-b1-Public-arm64.apk
```

The source of the public three-part version is `[package].version` in Cargo.toml (update the matching Cargo.lock package when changing it). Release packaging automatically allocates the next build number, including when a single packager runs directly. A combined release reserves **one** number for both platforms. This example embeds Android `versionName=0.9.0`, `versionCode=9000001`, and Windows file version `0.9.0.1` in both the inner EXE and the portable EXE. The Android code is `((major * 100 + minor) * 100 + patch) * 10000 + build`; major 0..20, minor/patch 0..99, build 1..9999.

For separate Windows/Android jobs, reserve once with `$n = .\scripts\new-release-id.ps1` and pass `-BuildNumber $n` to both packagers. Pass the same number to retry the same release; never reuse it for different published content. Number allocation uses a locked counter per version under `%LOCALAPPDATA%\SkitGram\release-ids`. Back it up when moving build machines; distributed CI must supply one shared, increasing build number per release. Cargo build/test and `-CheckOnly` never increment it or modify tracked version files.

The wrapper builds Windows first, then Android. It copies the requested files only after all requested packaging steps succeed and checks each copy by SHA-256. **A failed build can leave an older release in the destination.** New automatic builds get different names; deliberately repeating the same explicit build number overwrites its matching filenames. Use a separate `-OutputDir` for comparisons.

### First build

#### 1. Get the source and desktop tools

If you already have this branch checked out, keep your current checkout. To clone the Liquid Glass branch from scratch, run

```sh
git clone --branch codex/liquid-glass https://github.com/skitgram-rs/skitgram.git
cd skitgram
git status -sb
```

Install [Git](https://git-scm.com/downloads), [Rust via rustup](https://rustup.rs/), [PowerShell 7](https://github.com/PowerShell/PowerShell/releases) and `curl`. Keep `Cargo.lock` and the patched Slint crates in `vendor/`. On Linux, follow [Linux](#linux) for the platform packages and complete step 2.

On Windows, install [Visual Studio 2022 Build Tools](https://visualstudio.microsoft.com/downloads/) with **Desktop development with C++**, the x64 MSVC toolset and a Windows SDK. Rust uses these to build host tools even when the final target is Android. Open a fresh PowerShell 7 terminal.

```powershell
rustup toolchain install stable-x86_64-pc-windows-msvc
$env:RUSTUP_TOOLCHAIN = 'stable-x86_64-pc-windows-msvc'
rustc --version
cargo --version
Get-Command git, pwsh, curl.exe
```

#### 2. Configure Telegram and TDLib

Request your own API credentials at [my.telegram.org/apps](https://my.telegram.org/apps). In PowerShell, create the local file once. The guard preserves any existing credentials.

```powershell
if (!(Test-Path -LiteralPath .secrets)) {
    Copy-Item -LiteralPath .secrets.example -Destination .secrets
}
```

Open `.secrets` in an editor. Save it as UTF-8. Replace both placeholders, without quotes, and keep each key on its own line.

```text
API_ID=<positive decimal integer>
API_HASH=<32 hexadecimal characters>
```

**Keep credentials and build outputs private.** Both `public-client` and `private-client` embed the credentials in the binaries. The Public label selects an app edition. Keep `.secrets`, signing files, Cargo build caches, sessions, databases, logs and personal screenshots out of Git.

Fetch the pinned TDLib libraries once per checkout. Run this again if you remove `target/tdlib`.

```powershell
pwsh -NoProfile -File ./scripts/fetch-tdlib.ps1
```

The [fetch script](scripts/fetch-tdlib.ps1) downloads TDLib 1.8.61 for all three platforms, verifies the archive hashes and extracts to **the repository's `target/tdlib/`** even if Cargo uses another drive. Windows uses `bin/`, Android uses `lib/libtdjson.so` and Linux uses `linux/libtdjson.so`.

For a desktop-only build, continue to [Windows only](#windows-only) or [Linux](#linux). For an APK or all three artifacts, complete Android setup.

### Android setup

The Android scripts run on Windows x64. They build for `arm64-v8a` with minimum API 26 and target API 35. They call the SDK tools directly. No Gradle project or attached phone is needed.

1. Install a full [JDK 21](https://adoptium.net/temurin/releases/?version=21) or use the tested JDK 25. Set `JAVA_HOME` to the JDK directory containing `bin\javac.exe`.
2. In Android Studio's **SDK Manager**, note **Android SDK Location**. Under **SDK Platforms**, install Android SDK Platform 35. Under **SDK Tools**, enable **Show Package Details** and select Build-Tools `35.0.0`, NDK (Side by side) `28.2.13676358` (r28c) and Platform-Tools for USB installation. See [Android's NDK installation guide](https://developer.android.com/studio/projects/install-ndk).
3. In PowerShell 7, install the Rust target and point the shell at the actual directories. The example uses Android Studio's usual per-user SDK location. Change it if yours differs.

```powershell
rustup target add aarch64-linux-android --toolchain stable-x86_64-pc-windows-msvc
$env:ANDROID_HOME = Join-Path $env:LOCALAPPDATA 'Android\Sdk'
$env:ANDROID_NDK_HOME = Join-Path $env:ANDROID_HOME 'ndk\28.2.13676358'
$env:ANDROID_BUILD_TOOLS_VERSION = '35.0.0'
if (!$env:JAVA_HOME) {
    $env:JAVA_HOME = Split-Path -Parent (Split-Path -Parent (Get-Command javac.exe).Source)
}
Get-Item "$env:JAVA_HOME\bin\javac.exe", "$env:JAVA_HOME\bin\keytool.exe"
Get-Item "$env:ANDROID_HOME\platforms\android-35\android.jar"
Get-Item "$env:ANDROID_HOME\build-tools\35.0.0\aapt2.exe"
Get-Content "$env:ANDROID_NDK_HOME\source.properties"
```

If you unpacked the NDK manually, use its actual root instead, for example `$env:ANDROID_NDK_HOME = "$env:ANDROID_HOME\android-ndk-r28c"`. It must contain `toolchains\llvm\prebuilt\windows-x86_64\bin\clang.exe`. If `javac.exe` resolves to a launcher or is absent from `PATH`, set `JAVA_HOME` explicitly.

For machines with the [Android command-line tools](https://developer.android.com/tools/sdkmanager) already installed, this is the equivalent package installation command. Set `ANDROID_HOME` and `JAVA_HOME` first, then repeat the file checks above.

```powershell
& "$env:ANDROID_HOME\cmdline-tools\latest\bin\sdkmanager.bat" "--sdk_root=$env:ANDROID_HOME" --install "platforms;android-35" "build-tools;35.0.0" "ndk;28.2.13676358" "platform-tools"
```

Return to [Quick build](#quick-build) to produce all three artifacts. For the APK alone, use

```powershell
.\scripts\build-release.ps1 -AndroidOnly -CheckOnly
.\scripts\build-release.ps1 -AndroidOnly
```

### Save local paths and move build caches

Environment variables assigned in the commands above last for this shell session. To reuse paths across sessions, create `scripts/build-release.local.json`. It is ignored by Git. This PowerShell 7 snippet records the current paths once and leaves existing settings alone.

```powershell
$localFile = '.\scripts\build-release.local.json'
if (!(Test-Path -LiteralPath $localFile)) {
    @{
        PowerShell = (Get-Command pwsh.exe).Source
        Sdk        = $env:ANDROID_HOME
        Ndk        = $env:ANDROID_NDK_HOME
        JavaHome   = $env:JAVA_HOME
    } | ConvertTo-Json | Set-Content -LiteralPath $localFile -Encoding utf8
}
```

Only [build-release.ps1](scripts/build-release.ps1) reads this file. Local paths take priority over environment variables. Use absolute paths and forward slashes or escaped backslashes in JSON. All fields are optional.

| Field | Default or purpose |
| --- | --- |
| `PowerShell` | Path to `pwsh.exe` if Windows PowerShell 5.1 cannot find it on `PATH` |
| `Sdk`, `Ndk`, `JavaHome` | Override `ANDROID_HOME`, `ANDROID_NDK_HOME` and `JAVA_HOME` |
| `WindowsTarget`, `AndroidTarget` | Cargo cache and intermediate package directories. Each defaults to `CARGO_TARGET_DIR`, then `target` |
| `Msvc`, `WindowsKit`, `WindowsKitVersion` | Set all three together for an explicit MSVC environment. Use the versioned `VC/Tools/MSVC/<version>` directory, the Windows Kits root containing `Lib` and `Include`, and the SDK version directory name |

For example, to keep build caches off the project drive, add these fields to the existing JSON object, preserving your other settings.

```json
{
  "WindowsTarget": "Z:/Build/SkitGram/windows",
  "AndroidTarget": "Z:/Build/SkitGram/android"
}
```

`-OutputDir` changes only where the finished files are copied. The scripts still need space for Rust, Skia and the Android tools. On a low-memory PC, set `$env:CARGO_BUILD_JOBS = '2'` before building. The wrapper defaults to four jobs. Keep the caches between builds.

### Windows only

Use PowerShell 7 after steps 1 and 2. This does not require Java or the Android SDK.

```powershell
pwsh -NoProfile -File .\scripts\package-private.ps1 -PublicClient -Target .\target
```

The packager runs `--tdlib-check` on both the unpacked executable and the portable launcher. The Private edition also runs `--session-check`. With the explicit target above you get

- `target\SkitGram-Public-Portable.exe` — a single launcher with the native libraries bundled.
- `target\SkitGram-Public-Windows-x64.zip` — extract the archive before running `SkitGram.exe`.
- `target\Public-windows\SkitGram.exe` — runs directly with the DLLs beside it.

Add `-DebugBuild` for a debug client. Omitting `-PublicClient` selects the Private edition.

#### Fast Windows previews

For repeated UI edits, run this from the repository root in PowerShell 7. Choose a target directory with room for a separate Cargo cache and reuse it across builds.

```powershell
pwsh -NoProfile -File .\scripts\package-private.ps1 -PublicClient -Preview -Target Z:\Build\SkitGram
& 'Z:\Build\SkitGram\Public-preview\SkitGram.exe'
```

Close the preview before rebuilding. Keep the executable beside its DLLs. The script reads the MSVC paths from `scripts/build-release.local.json` if present. For animated emoji, set `SKITGRAM_RLOTTIE_NATIVE_DIR` as described in [the TGS guide](docs/rlottie-tgs.md) and add `-AnimatedTgs`. Keep the feature flags unchanged for cache reuse.

The first preview compiles dependencies. Subsequent previews use incremental compilation, skip ThinLTO and skip ZIP and Portable packaging. Preview builds still check TDLib and leave the release counter and release output alone. They default to one Cargo job on memory-constrained machines. Use a release build for frame timing and distribution.

### Direct APK builds and installation

The library defaults to an rlib for desktop. The Android script uses `cargo rustc --lib --crate-type cdylib` to build just the shared library for the APK.

To call [android/build.ps1](android/build.ps1) directly, set the Android environment variables in the same terminal first. The direct script uses its own arguments and environment. These commands are alternatives.

```powershell
# Public with Telegram access
pwsh -NoProfile -File .\android\build.ps1 -PublicClient -Target .\target

# Offline demo with made-up chats, no .secrets or TDLib required
pwsh -NoProfile -File .\android\build.ps1 -Target .\target
```

With this target the final files are `target\apk\SkitGram-Public-arm64.apk` and `target\apk\SkitGram-arm64.apk` respectively. The script runs `apksigner verify` and checks ZIP alignment. Install the final signed APK. `base.apk` and `aligned.apk` are intermediate files.

For quick UI iterations, add `-Preview` to the direct APK command. This uses the incremental profile and writes to `target\apk-preview`. A Public preview still uses the Public application ID, signing key and build counter, so installing it updates the same app. Use a newer build number when returning to a release APK.

**Keep the signing identity.** On the first Public build the script creates `public-beta.p12` and `public-beta.p12.xml` in `%LOCALAPPDATA%\SkitGram`. The XML contains a password protected by Windows DPAPI for that Windows user and machine. Keep the pair together and retain access to the original Windows profile. A newly generated key cannot update an app signed with another key. The demo has its own `demo.p12` pair.

For an optional USB update, enable USB debugging, authorize your PC and check that exactly one intended phone is listed as `device`. This example uses the **wrapper's** default output directory and the SDK from the current shell or your local JSON file.

```powershell
$sdk = $env:ANDROID_HOME
if (Test-Path -LiteralPath .\scripts\build-release.local.json) {
    $cfg = Get-Content -Raw .\scripts\build-release.local.json | ConvertFrom-Json
    if ($cfg.Sdk) { $sdk = $cfg.Sdk }
}
$adb = Join-Path $sdk 'platform-tools\adb.exe'
& $adb devices
```

After checking the device, run the following to update `app.skitgram.publicbeta` in place. The update restarts the app and retains its data when the signing identity matches.

```powershell
$meta = cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json
$version = ($meta.packages | Where-Object name -eq 'telegram-rust-desktop').version
& $adb install -r ".\outputs\release\SkitGram-$version-Public-arm64.apk"
```

### Linux

Tested on Ubuntu 24.04. Install a C toolchain and the libraries that the renderer and windowing code use:

```sh
sudo apt install build-essential pkg-config curl libfreetype-dev libx11-dev \
    libfontconfig1 libxkbcommon-x11-0 libwayland-client0 libegl1 libgles2
```

Use the credentials from [step 2](#2-configure-telegram-and-tdlib). With [PowerShell 7](https://learn.microsoft.com/powershell/scripting/install/install-ubuntu) installed, run the fetch command once per checkout. These commands assume the default Cargo target directory.

```sh
pwsh ./scripts/fetch-tdlib.ps1
cargo build --locked --release --features public-client
cp target/tdlib/linux/libtdjson.so target/release/
./target/release/telegram-rust-desktop
```

The client loads `libtdjson.so` from the folder of its executable. Linux builds are not packaged yet.

### Troubleshooting

| Symptom | What to check |
| --- | --- |
| Missing `pwsh.exe` | Install PowerShell 7 or set `PowerShell` in the local JSON file. Launch the lower-level scripts with `pwsh -NoProfile -File`. |
| `link.exe` or `kernel32.lib` missing | Install the MSVC C++ workload and Windows SDK. Start PowerShell 7 from an x64 Visual Studio developer shell, or configure the three MSVC fields above. |
| Missing TDLib files after `cargo clean` | Run `pwsh -NoProfile -File ./scripts/fetch-tdlib.ps1` again. Check the checkout's `target/tdlib` even if the build cache is elsewhere. |
| TDLib SHA-256 mismatch | Retry the fetch with `-Cache` pointing to a fresh directory. If the hash still differs, stop and check the archive source. |
| `Invalid API_ID` or `Invalid API_HASH` | Check the two entries in the repository root's `.secrets`. Use decimal digits for the ID and exactly 32 hexadecimal characters for the hash. |
| Missing `android.jar`, `aapt2.exe` or `clang.exe` | Compare the configured paths with the file checks in Android setup. A stale local JSON setting overrides the shell. |
| `can't find crate for std` on Android | Install `aarch64-linux-android` for `stable-x86_64-pc-windows-msvc` as shown above. |
| Missing signing file or `INSTALL_FAILED_UPDATE_INCOMPATIBLE` | Restore the original signing pair under the original Windows account. Uninstalling the app can erase its local data. |
| Long pause at `Compiling telegram-rust-desktop` | Release builds use thin LTO and one codegen unit. Check `Get-Process rustc` twice for increasing CPU time before restarting a build. |

## Development

```sh
cargo fmt --check
cargo test --locked --lib
cargo test --locked --lib --features public-client,history-lab
cargo run --locked --release --example history_bench --features public-client,history-lab -- 500 viewer
```

The first test run covers the demo, navigation and rendering. The second covers update handling, history, media and the plugin API. `history-lab` builds with empty credentials, so use it only for tests and examples.

`history_bench` also takes `anchor`, `lists` and `updates` in place of `viewer`. The `drag` scenario simulates a finger and needs `SKITGRAM_COMPACT=1` set first. With the same variable, `100 ime 32` checks the last message against the edge of the on-screen keyboard over 32 frames. `500 chat-scroll 100` measures chat list scrolling. `python scripts/history_bench.py --help` runs series of measurements. Compare numbers only on the same machine and build profile, since these runs render in software on synthetic data.

To measure a phone, run `python scripts/android_perf.py --seconds 45` (add `--adb <path>` if needed), open SkitGram and repeat the same route through the chat list, a conversation and the tabs. The script records memory (PSS, RSS) and frame intervals while the app is in the foreground.

- The interface lives in `ui/`, the demo in `src/lib.rs` and `src/demo_data.rs`, and the Telegram client in `src/telegram/live.rs` and `src/telegram/live/`. Keep network requests and decoding off the UI thread.
- When changing the history view, check that the position holds while older messages load, in both window sizes. The `classic-history` feature builds the previous implementation for comparison.
- Read the [Android patch notes](vendor/slint-android/SKITGRAM.md) and the [renderer patch notes](vendor/slint-skia/SKITGRAM.md) before updating Slint.
- Use only made-up data in tests and examples.

## Contributing

Forks, issues and pull requests are welcome. By opening a pull request you agree that your contribution is distributed under the project license.

## License

SkitGram is distributed under the [PolyForm Noncommercial License 1.0.0](LICENSE.md). In short:

- You may use, copy, fork, modify and redistribute the code, and propose changes, for any noncommercial purpose, without limit.
- You may not sell the software or use it for any commercial purpose.
- Every copy and every fork must keep the license and its `Required Notice` line, which names this project as the original source. You may not present the code as your own.

This summary is for convenience. The license text is what applies.

Third-party components keep their own licenses:

- Slint and the patched Slint crates in `vendor/` are used under the Slint Royalty-free License 2.0 (`vendor/*/LICENSES`).
- The rust-glass code in `vendor/slint-skia/rust_glass` is under the MIT license (`LICENSE-MIT` there).
- TDLib is under the Boost Software License 1.0.
- Inter is under the SIL Open Font License 1.1 (`ui/fonts/OFL.txt`).
- The Noto Emoji images are under the Apache License 2.0 (`ui/emoji/Emoji-LICENSE.txt`).
