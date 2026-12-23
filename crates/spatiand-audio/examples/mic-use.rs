//! Says, as it changes, whether another application records from the microphone unmuted
//! (`spatiand_audio::mic_use`). `cargo run -p spatiand-audio --features server --example mic-use`
fn main() {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        // (`RUST_LOG=info`: what the watcher says of its connection.)
        let _ = env_logger::try_init();
        spatiand_audio::mic_use::watch(|by| println!("{}", by.map(|b| format!("in use by {b}")).unwrap_or_else(|| "free".into())));
        std::thread::sleep(std::time::Duration::from_secs(std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(30)));
    }
}
