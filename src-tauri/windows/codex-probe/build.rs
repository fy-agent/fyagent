fn main() {
    // Do not request elevation. An elevated caller is still refused at runtime.
    // Only the MSVC linker accepts these flags. main.rs rejects non-MSVC Windows.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-env=FY_PROBE_MANIFEST=asInvoker");
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:level='asInvoker' uiAccess='false'");
    }
}
