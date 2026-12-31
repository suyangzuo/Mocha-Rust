use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowState {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub is_maximized: bool,
}

pub fn load_window_state(file_path: &Path) -> Option<WindowState> {
    let text = std::fs::read_to_string(file_path).ok()?;
    let state: WindowState = serde_json::from_str(&text).ok()?;
    if !state.width.is_finite()
        || !state.height.is_finite()
        || state.width <= 0.0
        || state.height <= 0.0
    {
        return None;
    }
    Some(WindowState {
        x: if state.x.is_finite() {
            state.x.round()
        } else {
            0.0
        },
        y: if state.y.is_finite() {
            state.y.round()
        } else {
            0.0
        },
        width: state.width.round(),
        height: state.height.round(),
        is_maximized: state.is_maximized,
    })
}

pub fn restore_window_bounds(
    state: Option<&WindowState>,
    work_area: Rect,
    default_width: f64,
    default_height: f64,
    min_width: f64,
    min_height: f64,
) -> Rect {
    let minimum_width = min_width.min(work_area.width);
    let minimum_height = min_height.min(work_area.height);
    let width = work_area.width.min(
        state
            .map(|s| s.width)
            .unwrap_or(default_width)
            .round()
            .max(minimum_width),
    );
    let height = work_area.height.min(
        state
            .map(|s| s.height)
            .unwrap_or(default_height)
            .round()
            .max(minimum_height),
    );
    let maximum_x = work_area.x + work_area.width - width;
    let maximum_y = work_area.y + work_area.height - height;
    let default_x = work_area.x + ((work_area.width - width) / 2.0).round();
    let default_y = work_area.y + ((work_area.height - height) / 2.0).round();
    let raw_x = state.map(|s| s.x.round()).unwrap_or(default_x);
    let raw_y = state.map(|s| s.y.round()).unwrap_or(default_y);
    Rect {
        x: raw_x.max(work_area.x).min(maximum_x),
        y: raw_y.max(work_area.y).min(maximum_y),
        width,
        height,
    }
}

pub fn write_window_state(file_path: &Path, state: &WindowState) {
    if let Some(parent) = file_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string(state) {
        let _ = std::fs::write(file_path, text);
    }
}
