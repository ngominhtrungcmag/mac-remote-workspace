fn main() {
    #[cfg(target_os = "macos")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/rdp_window/printer.m");
        cc::Build::new()
            .file("src/rdp_window/printer.m")
            .flag("-fobjc-arc")
            .compile("rw_print_panel");
        println!("cargo:rustc-link-lib=framework=PDFKit");
        println!("cargo:rustc-link-lib=framework=AppKit");
    }
}
