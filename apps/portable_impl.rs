use std::collections::hash_map::DefaultHasher;
use std::env;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;

const INNER_EXE: &[u8] = include_bytes!(env!("MOCHA_INNER_EXE"));
const WEBVIEW2_DLL: &[u8] = include_bytes!(env!("MOCHA_WEBVIEW2_DLL"));

fn run() -> Result<i32, String> {
    let outer_exe = env::current_exe().map_err(|e| e.to_string())?;
    let default_dir = outer_exe.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
    let portable_dir = env::var_os("PORTABLE_EXECUTABLE_DIR").map(PathBuf::from).unwrap_or(default_dir);

    let mut hasher = DefaultHasher::new();
    INNER_EXE.hash(&mut hasher);
    WEBVIEW2_DLL.hash(&mut hasher);
    let build_hash = hasher.finish();

    let temp_dir = env::temp_dir()
        .join("MochaExamPortable")
        .join(format!("{build_hash:016x}-{}", std::process::id()));
    std::fs::create_dir_all(&temp_dir).map_err(|e| format!("无法创建临时运行目录：{e}"))?;

    let inner_path = temp_dir.join("mocha-app.exe");
    let dll_path = temp_dir.join("WebView2Loader.dll");
    let write_result = (|| -> Result<(), String> {
        std::fs::write(&inner_path, INNER_EXE).map_err(|e| format!("释放主程序失败：{e}"))?;
        std::fs::write(&dll_path, WEBVIEW2_DLL).map_err(|e| format!("释放 WebView2 组件失败：{e}"))?;
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = std::fs::remove_dir_all(&temp_dir);
        return Err(error);
    }

    let status = Command::new(&inner_path)
        .env("PORTABLE_EXECUTABLE_DIR", &portable_dir)
        .args(env::args_os().skip(1))
        .status();

    for _ in 0..10 {
        if std::fs::remove_dir_all(&temp_dir).is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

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
