use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::Path, sync::Mutex};
use tauri::{Emitter, Manager};

const FILE: &str = "preferences.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum Theme {
    #[default]
    Dark,
    Light,
    System,
    Contrast,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum TextSize {
    #[default]
    Normal,
    Large,
    Larger,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Preferences {
    main_open_folder: bool,
    extract_open_folder: bool,
    extract_auto_close: bool,
    compress_open_folder: bool,
    compress_auto_close: bool,
    show_compress_options: bool,
    theme: Theme,
    text_size: TextSize,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            main_open_folder: true,
            extract_open_folder: true,
            extract_auto_close: false,
            compress_open_folder: true,
            compress_auto_close: false,
            show_compress_options: false,
            theme: Theme::default(),
            text_size: TextSize::default(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Legacy {
    open_folder: bool,
    auto_close: bool,
}

fn migrated(dir: &Path, main_open_folder: bool) -> Preferences {
    let mut settings = Preferences {
        main_open_folder,
        ..Default::default()
    };
    let read = |file| {
        fs::read(dir.join(file))
            .ok()
            .and_then(|data| serde_json::from_slice::<Legacy>(&data).ok())
    };
    if let Some(old) = read("extract-settings.json") {
        settings.extract_open_folder = old.open_folder;
        settings.extract_auto_close = old.auto_close;
    }
    if let Some(old) = read("compress-settings.json") {
        settings.compress_open_folder = old.open_folder;
        settings.compress_auto_close = old.auto_close;
    }
    settings
}

fn save(dir: &Path, settings: &Preferences) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    serde_json::to_writer_pretty(&mut tmp, settings).map_err(|e| e.to_string())?;
    tmp.flush().map_err(|e| e.to_string())?;
    tmp.persist(dir.join(FILE)).map_err(|e| e.to_string())?;
    Ok(())
}

fn load(dir: &Path, main_open_folder: bool) -> Result<Preferences, String> {
    match fs::read(dir.join(FILE)) {
        Ok(data) => serde_json::from_slice(&data).map_err(|e| e.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let settings = migrated(dir, main_open_folder);
            save(dir, &settings)?;
            Ok(settings)
        }
        Err(error) => Err(error.to_string()),
    }
}

// Each webview changes only one field. Serialize the read/modify/write and
// notification so a stale window cannot overwrite another window's choices.
#[derive(Default)]
pub struct Store(Mutex<()>);

#[tauri::command]
pub fn get_preferences(
    app: tauri::AppHandle,
    store: tauri::State<'_, Store>,
    legacy_open_folder: bool,
) -> Result<Preferences, String> {
    let _lock = store.0.lock().map_err(|e| e.to_string())?;
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    load(&dir, legacy_open_folder)
}

fn change(dir: &Path, key: &str, value: serde_json::Value) -> Result<Preferences, String> {
    let mut data = serde_json::to_value(load(dir, true)?).map_err(|e| e.to_string())?;
    let field = data.get_mut(key).ok_or("알 수 없는 설정입니다.")?;
    *field = value;
    let settings = serde_json::from_value(data).map_err(|e| e.to_string())?;
    save(dir, &settings)?;
    Ok(settings)
}

#[tauri::command]
pub fn set_preference(
    app: tauri::AppHandle,
    store: tauri::State<'_, Store>,
    key: String,
    value: serde_json::Value,
) -> Result<(), String> {
    let _lock = store.0.lock().map_err(|e| e.to_string())?;
    let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    let settings = change(&dir, &key, value)?;
    app.emit("preferences-changed", settings)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn imports_all_three_legacy_sources_once() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::write(
            dir.join("compress-settings.json"),
            r#"{"autoClose":true,"openFolder":false}"#,
        )
        .unwrap();
        fs::write(
            dir.join("extract-settings.json"),
            r#"{"autoClose":false,"openFolder":true}"#,
        )
        .unwrap();
        let original = load(dir, false).unwrap();
        assert!(!original.main_open_folder && original.extract_open_folder);
        assert!(original.compress_auto_close && !original.compress_open_folder);
        assert!(!original.extract_auto_close);
        change(dir, "extractAutoClose", json!(true)).unwrap();
        change(dir, "theme", json!("light")).unwrap();
        let now = load(dir, true).unwrap();
        assert_eq!(
            now,
            Preferences {
                extract_auto_close: true,
                theme: Theme::Light,
                ..original
            }
        );
    }

    #[test]
    fn invalid_changes_do_not_damage_preferences() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::write(dir.join("compress-settings.json"), "{").unwrap();
        assert_eq!(load(dir, true).unwrap(), Preferences::default());
        assert!(change(dir, "textSize", json!("huge")).is_err());
        assert!(change(dir, "compressAutoClose", json!("yes")).is_err());
        assert!(change(dir, "password", json!("secret")).is_err());
        assert_eq!(load(dir, false).unwrap(), Preferences::default());
    }
}
