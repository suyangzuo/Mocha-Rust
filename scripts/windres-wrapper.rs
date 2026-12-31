use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, exit};

fn find_real_windres(own_dir: &Path) -> Option<PathBuf> {
    if let Ok(custom) = env::var("MOCHA_REAL_WINDRES") {
        let path = PathBuf::from(custom);
        if path.is_file() { return Some(path); }
    }
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        if dir == own_dir { continue; }
        let candidate = dir.join("windres.exe");
        if candidate.is_file() && fs::canonicalize(&candidate).ok() != env::current_exe().ok().and_then(|p| fs::canonicalize(p).ok()) {
            return Some(candidate);
        }
    }
    None
}

fn main() {
    let own_exe = env::current_exe().unwrap_or_default();
    let own_dir = own_exe.parent().unwrap_or_else(|| Path::new(""));
    let Some(real) = find_real_windres(own_dir) else {
        eprintln!("windres wrapper: cannot find real windres.exe");
        exit(1);
    };
    let args: Vec<String> = env::args().skip(1).map(|arg| {
        if arg.ends_with(".rc") || arg.ends_with(".a") || arg.ends_with(".o") {
            arg.replace('\\', "/")
        } else { arg }
    }).collect();
    match Command::new(real).args(&args).status() {
        Ok(status) => exit(status.code().unwrap_or(1)),
        Err(error) => { eprintln!("windres wrapper failed: {error}"); exit(1); }
    }
}
