#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use mocha_core::internet::check_internet_connection;
use mocha_core::server::{ExamService, ServerEvent};
use mocha_shell::{create_main_window, executable_directory, user_data_dir};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

struct ServerUiState {
    service: ExamService,
    data_dir: PathBuf,
    saved_paper: PathBuf,
    results_dir: PathBuf,
    recovery_pending: AtomicBool,
    internet_status: Arc<Mutex<Option<bool>>>,
}

#[tauri::command]
fn server_dashboard(state: State<'_, ServerUiState>) -> Value {
    state.service.dashboard()
}

#[tauri::command]
fn server_internet_status(state: State<'_, ServerUiState>) -> Option<bool> {
    *state.internet_status.lock().unwrap()
}

#[tauri::command]
fn server_startup_state(state: State<'_, ServerUiState>) -> Value {
    let show_recovery = state.recovery_pending.swap(false, Ordering::SeqCst);
    json!({ "showRecovery": show_recovery })
}

#[tauri::command]
fn server_restore_exam(state: State<'_, ServerUiState>) -> Result<Value, String> {
    state
        .service
        .restore_paper(&state.saved_paper)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn server_delete_paper(state: State<'_, ServerUiState>) {
    let _ = std::fs::remove_file(&state.saved_paper);
    state.service.delete_paper();
}

#[tauri::command]
fn server_delete_student(
    client_id: String,
    state: State<'_, ServerUiState>,
) -> Result<Value, String> {
    state
        .service
        .delete_student(&client_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn server_update_student_profile(
    client_id: String,
    field: String,
    value: Value,
    state: State<'_, ServerUiState>,
) -> Result<Value, String> {
    let result = state
        .service
        .update_student_profile(&client_id, &field, &value)
        .map_err(|e| e.to_string())?;
    if result
        .value
        .get("unchanged")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Ok(result.value);
    }
    let synced = state
        .service
        .wait_for_profile_sync(&client_id, result.student_version, 2500)
        .await;
    let mut value = result.value;
    value["synced"] = Value::Bool(synced);
    Ok(value)
}

fn paper_dialog_directory(data_dir: &PathBuf) -> PathBuf {
    if let Ok(text) = std::fs::read_to_string(data_dir.join("settings.json")) {
        if let Ok(value) = serde_json::from_str::<Value>(&text) {
            if let Some(path) = value
                .get("paperDirectory")
                .and_then(Value::as_str)
                .map(PathBuf::from)
            {
                if path.is_dir() {
                    return path;
                }
            }
        }
    }
    dirs::desktop_dir().unwrap_or_else(|| PathBuf::from("."))
}

#[tauri::command]
fn server_import_paper(state: State<'_, ServerUiState>) -> Value {
    let directory = paper_dialog_directory(&state.data_dir);
    let picked = rfd::FileDialog::new()
        .set_title("选择 Markdown 试卷")
        .set_directory(directory)
        .add_filter("Markdown 试卷", &["md", "markdown"])
        .pick_file();
    let Some(file_path) = picked else {
        return json!({ "canceled": true });
    };

    let _ = std::fs::create_dir_all(&state.data_dir);
    let settings = json!({ "paperDirectory": file_path.parent().map(|p| p.to_string_lossy()).unwrap_or_default() });
    if let Ok(text) = serde_json::to_string(&settings) {
        let _ = std::fs::write(state.data_dir.join("settings.json"), text);
    }
    let file_name = file_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("试卷.md")
        .to_string();
    if let Err(error) = std::fs::copy(&file_path, &state.saved_paper) {
        return json!({ "canceled": false, "error": error.to_string() });
    }
    match state
        .service
        .load_paper(&state.saved_paper, true, Some(&file_name))
    {
        Ok(paper) => json!({ "canceled": false, "paper": paper }),
        Err(error) => json!({ "canceled": false, "error": error.to_string() }),
    }
}

#[tauri::command]
fn server_export_grades(state: State<'_, ServerUiState>) -> Result<Value, String> {
    state
        .service
        .export_grades(&state.results_dir)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn server_reset_exam(state: State<'_, ServerUiState>) -> Result<(), String> {
    state.service.reset_exam().map_err(|e| e.to_string())
}

fn spawn_internet_monitor(app: AppHandle, internet_status: Arc<Mutex<Option<bool>>>) {
    tauri::async_runtime::spawn(async move {
        loop {
            let connected = check_internet_connection().await;
            if let Ok(mut value) = internet_status.lock() {
                *value = Some(connected);
            }
            let _ = app.emit("server:internet-status", connected);
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });
}

#[tauri::command]
fn window_control(window: tauri::WebviewWindow, action: String) {
    mocha_shell::control_window(&window, &action);
}

#[tauri::command]
fn toggle_devtools(window: tauri::WebviewWindow) {
    mocha_shell::toggle_devtools_for(&window);
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .setup(|app| {
            let data_dir = user_data_dir("LanExamServer");
            let saved_paper = data_dir.join("current-paper.md");
            let results_dir = executable_directory().join("results");
            let recovery_pending = saved_paper.exists();

            let event_app = app.handle().clone();
            let handler: mocha_core::server::EventHandler = Arc::new(move |event| match event {
                ServerEvent::Change => {
                    let _ = event_app.emit("server:updated", ());
                }
                ServerEvent::LoginRejected(details) => {
                    let _ = event_app.emit("server:login-rejected", details);
                }
            });
            let service = ExamService::with_handler(results_dir.clone(), None, Some(handler));
            if !recovery_pending {
                service.delete_paper();
            }
            tauri::async_runtime::block_on(service.start())
                .map_err(|e| std::io::Error::other(e.to_string()))?;

            let internet_status = Arc::new(Mutex::new(None));
            spawn_internet_monitor(app.handle().clone(), internet_status.clone());
            app.manage(ServerUiState {
                service: service.clone(),
                data_dir,
                saved_paper,
                results_dir,
                recovery_pending: AtomicBool::new(recovery_pending),
                internet_status,
            });
            create_main_window(&app.handle(), true)?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            window_control,
            toggle_devtools,
            server_dashboard,
            server_internet_status,
            server_startup_state,
            server_restore_exam,
            server_delete_paper,
            server_delete_student,
            server_update_student_profile,
            server_import_paper,
            server_export_grades,
            server_reset_exam,
        ])
        .build(tauri::generate_context!())
        .expect("error while building server application")
        .run(|_app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                if let Some(state) = _app.try_state::<ServerUiState>() {
                    state.service.close();
                }
            }
        });
}
