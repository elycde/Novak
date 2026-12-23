use std::path::PathBuf;

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winres::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "Novak Studio");
        res.set("FileDescription", "Novak Studio — помощник фотографа");
        res.compile().expect("Failed to compile Windows icon resource");

        // On x86_64-pc-windows-gnu, GNU ld drops static archives with no referenced symbols;
        // link resource.o directly into the binary so the icon is always embedded.
        if let Ok(out_dir) = std::env::var("OUT_DIR") {
            let obj = PathBuf::from(out_dir).join("resource.o");
            if obj.exists() {
                println!("cargo:rustc-link-arg-bins={}", obj.display());
            }
        }
    }
}
