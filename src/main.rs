#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    #[cfg(windows)]
    std::process::exit(mercit::win::app::run());
    #[cfg(not(windows))]
    eprintln!("MercIt only runs on Windows.");
}
