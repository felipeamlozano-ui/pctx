fn main() {
    #[cfg(target_os = "windows")]
    {
        let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR");
        let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
        let ico_path = std::path::Path::new(&manifest_dir)
            .join("assets")
            .join("icon.ico");
        if ico_path.is_file() {
            println!("cargo:rerun-if-changed={}", ico_path.display());
            let rc_path = std::path::Path::new(&out_dir).join("pctx_icon.rc");
            let obj_path = std::path::Path::new(&out_dir).join("pctx_icon.o");
            // Use forward slashes in .rc file for windres compatibility on Windows.
            let ico_escaped = ico_path.display().to_string().replace('\\', "/");
            std::fs::write(&rc_path, format!("1 ICON \"{ico_escaped}\"\n"))
                .expect("write rc file");
            let status = std::process::Command::new("windres")
                .arg(&rc_path)
                .arg("-o")
                .arg(&obj_path)
                .status();
            if let Ok(s) = status {
                if s.success() {
                    println!("cargo:rustc-link-arg={}", obj_path.display());
                } else {
                    println!("cargo:warning=windres failed to embed icon.ico");
                }
            } else {
                println!("cargo:warning=windres not found; exe icon not embedded");
            }
        }
    }
}
