use std::{env, path::PathBuf, process::Command};

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=../protocol/version.rc");
    println!("cargo:rerun-if-changed=../ui/settings.rc");
    println!("cargo:rerun-if-changed=../ui/ime.manifest");
    println!("cargo:rerun-if-changed=../../assets/HallelujahIME.ico");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("ime.res");
    let target = env::var("TARGET").unwrap();
    let compiler = cc::windows_registry::find_tool(&target, "cl.exe").expect("MSVC required");
    let rc = compiler
        .get_envs()
        .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
        .and_then(|(_, v)| {
            env::split_paths(v)
                .map(|p| p.join("rc.exe"))
                .find(|p| p.is_file())
        })
        .unwrap_or_else(|| PathBuf::from("rc.exe"));
    let mut command = Command::new(rc);
    for (key, value) in compiler.get_envs() {
        command.env(key, value);
    }
    for part in ["MAJOR", "MINOR", "PATCH"] {
        let number = env::var(format!("CARGO_PKG_VERSION_{part}")).unwrap();
        command.arg(format!("/d{part}_VER={number}"));
    }
    let status = command
        .args([
            "/nologo",
            "/I",
            "../protocol",
            "/I",
            "../ui",
            "/I",
            "../../assets",
            "/fo",
        ])
        .arg(&out)
        .arg("../ui/settings.rc")
        .status()
        .expect("Windows SDK rc.exe required");
    assert!(status.success(), "IME resource compilation failed");
    println!("cargo:rustc-link-arg-bin=HallelujahIME={}", out.display());
}
