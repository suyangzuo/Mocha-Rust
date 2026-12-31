use std::collections::hash_map::DefaultHasher;
use std::env;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;

const INNER_EXE: &[u8] = include_bytes!(env!("MOCHA_INNER_EXE"));
const WEBVIEW2_DLL: &[u8] = include_bytes!(env!("MOCHA_WEBVIEW2_DLL"));

fn cache_is_fresh(inner_path: &Path, dll_path: &Path, marker_path: &Path, hash_hex: &str) -> bool {
    let marker_ok = std::fs::read_to_string(marker_path)
        .map(|s| s.trim() == hash_hex)
        .unwrap_or(false);
    if !marker_ok {
        return false;
    }
    let exe_ok = inner_path
        .metadata()
        .map(|m| m.len() == INNER_EXE.len() as u64)
        .unwrap_or(false);
    let dll_ok = dll_path
        .metadata()
        .map(|m| m.len() == WEBVIEW2_DLL.len() as u64)
        .unwrap_or(false);
    exe_ok && dll_ok
}

fn run() -> Result<i32, String> {
    let outer_exe = env::current_exe().map_err(|e| e.to_string())?;
    let default_dir = outer_exe.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
    let portable_dir = env::var_os("PORTABLE_EXECUTABLE_DIR").map(PathBuf::from).unwrap_or(default_dir);

    let mut hasher = DefaultHasher::new();
    INNER_EXE.hash(&mut hasher);
    WEBVIEW2_DLL.hash(&mut hasher);
    let hash_hex = format!("{:016x}", hasher.finish());

    let cache_dir = env::temp_dir()
        .join("MochaExamPortable")
        .join(env!("CARGO_PKG_NAME"));
    std::fs::create_dir_all(&cache_dir).map_err(|e| format!("无法创建缓存目录：{e}"))?;

    let inner_path = cache_dir.join("mocha-app.exe");
    let dll_path = cache_dir.join("WebView2Loader.dll");
    let marker_path = cache_dir.join("build-hash");

    if !cache_is_fresh(&inner_path, &dll_path, &marker_path, &hash_hex) {
        let pid = std::process::id();
        let tmp_exe = cache_dir.join(format!(".mocha-app-{pid}.tmp"));
        let tmp_dll = cache_dir.join(format!(".WebView2Loader-{pid}.tmp"));
        let tmp_marker = cache_dir.join(format!(".build-hash-{pid}.tmp"));

        let write_tmp = (|| -> std::io::Result<()> {
            std::fs::write(&tmp_exe, INNER_EXE)?;
            std::fs::write(&tmp_dll, WEBVIEW2_DLL)?;
            std::fs::write(&tmp_marker, &hash_hex)?;
            Ok(())
        })();

        if let Err(error) = write_tmp {
            let _ = std::fs::remove_file(&tmp_exe);
            let _ = std::fs::remove_file(&tmp_dll);
            let _ = std::fs::remove_file(&tmp_marker);
            return Err(format!("释放主程序失败：{error}"));
        }

        let committed = std::fs::rename(&tmp_exe, &inner_path).is_ok()
            && std::fs::rename(&tmp_dll, &dll_path).is_ok()
            && std::fs::rename(&tmp_marker, &marker_path).is_ok();

        let _ = std::fs::remove_file(&tmp_exe);
        let _ = std::fs::remove_file(&tmp_dll);
        let _ = std::fs::remove_file(&tmp_marker);

        if !committed && (!inner_path.is_file() || !dll_path.is_file()) {
            return Err("释放主程序失败：目标文件正在使用且无法更新".to_string());
        }
    }

    let status = Command::new(&inner_path)
        .env("PORTABLE_EXECUTABLE_DIR", &portable_dir)
        .args(env::args_os().skip(1))
        .status();

    match status {
        Ok(s) => Ok(s.code().unwrap_or(0)),
        Err(e) => Err(format!("启动考试程序失败：{e}")),
    }
}

fn show_error(message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    let title: Vec<u16> = "摩卡局域网考试系统\0".encode_utf16().collect();
    let body: Vec<u16> = format!("{message}\0").encode_utf16().collect();
    unsafe {
        MessageBoxW(std::ptr::null_mut(), body.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR);
    }
}

fn main() {
    match run() {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            show_error(&error);
            std::process::exit(1);
        }
    }
}
