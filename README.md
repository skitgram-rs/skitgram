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

1. Get your own `API_ID` and `API_HASH` at [my.telegram.org](https://my.telegram.org/apps). Copy `.secrets.example` to `.secrets` and fill in both fields, without quotes.
2. Run `./scripts/fetch-tdlib.ps1` in PowerShell 7. The script downloads the TDLib 1.8.61 archives for Windows, Android and Linux, checks their SHA-256 hashes and unpacks the libraries into `target/tdlib`.
3. Build for your platform. The paths below assume the default `CARGO_TARGET_DIR`.

### All three Public artifacts on Windows

Run `./scripts/build-release.ps1` from PowerShell after completing the setup above and the Android prerequisites below. It builds the current working tree, including local edits. It runs the existing Windows smoke tests and Android signing checks, then copies the versioned Portable EXE, Windows x64 ZIP and ARM64 APK to `outputs/release`. Use `-CheckOnly` to check paths and toolchains, `-AndroidOnly` for the APK alone or `-OutputDir <path>` to change the destination.

The defaults use the SDK and Java environment variables and Cargo's target directory. To keep build caches on another drive, create an ignored `scripts/build-release.local.json` with optional path overrides. Use absolute paths. For example

```json
{
  "Sdk": "C:/Android/sdk",
  "Ndk": "C:/Android/sdk/android-ndk-r28c",
  "JavaHome": "C:/Java/jdk-21",
  "WindowsTarget": "C:/Build/SkitGram/windows",
  "AndroidTarget": "C:/Build/SkitGram/android"
}
```

If `pwsh.exe` is missing from PATH in Windows PowerShell 5.1, set `PowerShell` to its absolute path in that file. To select a specific MSVC installation, set `Msvc`, `WindowsKit` and `WindowsKitVersion` together. Keep signing keys and API credentials out of the config file and Git.

### Windows

```powershell
./scripts/package-private.ps1 -PublicClient
./target/Public-windows/SkitGram.exe
```

The script checks that TDLib loads and that a temporary database opens, then creates a ZIP archive and a portable EXE. To run the client from the folder, keep the DLLs next to the EXE.

### Android

Install [JDK 21](https://adoptium.net/temurin/releases/?version=21), Android SDK Platform 35, [Build Tools 35.0.0](https://developer.android.com/tools/releases/build-tools) and NDK r28c. Set `JAVA_HOME`, `ANDROID_HOME` and `ANDROID_NDK_HOME`.

```powershell
rustup target add aarch64-linux-android
./android/build.ps1 -PublicClient
```

The APK appears in `target/apk`. For the demo, run `./android/build.ps1` without TDLib and Telegram keys. The Android script currently runs on Windows only. It creates the signing key in `%LOCALAPPDATA%\SkitGram`. To install updates over an existing installation, keep that key and its `.p12.xml` file, which is tied to your Windows profile.

### Linux

Tested on Ubuntu 24.04. Install a C toolchain and the libraries that the renderer and windowing code use:

```sh
sudo apt install build-essential pkg-config libfreetype-dev libx11-dev \
    libfontconfig1 libxkbcommon-x11-0 libwayland-client0 libegl1 libgles2
```

With [PowerShell 7](https://learn.microsoft.com/powershell/scripting/install/install-ubuntu) installed for the TDLib script:

```sh
pwsh ./scripts/fetch-tdlib.ps1
cargo build --locked --release --features public-client
cp target/tdlib/linux/libtdjson.so target/release/
./target/release/telegram-rust-desktop
```

The client loads `libtdjson.so` from the folder of its executable. Linux builds are not packaged yet.

### Keep your keys private

**Do not publish builds or the Cargo cache.** The `public-client` and `private-client` builds embed your Telegram credentials in the binaries, where they can be extracted. Never commit keys, sessions, databases, logs, screenshots or personal references to Git.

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
