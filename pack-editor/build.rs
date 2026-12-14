fn main() {
    slint_build::compile("../ui/editor.slint").unwrap();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set("FileDescription", "LAA Pack Editor")
            .set("ProductName", "LAA Pack Editor")
            .set("OriginalFilename", "laa-pack-editor.exe")
            .set_icon("../ui/assets/laa-icon.ico")
            .compile()
            .unwrap();
    }
}
