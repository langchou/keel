use std::path::PathBuf;
use std::process::Command;

fn compile_macos_notify() {
    println!("cargo:rerun-if-changed=src/macos_notify.m");
    println!("cargo:rerun-if-env-changed=CC");
    println!("cargo:rerun-if-env-changed=SDKROOT");
    println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");

    let manifest_dir =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"));
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR not set"));
    let src_path = manifest_dir.join("src/macos_notify.m");
    let obj_path = out_dir.join("keel_macos_notify.o");
    let lib_path = out_dir.join("libkeel_macos_notify.a");

    let cc = std::env::var("CC")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "clang".to_string());

    let mut compile_cmd = Command::new(&cc);
    compile_cmd
        .arg("-fobjc-arc")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-O2");

    if let Ok(arch) = std::env::var("CARGO_CFG_TARGET_ARCH") {
        let clang_arch = match arch.as_str() {
            "aarch64" => Some("arm64"),
            "x86_64" => Some("x86_64"),
            _ => None,
        };
        if let Some(a) = clang_arch {
            compile_cmd.arg("-arch").arg(a);
        }
    }

    if let Ok(sdkroot) = std::env::var("SDKROOT") {
        let trimmed = sdkroot.trim();
        if !trimmed.is_empty() {
            compile_cmd.arg("-isysroot").arg(trimmed);
        }
    }

    if let Ok(deploy_target) = std::env::var("MACOSX_DEPLOYMENT_TARGET") {
        let trimmed = deploy_target.trim();
        if !trimmed.is_empty() {
            compile_cmd.arg(format!("-mmacosx-version-min={trimmed}"));
        }
    }

    let compile_status = compile_cmd
        .arg("-c")
        .arg(&src_path)
        .arg("-o")
        .arg(&obj_path)
        .status()
        .unwrap_or_else(|err| panic!("failed to invoke `{cc}` to compile src/macos_notify.m: {err}"));

    assert!(
        compile_status.success(),
        "`{cc}` failed to compile src/macos_notify.m with status {compile_status}"
    );

    let _ = std::fs::remove_file(&lib_path);
    let ar_status = Command::new("ar")
        .arg("crs")
        .arg(&lib_path)
        .arg(&obj_path)
        .status()
        .unwrap_or_else(|err| panic!("failed to invoke `ar` for libkeel_macos_notify.a: {err}"));

    assert!(
        ar_status.success(),
        "`ar` failed to archive libkeel_macos_notify.a with status {ar_status}"
    );

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=keel_macos_notify");
    println!("cargo:rustc-link-lib=framework=UserNotifications");
    println!("cargo:rustc-link-lib=framework=Foundation");
}

fn main() {
    let desktop_gui = std::env::var_os("CARGO_FEATURE_DESKTOP_GUI").is_some();
    if desktop_gui && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        compile_macos_notify();
    }
    if desktop_gui {
        tauri_build::build();
    }
}
