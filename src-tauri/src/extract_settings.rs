use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{fs, path::PathBuf};
use tauri::Manager;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractSettings {
    pub auto_close: bool,
    pub open_folder: bool,
}

impl Default for ExtractSettings {
    fn default() -> Self {
        Self {
            auto_close: false,
            open_folder: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompressSettings {
    pub auto_close: bool,
    pub open_folder: bool,
}

impl Default for CompressSettings {
    fn default() -> Self {
        Self {
            auto_close: false,
            open_folder: true,
        }
    }
}

fn settings_path(app: &tauri::AppHandle, file: &str) -> Result<PathBuf, String> {
    let directory = app
        .path()
        .app_config_dir()
        .map_err(|error| error.to_string())?;
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    Ok(directory.join(file))
}

fn read_settings<T: DeserializeOwned + Default>(app: &tauri::AppHandle, file: &str) -> T {
    let Ok(path) = settings_path(app, file) else {
        return T::default();
    };
    fs::read(path)
        .ok()
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or_default()
}

fn write_settings<T: Serialize>(
    app: &tauri::AppHandle,
    file: &str,
    value: &T,
) -> Result<(), String> {
    let path = settings_path(app, file)?;
    let data = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    fs::write(path, data).map_err(|error| error.to_string())
}

#[tauri::command]
pub fn get_extract_settings(app: tauri::AppHandle) -> ExtractSettings {
    read_settings(&app, "extract-settings.json")
}

#[tauri::command]
pub fn set_extract_settings(
    app: tauri::AppHandle,
    auto_close: bool,
    open_folder: bool,
) -> Result<(), String> {
    let value = ExtractSettings {
        auto_close,
        open_folder,
    };
    write_settings(&app, "extract-settings.json", &value)
}

#[tauri::command]
pub fn get_compress_settings(app: tauri::AppHandle) -> CompressSettings {
    read_settings(&app, "compress-settings.json")
}

#[tauri::command]
pub fn set_compress_settings(
    app: tauri::AppHandle,
    auto_close: bool,
    open_folder: bool,
) -> Result<(), String> {
    let value = CompressSettings {
        auto_close,
        open_folder,
    };
    write_settings(&app, "compress-settings.json", &value)
}
