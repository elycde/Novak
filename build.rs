fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winres::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "Novak Studio");
        res.set("FileDescription", "Novak Studio — помощник фотографа");
        res.compile().expect("Failed to compile Windows icon resource");
    }
}
