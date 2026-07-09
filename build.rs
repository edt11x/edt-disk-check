fn main() {
    // Emit element ids / accessibility metadata so UI regression tests can
    // locate Log / title elements via ElementHandle. Harmless for production.
    let config = slint_build::CompilerConfiguration::new().with_debug_info(true);
    slint_build::compile_with_config("ui/app.slint", config).expect("Slint UI compilation failed");

    // Stamp the binary with the calendar date of this build (UTC) so the UI can
    // announce "built YYYY-MM-DD" in the startup Log line and About-style text.
    let build_date = std::process::Command::new("date")
        .args(["-u", "+%Y-%m-%d"])
        .output()
        .ok()
        .and_then(|o| {
            if o.status.success() {
                Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
            } else {
                None
            }
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=EDT_BUILD_DATE={build_date}");

    // Re-run this script when Cargo.toml changes so version bumps are picked up.
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=ui/app.slint");
}
