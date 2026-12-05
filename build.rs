fn main() {
    // Stable element lookup for UI tests; this does not enable a testing/MCP server.
    let config = slint_build::CompilerConfiguration::new().with_debug_info(true);
    slint_build::compile_with_config("ui/app.slint", config).expect("compile installer UI");
}
