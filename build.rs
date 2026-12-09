//! Mete el icono del peón (`assets/app.ico`) dentro del .exe, sin archivos externos.
//! Compila `app.rc` con el `rc.exe` del Windows SDK y enlaza el `.res` resultante. Si no encuentra
//! `rc.exe`, compila igualmente, solo que sin icono.
use std::path::{Path, PathBuf};
use std::process::Command;

fn find_rc() -> Option<PathBuf> {
    let root = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(root).ok()?.flatten().map(|e| e.path()).collect();
    versions.sort();
    versions.into_iter().rev().map(|v| v.join("x64").join("rc.exe")).find(|rc| rc.exists())
}

fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=assets/app.ico");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let Some(rc) = find_rc() else {
        println!("cargo:warning=rc.exe no encontrado: el ejecutable no tendrá icono");
        return;
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("app.res");
    let ok = Command::new(rc).args(["/nologo", "/fo"]).arg(&out).arg("app.rc").status().is_ok_and(|s| s.success());
    if ok {
        println!("cargo:rustc-link-arg-bins={}", out.display());
    } else {
        println!("cargo:warning=rc.exe falló: el ejecutable no tendrá icono");
    }
}
