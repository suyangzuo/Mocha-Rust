use mocha_core::window_state::{
    load_window_state, restore_window_bounds, write_window_state, Rect, WindowState,
};
use std::path::PathBuf;
use std::sync::{mpsc::channel, Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Runtime, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

pub fn user_data_dir(app_folder: &str) -> PathBuf {
    let base = std::env::var_os("MOCHA_APPDATA_DIR")
        .map(PathBuf::from)
        .or_else(dirs::config_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    let path = base.join(app_folder);
    let _ = std::fs::create_dir_all(&path);
    path
}

pub fn executable_directory() -> PathBuf {
    if let Ok(dir) = std::env::var("PORTABLE_EXECUTABLE_DIR").map(PathBuf::from) {
        if dir.is_dir() {
            return dir;
        }
    }
    if cfg!(debug_assertions) {
        return PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn bridge_script(mode: &str) -> String {
    format!(
        "window.__MOCHA_MODE__ = {mode:?};\n{}",
        include_str!("../../../ui/bridge.js")
    )
}

pub fn create_main_window<R: Runtime>(
    app: &AppHandle<R>,
    server: bool,
) -> tauri::Result<WebviewWindow<R>> {
    let app_folder = if server {
        "LanExamServer"
    } else {
        "LanExamClient"
    };
    let state_file = user_data_dir(app_folder).join("window-state.json");
    let saved = load_window_state(&state_file);
    let default_width = if server { 1600.0 } else { 1080.0 };
    let default_height = if server { 900.0 } else { 800.0 };
    let default_min_width = if server { 1080.0 } else { 960.0 };
    let default_min_height = if server { 700.0 } else { 680.0 };

    let url = if server {
        "src/server/renderer/index.html"
    } else {
        "src/client/renderer/index.html"
    };
    let title = if server {
        "摩卡局域网考试系统-服务端"
    } else {
        "摩卡局域网考试系统-客户端"
    };
    let icon_bytes: &[u8] = if server {
        include_bytes!("../../../assets/server.ico")
    } else {
        include_bytes!("../../../assets/client.ico")
    };

    let mut builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::App(url.into()))
        .title(title)
        .inner_size(default_width, default_height)
        .min_inner_size(default_min_width, default_min_height)
        .decorations(false)
        .resizable(true)
        .devtools(true)
        .background_color(tauri::window::Color(11, 15, 20, 255))
        .visible(false)
        .initialization_script(&bridge_script(if server { "server" } else { "client" }));
    if let Ok(icon) = tauri::image::Image::from_bytes(icon_bytes) {
        builder = builder.icon(icon)?;
    }
    let window = builder.build()?;

    if let Ok(Some(monitor)) = window.current_monitor() {
        let work = monitor.work_area();
        let scale = monitor.scale_factor();
        let work_logical = Rect {
            x: work.position.x as f64 / scale,
            y: work.position.y as f64 / scale,
            width: work.size.width as f64 / scale,
            height: work.size.height as f64 / scale,
        };
        let min_width = default_min_width.min(work_logical.width);
        let min_height = default_min_height.min(work_logical.height);
        let bounds = restore_window_bounds(
            saved.as_ref(),
            work_logical,
            default_width,
            default_height,
            min_width,
            min_height,
        );
        let _ = window.set_size(tauri::Size::Logical(tauri::LogicalSize::new(
            bounds.width,
            bounds.height,
        )));
        let _ = window.set_position(tauri::Position::Logical(tauri::LogicalPosition::new(
            bounds.x, bounds.y,
        )));
        window.set_min_size(Some(tauri::Size::Logical(tauri::LogicalSize::new(
            min_width, min_height,
        ))))?;
    }

    let mut initial = saved.unwrap_or(WindowState {
        x: window.outer_position().map(|p| p.x as f64).unwrap_or(0.0),
        y: window.outer_position().map(|p| p.y as f64).unwrap_or(0.0),
        width: default_width,
        height: default_height,
        is_maximized: false,
    });
    if let (Ok(pos), Ok(size)) = (window.outer_position(), window.inner_size()) {
        let scale = window.scale_factor().unwrap_or(1.0);
        initial.x = pos.x as f64 / scale;
        initial.y = pos.y as f64 / scale;
        initial.width = size.width as f64 / scale;
        initial.height = size.height as f64 / scale;
    }
    initial.is_maximized = saved.map(|s| s.is_maximized).unwrap_or(false);
    let tracked = Arc::new(Mutex::new(initial));
    let (tx, rx) = channel::<()>();
    let tracked_writer = tracked.clone();
    let save_path = state_file.clone();
    std::thread::Builder::new()
        .name("mocha-window-state".into())
        .spawn(move || {
            let mut dirty = false;
            loop {
                match rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(()) => dirty = true,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        if dirty {
                            if let Ok(state) = tracked_writer.lock() {
                                write_window_state(&save_path, &state);
                            }
                            dirty = false;
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .ok();

    let tracked_window = window.clone();
    window.on_window_event(move |event| {
        let capture = || {
            if let Ok(mut state) = tracked.lock() {
                let maximized = tracked_window.is_maximized().unwrap_or(false);
                if !maximized {
                    if let (Ok(pos), Ok(size)) =
                        (tracked_window.outer_position(), tracked_window.inner_size())
                    {
                        let scale = tracked_window.scale_factor().unwrap_or(1.0);
                        state.x = pos.x as f64 / scale;
                        state.y = pos.y as f64 / scale;
                        state.width = size.width as f64 / scale;
                        state.height = size.height as f64 / scale;
                    }
                }
                state.is_maximized = maximized;
            }
        };
        match event {
            tauri::WindowEvent::Moved(_)
            | tauri::WindowEvent::Resized(_)
            | tauri::WindowEvent::ScaleFactorChanged { .. } => {
                capture();
                let _ = tx.send(());
            }
            tauri::WindowEvent::CloseRequested { .. } => {
                capture();
                if let Ok(state) = tracked.lock() {
                    write_window_state(&state_file, &state);
                }
            }
            _ => {}
        }
    });

    if initial.is_maximized {
        let _ = window.maximize();
    }
    window.show()?;
    let _ = window.set_focus();
    Ok(window)
}

pub fn control_window(window: &WebviewWindow, action: &str) {
    match action {
        "minimize" => {
            let _ = window.minimize();
        }
        "maximize" => {
            if window.is_maximized().unwrap_or(false) {
                let _ = window.unmaximize();
            } else {
                let _ = window.maximize();
            }
        }
        "close" => {
            let _ = window.close();
        }
        _ => {}
    }
}

pub fn toggle_devtools_for(window: &WebviewWindow) {
    if window.is_devtools_open() {
        window.close_devtools();
    } else {
        window.open_devtools();
    }
}
