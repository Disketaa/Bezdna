use crate::error::AppError;

#[tauri::command]
pub fn toggle_fullscreen(window: tauri::WebviewWindow) -> Result<bool, AppError> {
    let next = !window
        .is_fullscreen()
        .map_err(|err| AppError::Audio(format!("fullscreen state: {err}")))?;
    window
        .set_fullscreen(next)
        .map_err(|err| AppError::Audio(format!("set fullscreen: {err}")))?;
    Ok(next)
}

#[tauri::command]
pub fn window_minimize(window: tauri::WebviewWindow) -> Result<(), AppError> {
    window
        .minimize()
        .map_err(|err| AppError::Audio(format!("minimize: {err}")))
}

#[tauri::command]
pub fn window_toggle_maximize(window: tauri::WebviewWindow) -> Result<bool, AppError> {
    if window
        .is_fullscreen()
        .map_err(|err| AppError::Audio(format!("fullscreen state: {err}")))?
    {
        window
            .set_fullscreen(false)
            .map_err(|err| AppError::Audio(format!("set fullscreen: {err}")))?;
        return window
            .is_maximized()
            .map_err(|err| AppError::Audio(format!("maximize state: {err}")));
    }
    let maximized = window
        .is_maximized()
        .map_err(|err| AppError::Audio(format!("maximize state: {err}")))?;
    if maximized {
        window
            .unmaximize()
            .map_err(|err| AppError::Audio(format!("unmaximize: {err}")))?;
    } else {
        window
            .maximize()
            .map_err(|err| AppError::Audio(format!("maximize: {err}")))?;
    }
    Ok(!maximized)
}

#[tauri::command]
pub fn window_close(window: tauri::WebviewWindow) -> Result<(), AppError> {
    window
        .close()
        .map_err(|err| AppError::Audio(format!("close: {err}")))
}

#[tauri::command]
pub fn window_is_maximized(window: tauri::WebviewWindow) -> Result<bool, AppError> {
    let maximized = window
        .is_maximized()
        .map_err(|err| AppError::Audio(format!("maximize state: {err}")))?;
    let fullscreen = window
        .is_fullscreen()
        .map_err(|err| AppError::Audio(format!("fullscreen state: {err}")))?;
    Ok(maximized || fullscreen)
}

#[tauri::command]
pub fn window_is_minimized(window: tauri::WebviewWindow) -> Result<bool, AppError> {
    window
        .is_minimized()
        .map_err(|err| AppError::Audio(format!("minimize state: {err}")))
}

#[tauri::command]
pub fn window_is_occluded() -> bool {
    crate::window_occlusion::is_occluded()
}

#[tauri::command]
pub fn window_set_title(window: tauri::WebviewWindow, title: String) -> Result<(), AppError> {
    window
        .set_title(&title)
        .map_err(|err| AppError::Audio(format!("set title: {err}")))
}
