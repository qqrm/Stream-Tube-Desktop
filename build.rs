fn main() {
    // application icon (resource id 1 is what the window and taskbar use)
    // Gate on the target OS, not the build host: with cargo-xwin the build
    // script runs on Linux for a Windows target, where #[cfg(windows)] would
    // skip the icon entirely and leave a placeholder exe/taskbar icon.
    println!("cargo:rerun-if-changed=assets/streamtube.rc");
    println!("cargo:rerun-if-changed=assets/streamtube.ico");
    println!("cargo:rerun-if-changed=assets/accent");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let _ = embed_resource::compile("assets/streamtube.rc", embed_resource::NONE);
    }
}
