use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/icon.rc");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let res_path = out_dir.join(if target_env == "msvc" {
        "icon.res"
    } else {
        "icon.o"
    });
    let fmt = if target_env == "msvc" { "res" } else { "coff" };
    // Compile via windres (mingw) or rc.exe (MSVC SDK) without adding any build-dependency crate.
    let ok = Command::new("windres")
        .args(["-i", "assets/icon.rc", "-O", fmt, "-o"])
        .arg(&res_path)
        .status()
        .is_ok_and(|s| s.success())
        || Command::new("rc.exe")
            .args(["/nologo", "/fo"])
            .arg(&res_path)
            .arg("assets/icon.rc")
            .status()
            .is_ok_and(|s| s.success());
    if ok && res_path.is_file() {
        println!("cargo:rustc-link-arg-bins={}", res_path.display());
    } else {
        println!("cargo:warning=could not compile Windows exe icon (no windres/rc.exe)");
    }
}
