use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/icon_64.rgba");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = match env::var("CARGO_MANIFEST_DIR") {
        Ok(v) => PathBuf::from(v),
        Err(_) => return,
    };
    let out_dir = match env::var("OUT_DIR") {
        Ok(v) => PathBuf::from(v),
        Err(_) => return,
    };

    let rc_file = manifest_dir.join("assets").join("app.rc");
    let ico_file = manifest_dir.join("assets").join("app.ico");
    if !rc_file.is_file() || !ico_file.is_file() {
        println!("cargo:warning=Missing assets/app.rc or assets/app.ico; skipping PE icon");
        return;
    }

    let res_file = out_dir.join("app.res");
    let Some(rc_exe) = find_rc_exe() else {
        println!("cargo:warning=Windows SDK rc.exe not found; skipping PE icon embedding");
        return;
    };

    let status = Command::new(&rc_exe)
        .args([
            "/nologo",
            "/fo",
            &res_file.to_string_lossy(),
            &rc_file.to_string_lossy(),
        ])
        .status();

    match status {
        Ok(st) if st.success() && res_file.is_file() => {
            println!("cargo:rustc-link-arg-bins={}", res_file.display());
        }
        Ok(st) => {
            println!("cargo:warning=rc.exe exited with {st}; skipping PE icon");
        }
        Err(e) => {
            println!("cargo:warning=Failed to run rc.exe ({e}); skipping PE icon");
        }
    }
}

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(path_var) = env::var("PATH") {
        for dir in env::split_paths(&path_var) {
            let cand = dir.join("rc.exe");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(rd) = std::fs::read_dir(kits) {
        let mut vers: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path().join("x64").join("rc.exe"))
            .filter(|p| p.is_file())
            .collect();
        vers.sort();
        if let Some(latest) = vers.pop() {
            return Some(latest);
        }
    }
    None
}
