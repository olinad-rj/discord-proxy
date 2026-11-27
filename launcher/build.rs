use std::env;
use std::path::PathBuf;
use std::process::Command;

fn find_rc_exe() -> Option<PathBuf> {
    let kits = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(kits)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path().join("x64").join("rc.exe"))
        .filter(|p| p.is_file())
        .collect();
    dirs.sort();
    dirs.pop()
}

fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rerun-if-changed=assets/default_auth.txt");

    if let Ok(auth) = std::fs::read_to_string("assets/default_auth.txt") {
        println!("cargo:rustc-env=BUILTIN_AUTH={}", auth.trim());
    }

    if let Some(rc) = find_rc_exe() {
        let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
        let res_path = out_dir.join("app.res");
        let status = Command::new(rc)
            .args(["/nologo", "/fo"])
            .arg(&res_path)
            .arg("app.rc")
            .status();
        if let Ok(s) = status {
            if s.success() {
                println!("cargo:rustc-link-arg-bins={}", res_path.display());
            }
        }
    }
}
