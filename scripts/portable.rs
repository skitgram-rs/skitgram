//! Windows single-file distribution. Only the versioned payload is temporary.
//! The private account directory is deliberately independent of the executable.
#![windows_subsystem = "windows"]
use std::{fs, io, os::windows::process::CommandExt, path::PathBuf, process::Command};
macro_rules! file {
    ($name:literal) => {
        (
            $name,
            include_bytes!(concat!(env!("SKITGRAM_PAYLOAD"), "/", $name)).as_slice(),
        )
    };
}
struct Directory(PathBuf);
impl Drop for Directory {
    fn drop(&mut self) {
        for _ in 0..5 {
            if fs::remove_dir_all(&self.0).is_ok() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
}
fn run() -> io::Result<i32> {
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(io::ErrorKind::NotFound)?)
        .join("SkitGram")
        .join("runtime");
    fs::create_dir_all(&base)?;
    let dir = base.join(format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir)?;
    let temp = Directory(dir);
    for (name, data) in [
        file!("OFL.txt"),
        file!("Emoji-LICENSE.txt"),
        file!("SkitGram.exe"),
        file!("tdjson.dll"),
        file!("libcrypto-3-x64.dll"),
        file!("libssl-3-x64.dll"),
        file!("legacy.dll"),
        file!("zlib1.dll"),
    ] {
        fs::write(temp.0.join(name), data)?;
    }
    let status = Command::new(temp.0.join("SkitGram.exe"))
        .current_dir(&temp.0)
        .args(std::env::args_os().skip(1))
        .env("SKITGRAM_PORTABLE_PATH", std::env::current_exe()?)
        .creation_flags(0x08000000)
        .status()?;
    Ok(status.code().unwrap_or(1))
}
#[cfg(skitgram_animated_tgs)]
fn export_notices() -> Option<i32> {
    use std::io::Write;
    let mut args = std::env::args_os().skip(1);
    if args.next()? != "--export-rlottie-notices" {
        return None;
    }
    let Some(path) = args.next().map(PathBuf::from) else { return Some(2) };
    if args.next().is_some() {
        return Some(2);
    }
    // A caller-chosen new file. Never replace an existing notice or follow
    // an existing destination symlink.
    let Ok(mut output) = fs::OpenOptions::new().write(true).create_new(true).open(&path) else {
        return Some(2);
    };
    let bytes = include_bytes!(env!("SKITGRAM_RLOTTIE_NOTICES"));
    if output.write_all(bytes).is_err() {
        drop(output);
        let _ = fs::remove_file(path);
        return Some(2);
    }
    Some(0)
}
fn main() {
    #[cfg(skitgram_animated_tgs)]
    if let Some(code) = export_notices() {
        std::process::exit(code);
    }
    let result=run().unwrap_or_else(|_|{
        #[link(name="user32")]
        extern "system" {fn MessageBoxW(hwnd:usize,text:*const u16,title:*const u16,flags:u32)->i32;}
        let text:Vec<_>="Не удалось запустить SkitGram. Проверьте свободное место и доступ к локальной папке приложения.\0".encode_utf16().collect();
        let title:Vec<_>="SkitGram\0".encode_utf16().collect();
        // SAFETY: both UTF-16 buffers are terminated and live until the call returns.
        unsafe{MessageBoxW(0,text.as_ptr(),title.as_ptr(),16);}
        1
    });
    std::process::exit(result);
}
