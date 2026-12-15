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
fn main() {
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
    slint_build::compile("ui/main.slint").expect("failed to compile Slint UI");
}
