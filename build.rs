// No parsing of thousands of Unicode sequences on the first frame of a chat.
fn emoji_index() {
    use std::{collections::BTreeMap, fmt::Write};
    let mut keys = BTreeMap::new();
    let pack = "ui/emoji/images.bin";
    let len = std::fs::metadata(pack).expect("emoji archive").len() as usize;
    for row in include_str!("ui/emoji/index.txt").lines() {
        let mut words = row.split_whitespace();
        let key = words
            .next()
            .unwrap()
            .split('-')
            .map(|code| char::from_u32(u32::from_str_radix(code, 16).unwrap()).unwrap())
            .filter(|&ch| ch != '\u{fe0f}')
            .collect::<String>();
        let offset: usize = words.next().unwrap().parse().unwrap();
        let size: usize = words.next().unwrap().parse().unwrap();
        assert!(offset.checked_add(size).is_some_and(|end| end <= len));
        keys.insert(key, (offset, size));
    }
    let mut src = String::from("&[\n");
    for (key, (offset, size)) in keys {
        writeln!(src, "({key:?},{offset},{size}),").unwrap();
    }
    src.push_str("]\n");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out.join("emoji-index.rs"), src).unwrap();
    println!("cargo:rerun-if-changed=ui/emoji/index.txt");
    println!("cargo:rerun-if-changed={pack}");
}
fn rlottie_native() {
    use std::{env, path::PathBuf};
    println!("cargo:rerun-if-env-changed=SKITGRAM_RLOTTIE_NATIVE_DIR");
    println!("cargo:rerun-if-env-changed=ANDROID_NDK_HOME");
    if env::var_os("CARGO_FEATURE_ANIMATED_TGS").is_none() {
        return;
    }
    let triple = env::var("TARGET").unwrap();
    let dir = PathBuf::from(env::var_os("SKITGRAM_RLOTTIE_NATIVE_DIR")
        .expect("animated-tgs requires a local static archive; see scripts/prepare-rlottie.ps1"))
        .join(&triple);
    let name = match triple.as_str() {
        "x86_64-pc-windows-msvc" => "rlottie.lib",
        "aarch64-linux-android" => "librlottie.a",
        _ => panic!("animated-tgs is not configured for {triple}"),
    };
    let archive = dir.join(name);
    assert!(archive.is_file(), "Missing {}", archive.display());
    println!("cargo:rerun-if-changed={}", archive.display());
    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rustc-link-lib=static=rlottie");
    if triple.ends_with("android") {
        let ndk = PathBuf::from(env::var_os("ANDROID_NDK_HOME").expect("Set ANDROID_NDK_HOME"));
        let toolchain = ndk.join("toolchains/llvm/prebuilt/windows-x86_64/sysroot/usr/lib/aarch64-linux-android");
        // That directory also contains libc.a, libm.a and libdl.a. Putting it
        // ahead of Clang's API-specific sysroot makes -lc link static Bionic
        // into this shared library, crashing its early auxv constructor.
        let runtime = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR"))
            .join("rlottie-cxx-runtime");
        std::fs::create_dir_all(&runtime).expect("Create Android C++ archive staging");
        for name in ["libc++_static.a", "libc++abi.a"] {
            let source = toolchain.join(name);
            println!("cargo:rerun-if-changed={}", source.display());
            std::fs::copy(&source, runtime.join(name)).unwrap_or_else(|error| {
                panic!("Cannot stage Android C++ archive {}: {error}", source.display())
            });
        }
        println!("cargo:rustc-link-search=native={}", runtime.display());
        println!("cargo:rustc-link-lib=static=c++_static");
        println!("cargo:rustc-link-lib=static=c++abi");
    } else {
        println!("cargo:rustc-link-lib=Shlwapi");
    }
}
fn main() {
    rlottie_native();
    if std::env::var_os("CARGO_FEATURE_PRIVATE_CLIENT").is_some() {
        emoji_index();
    }

    if std::env::var_os("CARGO_FEATURE_HISTORY_LAB").is_some() {
        // The isolated benchmark binary must never contain real application credentials.
        let path = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        std::fs::write(path.join("app.bin"), [0u8; 36]).unwrap();
    } else if std::env::var_os("CARGO_FEATURE_TDLIB").is_some() {
        println!("cargo:rerun-if-changed=.secrets");
        match std::fs::read_to_string(".secrets") {
            Ok(raw) => {
                let mut fields = std::collections::HashMap::new();
                for line in raw
                    .trim_start_matches('\u{feff}')
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && !s.starts_with('#'))
                {
                    let (key, value) = line.split_once('=').expect("Invalid .secrets line");
                    assert!(
                        fields.insert(key.trim(), value.trim()).is_none(),
                        "Duplicate .secrets field"
                    );
                }
                let get = |key| fields.get(key).copied().unwrap_or("");
                assert!(
                    get("API_ID").parse::<i32>().is_ok_and(|id| id > 0),
                    "Invalid API_ID"
                );
                let hash = get("API_HASH");
                assert!(
                    hash.len() == 32 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
                    "Invalid API_HASH"
                );
                if std::env::var_os("CARGO_FEATURE_PRIVATE_CLIENT").is_some() {
                    let path = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
                    let id = get("API_ID").parse::<i32>().unwrap();
                    std::fs::write(
                        path.join("app.bin"),
                        [id.to_le_bytes().as_slice(), hash.as_bytes()].concat(),
                    )
                    .expect("Cannot prepare private build");
                }
            }
            Err(_) if std::env::var_os("CARGO_FEATURE_PRIVATE_CLIENT").is_some() => {
                panic!("Copy .secrets.example to .secrets and set API_ID and API_HASH before building the Telegram client")
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                println!("cargo:warning=Offline TDLib check without .secrets")
            }
            Err(_) => panic!("Cannot read .secrets"),
        }
    }
    // Catalog edits (including new language folders) must re-run code generation.
    println!("cargo:rerun-if-changed=i18n");
    // Full UI Rust generation can exceed the host executable's main stack.
    // Only Slint gets a bounded larger stack; keep all build options unchanged.
    let slint_codegen = std::thread::Builder::new()
        .name("slint-codegen".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            let config = slint_build::CompilerConfiguration::new().with_bundled_translations("i18n");
            slint_build::compile_with_config("ui/main.slint", config).expect("failed to compile Slint UI");
        })
        .expect("failed to spawn Slint codegen");
    if let Err(panic) = slint_codegen.join() {
        std::panic::resume_unwind(panic);
    }
}
