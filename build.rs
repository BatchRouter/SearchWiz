fn main() {
    println!("cargo:rerun-if-changed=assets/searchwiz.ico");
    #[cfg(feature = "desktop")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/searchwiz.ico")
            .set("ProductName", "SearchWiz")
            .set("CompanyName", "BatchRouter")
            .set("FileDescription", "SearchWiz file finder")
            .compile_for("searchwiz")
            .expect("compile the SearchWiz Windows icon resource");
    }
}
