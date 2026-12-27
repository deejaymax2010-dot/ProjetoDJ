use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(status) = Command::new("rc.exe").arg("/?").output()
        && status.status.code().is_some()
    {
        return Some(PathBuf::from("rc.exe"));
    }

    let kits_root = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = std::fs::read_dir(kits_root) {
        let mut versions: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.join("x64").join("rc.exe").is_file())
            .collect();
        versions.sort();
        if let Some(latest) = versions.pop() {
            return Some(latest.join("x64").join("rc.exe"));
        }
    }
    None
}

fn main() {
    println!("cargo:rerun-if-changed=assets/rustdj.ico");
    println!("cargo:rerun-if-changed=assets/rustdj.rc");
    println!("cargo:rerun-if-changed=assets/rustdj_icon_64.rgba");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let rc_file = manifest_dir.join("assets").join("rustdj.rc");
    if !rc_file.is_file() {
        return;
    }

    let Some(rc_exe) = find_rc_exe() else {
        println!("cargo:warning=rc.exe nao encontrado; rustdj.exe sera compilado sem icone embutido");
        return;
    };

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let res_file = out_dir.join("rustdj_icon.res");

    let status = Command::new(&rc_exe)
        .args(["/nologo", "/fo"])
        .arg(&res_file)
        .arg(&rc_file)
        .status();

    match status {
        Ok(st) if st.success() && res_file.is_file() => {
            println!("cargo:rustc-link-arg-bins={}", res_file.display());
        }
        Ok(st) => {
            println!("cargo:warning=rc.exe falhou (codigo {:?}); icone do executavel ignorado", st.code());
        }
        Err(e) => {
            println!("cargo:warning=Falha ao executar rc.exe: {e}");
        }
    }
}
