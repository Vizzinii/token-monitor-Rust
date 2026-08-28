fn main() {
    // GNU windres cannot open an icon whose absolute path contains non-ASCII
    // segments: the repo sits under a Baidu-synced folder with Chinese path
    // segments, so the default `icons/icon.ico` would fail with
    // "Invalid argument". Copy the icon into the ASCII OUT_DIR and point the
    // window icon there so the generated .rc references a pure-ASCII path.
    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let src_icon = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("icons")
        .join("icon.ico");
    let dst_icon = out_dir.join("icon.ico");
    std::fs::copy(&src_icon, &dst_icon).expect("copy icons/icon.ico into OUT_DIR");

    // GNU toolchain: rustc emits `-lshlwapi` (windows crates), whose import
    // lib lives in w64devkit's lib/ dir. The linker only resolves it when
    // that dir is on the search path explicitly (test binaries miss it).
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        for dir in std::env::split_paths(&std::env::var("PATH").unwrap_or_default()) {
            if dir.join("gcc.exe").exists() && dir.ends_with("bin") {
                let libdir = dir.parent().unwrap().join("lib");
                if libdir.join("libshlwapi.a").exists() {
                    println!("cargo:rustc-link-search=native={}", libdir.display());
                    break;
                }
            }
        }
    }

    let windows = tauri_build::WindowsAttributes::new().window_icon_path(&dst_icon);
    let attributes = tauri_build::Attributes::new().windows_attributes(windows);
    tauri_build::try_build(attributes).expect("failed to run tauri-build");
}