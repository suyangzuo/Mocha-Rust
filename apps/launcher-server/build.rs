use std::path::PathBuf;
use tauri_winres::{VersionInfo, WindowsResource};

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let workspace = manifest_dir.ancestors().nth(2).unwrap();
    let profile = std::env::var("MOCHA_INNER_PROFILE").unwrap_or_else(|_| "release".into());
    let target_dir = workspace
        .join("target")
        .join("x86_64-pc-windows-gnu")
        .join(&profile);
    let inner = target_dir.join("mocha-server.exe");
    let dll = target_dir.join("WebView2Loader.dll");
    if !inner.is_file() || !dll.is_file() {
        panic!(
            "内层程序或 WebView2Loader.dll 不存在，请先运行 scripts/build.sh 或 scripts/build.ps1"
        );
    }
    println!(
        "cargo:rustc-env=MOCHA_INNER_EXE={}",
        inner.to_string_lossy().replace('\\', "/")
    );
    println!(
        "cargo:rustc-env=MOCHA_WEBVIEW2_DLL={}",
        dll.to_string_lossy().replace('\\', "/")
    );
    println!("cargo:rerun-if-env-changed=MOCHA_INNER_PROFILE");
    println!("cargo:rerun-if-changed={}", inner.display());
    println!("cargo:rerun-if-changed={}", dll.display());

    let mut res = WindowsResource::new();
    res.set_icon(&workspace.join("assets/server.ico").to_string_lossy());
    res.set_version_info(VersionInfo::FILEVERSION, (1u64 << 48) | (1u64 << 32) | (8u64 << 16));
    res.set_version_info(VersionInfo::PRODUCTVERSION, (1u64 << 48) | (1u64 << 32) | (8u64 << 16));
    res.set("FileVersion", "1.1.8");
    res.set("ProductVersion", "1.1.8");
    res.set("ProductName", "摩卡局域网考试系统");
    res.set("FileDescription", "摩卡局域网考试系统-Rust");
    res.set("CompanyName", "NTZZ - 苏扬");
    res.set("LegalCopyright", "Copyright © 2026 苏扬 · NTZZ");
    res.set_manifest(include_str!(
        "../../vendor/tauri-build/src/windows-app-manifest.xml"
    ));
    res.compile().expect("compile launcher resources");
}
