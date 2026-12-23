fn main() {
    println!("cargo:rerun-if-changed=bao.manifest");
    println!("cargo:rerun-if-changed=bao.ico");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let folder = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{folder}/bao.manifest");
        // `platform::app_icon` loads it by this number.
        winresource::WindowsResource::new()
            .set_icon_with_id("bao.ico", "1")
            .set("ProductName", "Bao")
            .set("FileDescription", "Bao")
            .compile()
            .expect("the icon can be added");
    }
}
