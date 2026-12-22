# Optional Telegram TGS previews

Normal Windows and Android builds unchanged: `animated-tgs` is opt-in. Cargo
does not fetch native code, run CMake, or bundle a new DLL/Android shared
library on its own. Without the feature, the existing static sticker thumbnail
and WebM/GIF behaviour remain. This is a chat and composer preview path, not an
animated custom-emoji keyboard or gallery rollout.

## Prepare and verify

- Upstream: [Samsung rlottie, pinned source](https://github.com/Samsung/rlottie/tree/ea06d2f29ba01b8d06c00a838d107f5e484ae59b).
  [C ABI](https://github.com/Samsung/rlottie/blob/ea06d2f29ba01b8d06c00a838d107f5e484ae59b/inc/rlottie_capi.h)
  and [CMake options](https://github.com/Samsung/rlottie/blob/ea06d2f29ba01b8d06c00a838d107f5e484ae59b/CMakeLists.txt).
- Obtain the [exact release input archive](https://codeload.github.com/Samsung/rlottie/tar.gz/ea06d2f29ba01b8d06c00a838d107f5e484ae59b)
  separately. SHA-256: `A89E071A3455CCBF8F61AF67AAD0657259AE9AABDF3AFE3A0670954370CDD37A`.
  Inspect upstream changes before repinning.
- With existing MSVC x64 (and Ninja if using a developer shell) or Android
  NDK arm64 (Clang/Ninja/API 26) run:

```powershell
$work = Join-Path (Get-Location).Path 'target/rlottie-native'
$archive = '/absolute/path/to/rlottie-ea06d2f29ba01b8d06c00a838d107f5e484ae59b.tar.gz'
./scripts/prepare-rlottie.ps1 -Platform Windows -Archive $archive -Work $work
./scripts/prepare-rlottie.ps1 -Platform Android -Archive $archive -Work $work -Ndk $env:ANDROID_NDK_HOME
$env:SKITGRAM_RLOTTIE_NATIVE_DIR = "$work/lib"
```

  Rebuild both native archives with this script when upgrading from b13 or
  earlier. The script applies a local change after verifying the upstream
  archive. Animated paths now count their largest keyframe against the same
  geometry budget as static paths. Older binaries can drop entire layers
  halfway through a built-in emoji. The smoke test checks both halves.
  Use an empty, dedicated local staging directory assured to be writable.
  If CMake cannot discover Visual Studio, run the script in the MSVC x64
  developer shell or pass the installed `-VsDevCmd` path to start that shell.
  Windows uses `MinSizeRel` (MSVC dynamic CRT). Android uses a static C++ runtime;
  the script can cross-compile from the trimmed NDK when its CMake wrapper is
  absent. Both builds disable the model cache, native worker pool, and loadable
  image module. Only target `rlottie` is compiled.

- To verify only the decoder without compiling Slint, run in the Windows MSVC
  developer shell:

```powershell
$env:RUSTFLAGS = "-Lnative=$work/lib/x86_64-pc-windows-msvc"
cargo +stable-x86_64-pc-windows-msvc test --offline --locked --manifest-path scripts/rlottie-smoke/Cargo.toml -j 1
Remove-Item Env:RUSTFLAGS
```

  A synthetic vector precomposition moves a red shape between two sample
  frames over a transparent background. Other tests exercise gzip, metadata,
  structural limits, and admission for the single render worker. For Android
  the same fixture can be linked for `aarch64-linux-android` by providing the
  project NDK Clang linker and include both the staged rlottie lib directory
  and NDK arm64 C++ lib directory as `-Lnative=...` (use encoded Rust flags for
  paths with spaces); linking is not proof of on-device rendering.
- Only a deliberately prepared app build should include
  `--features public-client,animated-tgs`. The release scripts still default
  to off. With the prepared native assets, pass `-AnimatedTgs` to
  `scripts/build-release.ps1` for both platforms, `-AndroidOnly -AnimatedTgs`
  for only Android, or `scripts/package-private.ps1 -PublicClient -AnimatedTgs`
  for only Windows. The Windows ZIP includes `rlottie-notices.zip`, and the
  single-file portable embeds the same archive. To save that embedded archive
  to a new file without starting the app, use
  `Start-Process .\SkitGram-Public-Portable.exe -ArgumentList '--export-rlottie-notices', 'C:\path\new-notices.zip' -Wait`.
  The `rlottie-notices` directory contains the
  [upstream licensing map](https://github.com/Samsung/rlottie/blob/ea06d2f29ba01b8d06c00a838d107f5e484ae59b/COPYING),
  authors and accompanying third-party licenses. Do not copy upstream examples
  or package the native archive as a fallback download.

## Runtime bounds

One shared TGS permit across visible chat and composer candidates; no queue of
native jobs and no additional long-lived pool. Offscreen drops cancel; the
renderer also ends if UI stops consuming the single pending frame for two
seconds. Strictly 64 KiB compressed, 2 MiB inflated, a single gzip member,
dimensions up to 512×512, 60 FPS/360 source frames/up to 6 seconds, JSON depth
32 and 24,000 nodes, 64 assets, up to 192 expanded layers/36,000 expanded
nodes and bounded reference chains. Only vector precompositions are accepted;
reject asset paths/images/fonts/expressions, layer and asset cycles, vector
repeaters, and unsupported/oversized content. The native parser never receives
a file path or a resource directory. This is an input budget rather than a
security sandbox for native code.

The worker samples at at most 15 FPS into a surface up to 256×256. One ARGB
scratch and two reusable RGBA buffers total at most 768 KiB of pixel backing
before UI copy-on-write and native internals. No predecoded frames or file
copies. Native rlottie has its own small bounded 60-entry gradient-table
cache, distinct from its disabled model cache. Thumbnails remain when the
feature is disabled, no slot is free, the original is not safely available,
or the document is rejected. Idle renderer workers are not kept alive.
