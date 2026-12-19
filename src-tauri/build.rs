fn main() {
    // Set the same dev identity for Cargo and the CLI. Passing --config only to
    // tauri dev changes Cargo's TAURI_CONFIG fingerprint on every switch.
    if tauri_build::is_dev() && std::env::var_os("TAURI_CONFIG").is_none() {
        std::env::set_var("TAURI_CONFIG", include_str!("tauri.dev.conf.json"));
    }

    // Generate embedded files before rustc starts. Writing them during macro
    // expansion makes Cargo see newer inputs and rebuild on the next run.
    let attrs = tauri_build::Attributes::new().codegen(tauri_build::CodegenContext::new());
    tauri_build::try_build(attrs).expect("failed to build the Tauri context");
}
