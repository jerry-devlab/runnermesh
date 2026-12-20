fn main() {
    println!("cargo:rerun-if-env-changed=RUNNERMESH_BUILD_COMMIT");
    println!("cargo:rerun-if-env-changed=RUNNERMESH_BUILD_CHANNEL");
    let commit = std::env::var("RUNNERMESH_BUILD_COMMIT")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "dev-unpinned".to_owned());
    let channel = std::env::var("RUNNERMESH_BUILD_CHANNEL")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "dev".to_owned());
    let target = std::env::var("TARGET")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "unknown-target".to_owned());
    println!("cargo:rustc-env=RUNNERMESH_HUB_BUILD_COMMIT={commit}");
    println!("cargo:rustc-env=RUNNERMESH_HUB_BUILD_CHANNEL={channel}");
    println!("cargo:rustc-env=RUNNERMESH_HUB_BUILD_TARGET={target}");
}
