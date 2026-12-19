fn main() -> Result<(), slint::PlatformError> {
    #[cfg(all(windows, feature = "private-client"))]
    if let Some(code) = skitgram_core::telegram::live::windows_notification_cli() {
        std::process::exit(code);
    }
    #[cfg(feature = "private-client")]
    if std::env::args_os().any(|arg| arg == "--session-check") {
        if let Err(e) = skitgram_core::telegram::live::smoke() {
            eprintln!("{e}");
            std::process::exit(1);
        }
        println!("Database open, wrong key rejection, reopen and close OK");
        return Ok(());
    }
    #[cfg(feature = "tdlib")]
    if std::env::args_os().any(|arg| arg == "--tdlib-check") {
        match skitgram_core::telegram::native::check() {
            Ok(version) => println!("TDLib {version} closed cleanly"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    skitgram_core::run_desktop()
}
