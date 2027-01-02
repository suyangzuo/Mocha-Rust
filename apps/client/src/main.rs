#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use mocha_core::client::ClientService;
use mocha_shell::{create_main_window, user_data_dir};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Emitter, Manager, State};

struct CloseAllow(AtomicBool);

#[tauri::command]
fn client_connection(state: State<'_, ClientService>) -> Value {
    state.connection()
}

#[tauri::command]
async fn client_paper(state: State<'_, ClientService>) -> Result<Value, String> {
    state.paper().await
}

#[tauri::command]
async fn client_login(value: Value, state: State<'_, ClientService>) -> Result<Value, String> {
    state.login(&value).await
}

#[tauri::command]
async fn client_submission_status(
    value: Value,
    state: State<'_, ClientService>,
) -> Result<Value, String> {
    state.submission_status(&value).await
}

#[tauri::command]
async fn client_identity_check(
    value: Value,
    state: State<'_, ClientService>,
) -> Result<Value, String> {
    state.identity_check(&value).await
}

#[tauri::command]
fn client_progress(value: Value, state: State<'_, ClientService>) {
    state.progress(Some(value));
}

#[tauri::command]
async fn client_submit(
    answers: HashMap<String, Value>,
    state: State<'_, ClientService>,
) -> Result<Value, String> {
    let map = answers.into_iter().collect();
    state.submit(&map).await
}

#[tauri::command]
async fn client_logout(state: State<'_, ClientService>) -> Result<(), String> {
    state.logout().await;
    Ok(())
}

#[tauri::command]
async fn client_exit(
    app: AppHandle,
    state: State<'_, ClientService>,
    close_allow: State<'_, CloseAllow>,
) -> Result<(), String> {
    close_allow.0.store(true, Ordering::SeqCst);
    state.logout().await;
    app.exit(0);
    Ok(())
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
        .manage(CloseAllow(AtomicBool::new(false)))
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let allow = window
                    .app_handle()
                    .state::<CloseAllow>()
                    .0
                    .load(Ordering::SeqCst);
                if !allow {
                    api.prevent_close();
                    let _ = window.app_handle().emit("client:close-requested", ());
                }
            }
        })
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .setup(|app| {
            let client = ClientService::new(user_data_dir("LanExamClient"));
            tauri::async_runtime::block_on(client.start());
            let mut events = client.subscribe();
            let event_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    match events.recv().await {
                        Ok(event) => {
                            let _ = event_app.emit(event.name, event.payload);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
            app.manage(client);
            create_main_window(&app.handle(), false)?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            window_control,
            toggle_devtools,
            client_connection,
            client_paper,
            client_login,
            client_submission_status,
            client_identity_check,
            client_progress,
            client_submit,
            client_logout,
            client_exit,
        ])
        .build(tauri::generate_context!())
        .expect("error while building client application")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                if let Some(client) = app.try_state::<ClientService>() {
                    let service: &ClientService = &client;
                    tauri::async_runtime::block_on(service.logout());
                    service.close();
                }
            }
        });
}
