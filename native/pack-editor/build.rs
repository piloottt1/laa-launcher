fn main() {
    slint_build::compile("../ui/editor.slint").unwrap();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("../ui/assets/laa-icon.ico")
            .compile()
            .unwrap();
    }
}
