fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("../../src/platform/macos_authorization.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .flag("-Werror")
            .flag("-mmacosx-version-min=13.0")
            .compile("nibos_macos_authorization");
        println!("cargo:rerun-if-changed=../../src/platform/macos_authorization.m");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=framework=Security");
        println!("cargo:rustc-link-arg=-mmacosx-version-min=13.0");
    }
}
