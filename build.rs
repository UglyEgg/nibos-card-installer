fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/platform/macos_service.m")
            .file("src/platform/macos_authorization.m")
            .file("src/platform/macos_namespace.m")
            .file("src/platform/macos_code.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .flag("-Werror")
            .flag("-mmacosx-version-min=13.0")
            .compile("nibos_macos_service");
        println!("cargo:rerun-if-changed=src/platform/macos_service.m");
        println!("cargo:rerun-if-changed=src/platform/macos_authorization.m");
        println!("cargo:rerun-if-changed=src/platform/macos_authorization_internal.h");
        println!("cargo:rerun-if-changed=src/platform/macos_operation_internal.h");
        println!("cargo:rerun-if-changed=src/platform/macos_namespace.m");
        println!("cargo:rerun-if-changed=src/platform/macos_code.m");
        println!("cargo:rerun-if-changed=src/platform/macos_trust_internal.h");
        println!("cargo:rerun-if-changed=src/platform/macos_code_internal.h");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=framework=ServiceManagement");
        println!("cargo:rustc-link-lib=framework=Security");
        println!("cargo:rustc-link-arg=-mmacosx-version-min=13.0");
    }
    #[cfg(feature = "desktop")]
    desktop();
}

#[cfg(feature = "desktop")]
fn desktop() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        // Keep installer-name heuristics from elevating the desktop process.
        println!("cargo:rustc-link-arg-bin=nibos-card-installer=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=nibos-card-installer=/MANIFESTUAC:level='asInvoker' uiAccess='false'"
        );
    }
    // Stable element lookup for UI tests; this does not enable a testing/MCP server.
    let config = slint_build::CompilerConfiguration::new().with_debug_info(true);
    slint_build::compile_with_config("ui/app.slint", config).expect("compile installer UI");
}
