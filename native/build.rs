fn main() {
    slint_build::compile("ui/launcher.slint").unwrap();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set("FileDescription", "LAA Launcher")
            .set("ProductName", "LAA Launcher")
            .set("OriginalFilename", "laa-launcher.exe")
            .set_icon("ui/assets/laa-icon.ico")
            .compile()
            .unwrap();
    }
}
