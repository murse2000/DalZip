pub mod archive;
pub mod formats;
mod integration;
mod preferences;
mod rar;
mod split;
mod updater;
mod verification;
mod zip_reader;
mod zip_writer;
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

#[derive(Default)]
struct Jobs {
    busy: AtomicBool,
    cancel: AtomicBool,
}
#[derive(Default)]
struct State {
    jobs: Arc<Jobs>,
    pending: Mutex<Vec<OpenRequest>>,
    extract_pending: Mutex<Vec<OpenRequest>>,
    compress_pending: Mutex<Vec<OpenRequest>>,
}
#[derive(serde::Serialize)]
struct OpenRequest {
    paths: Vec<String>,
    action: String,
}
struct Guard(Arc<Jobs>);
impl Drop for Guard {
    fn drop(&mut self) {
        self.0.busy.store(false, Ordering::SeqCst);
    }
}
fn begin(state: &State) -> Result<Guard, String> {
    state
        .jobs
        .busy
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .map_err(|_| "다른 작업이 진행 중입니다.")?;
    state.jobs.cancel.store(false, Ordering::SeqCst);
    Ok(Guard(state.jobs.clone()))
}
#[tauri::command]
async fn inspect_archive(
    path: String,
    password: Option<String>,
    limit_gib: u64,
    encoding: Option<String>,
) -> Result<archive::Info, String> {
    let password = password.filter(|value| !value.is_empty());
    let encoding = archive::NameEncoding::parse(encoding.as_deref())?;
    tauri::async_runtime::spawn_blocking(move || {
        formats::inspect_with_encoding(
            &PathBuf::from(path),
            password.as_deref(),
            limit_gib.clamp(1, 2048) * 1024 * 1024 * 1024,
            encoding,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}
fn parent_folder(path: &std::path::Path) -> Result<PathBuf, String> {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "압축 파일의 상위 폴더를 찾을 수 없습니다.".into())
}
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn extract_archive(
    app: tauri::AppHandle,
    state: tauri::State<'_, State>,
    path: String,
    destination: Option<String>,
    password: Option<String>,
    limit_gib: u64,
    layout: Option<String>,
    encoding: Option<String>,
    selection: Option<Vec<usize>>,
) -> Result<archive::Outcome, String> {
    if !(1..=2048).contains(&limit_gib) {
        return Err("해제 한도는 1~2048 GiB여야 합니다.".into());
    }
    let password = password.filter(|value| !value.is_empty());
    let encoding = archive::NameEncoding::parse(encoding.as_deref())?;
    let selected: Option<std::collections::HashSet<usize>> =
        selection.map(|values| values.into_iter().collect());
    let archive_path = PathBuf::from(&path);
    let (placement, destination) = match layout.as_deref().unwrap_or("separate") {
        "separate" => (
            archive::Placement::Separate,
            PathBuf::from(destination.ok_or("압축을 해제할 폴더를 선택하세요.")?),
        ),
        "here" => (archive::Placement::Here, parent_folder(&archive_path)?),
        "named" => (archive::Placement::Named, parent_folder(&archive_path)?),
        _ => return Err("지원하지 않는 압축 해제 방식입니다.".into()),
    };
    let guard = begin(&state)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        formats::extract_with_options(
            &archive_path,
            &destination,
            password.as_deref(),
            limit_gib * 1024 * 1024 * 1024,
            &_guard.0.cancel,
            &|p| {
                let _ = app.emit("progress", p);
            },
            placement,
            archive::ExtractOptions {
                encoding,
                selected: selected.as_ref(),
            },
        )
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
async fn verify_archive(
    app: tauri::AppHandle,
    state: tauri::State<'_, State>,
    path: String,
    password: Option<String>,
    limit_gib: u64,
    encoding: Option<String>,
) -> Result<archive::VerifyReport, String> {
    if !(1..=2048).contains(&limit_gib) {
        return Err("검사 한도는 1~2048 GiB여야 합니다.".into());
    }
    let password = password.filter(|value| !value.is_empty());
    let encoding = archive::NameEncoding::parse(encoding.as_deref())?;
    let guard = begin(&state)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        let _ = app.emit(
            "job-phase",
            "압축 파일의 체크섬과 데이터를 검사하고 있습니다",
        );
        formats::verify(
            &PathBuf::from(path),
            password.as_deref(),
            limit_gib * 1024 * 1024 * 1024,
            encoding,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateArchiveArgs {
    sources: Vec<String>,
    output: String,
    level: i64,
    format: String,
    #[serde(default)]
    trash_after: bool,
    password: Option<String>,
    #[serde(default)]
    zip_crypto: bool,
    #[serde(default)]
    encrypt_header: bool,
    #[serde(default)]
    zip_zstd: bool,
    split_size: Option<u64>,
}
#[tauri::command]
async fn create_archive(
    app: tauri::AppHandle,
    state: tauri::State<'_, State>,
    args: CreateArchiveArgs,
) -> Result<archive::Outcome, String> {
    let CreateArchiveArgs {
        sources,
        output,
        level,
        format,
        trash_after,
        password,
        zip_crypto,
        encrypt_header,
        zip_zstd,
        split_size,
    } = args;
    let password = password.filter(|value| !value.is_empty());
    let guard = begin(&state)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        let sources: Vec<PathBuf> = sources.into_iter().map(PathBuf::from).collect();
        let outcome = archive::create_as(
            &sources,
            &PathBuf::from(output),
            archive::CreateOptions {
                level,
                format: &format,
                password: password.as_deref(),
                encrypt_header,
                zip_crypto,
                zip_zstd,
                split_size,
            },
            &_guard.0.cancel,
            &|p| {
                let _ = app.emit("progress", p);
            },
        )?;
        if trash_after {
            let _ = app.emit("job-phase", "압축 결과 검증 후 원본을 휴지통으로 이동 중");
            let verified = verification::verify_then_trash(
                &sources,
                &PathBuf::from(&outcome.path),
                password.as_deref(),
                &_guard.0.cancel,
                &|p| {
                    let _ = app.emit("progress", p);
                },
            );
            Ok(verification::attach_warning(outcome, verified))
        } else {
            Ok(outcome)
        }
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
fn cancel_job(state: tauri::State<'_, State>) {
    state.jobs.cancel.store(true, Ordering::SeqCst);
}
#[tauri::command]
fn pending_files(state: tauri::State<'_, State>) -> Vec<OpenRequest> {
    std::mem::take(&mut *state.pending.lock().unwrap())
}
#[tauri::command]
fn take_progress_tasks(window: tauri::Window, state: tauri::State<'_, State>) -> Vec<OpenRequest> {
    let pending = match window.label() {
        "extract" => &state.extract_pending,
        "compress" => &state.compress_pending,
        _ => return Vec::new(),
    };
    std::mem::take(&mut *pending.lock().unwrap())
}
#[tauri::command]
fn close_progress_window(app: tauri::AppHandle, window: tauri::Window) {
    let other = match window.label() {
        "extract" => "compress",
        "compress" => "extract",
        _ => return,
    };
    let main_visible = app
        .get_webview_window("main")
        .and_then(|window| window.is_visible().ok())
        .unwrap_or(false);
    let _ = window.destroy();
    if !main_visible && app.get_webview_window(other).is_none() {
        app.exit(0);
    }
}
fn parse_open_args(args: impl IntoIterator<Item = String>) -> (Vec<String>, &'static str) {
    let mut paths = Vec::new();
    let mut action = "open";
    for arg in args {
        match arg.as_str() {
            "--compress" => action = "compress",
            "--compress-options" => action = "compress-options",
            "--extract" => action = "extract-here",
            "--extract-to" => action = "extract-named",
            _ => paths.push(arg),
        }
    }
    (paths, action)
}
#[cfg(target_os = "windows")]
fn round_window_corners(window: &tauri::WebviewWindow) {
    use std::ffi::c_void;
    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: *mut c_void,
            attribute: u32,
            value: *const c_void,
            size: u32,
        ) -> i32;
    }
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWCP_ROUND: u32 = 2;
    if let Ok(hwnd) = window.hwnd() {
        let preference: u32 = DWMWCP_ROUND;
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd.0,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                std::ptr::addr_of!(preference).cast(),
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
}
#[cfg(not(target_os = "windows"))]
fn round_window_corners(_window: &tauri::WebviewWindow) {}

fn show_progress_window(app: &tauri::AppHandle, label: &str, title: &str) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(label) {
        window.show().map_err(|e| e.to_string())?;
        let _ = window.unminimize();
        let _ = window.set_focus();
    } else {
        let window = WebviewWindowBuilder::new(app, label, WebviewUrl::App("progress.html".into()))
            .title(title)
            .inner_size(360.0, 208.0)
            .resizable(false)
            .maximizable(false)
            .minimizable(true)
            .decorations(false)
            .shadow(true)
            .build()
            .map_err(|e| e.to_string())?;
        round_window_corners(&window);
        window.show().map_err(|e| e.to_string())?;
        let _ = window.set_focus();
    }
    let _ = app.emit(&format!("{label}-queue"), ());
    Ok(())
}
fn receive_progress(app: &tauri::AppHandle, paths: Vec<String>, action: &str, extract: bool) {
    let state = app.state::<State>();
    let (pending, label, title) = if extract {
        (&state.extract_pending, "extract", "DalZip 압축 풀기")
    } else {
        (&state.compress_pending, "compress", "DalZip 압축하기")
    };
    pending.lock().unwrap().push(OpenRequest {
        paths,
        action: action.to_owned(),
    });
    if show_progress_window(app, label, title).is_err() {
        let queued = std::mem::take(&mut *pending.lock().unwrap());
        state.pending.lock().unwrap().extend(queued);
        let _ = app.emit("open-files", ());
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.show();
            let _ = window.set_focus();
        }
    }
}
fn is_progress_action(action: &str) -> bool {
    matches!(
        action,
        "extract-here" | "extract-named" | "compress" | "compress-options"
    )
}
fn receive(app: &tauri::AppHandle, paths: Vec<String>, action: &str) {
    if paths.is_empty() {
        return;
    }
    if is_progress_action(action) {
        receive_progress(app, paths, action, action.starts_with("extract-"));
        return;
    }
    let state = app.state::<State>();
    state.pending.lock().unwrap().push(OpenRequest {
        paths,
        action: action.to_owned(),
    });
    let _ = app.emit("open-files", ());
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.set_focus();
    }
}
pub fn run() {
    tauri::Builder::default()
        .manage(State::default())
        .manage(preferences::Store::default())
        .manage(updater::PendingUpdate::default())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            let (paths, action) = parse_open_args(args.into_iter().skip(1));
            // On Windows the callback runs inside WM_COPYDATA, sometimes in the
            // middle of a redraw. Post a fresh event before creating WebView2.
            #[cfg(target_os = "windows")]
            {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let handle = app.clone();
                    let _ = app.run_on_main_thread(move || receive(&handle, paths, action));
                });
            }
            #[cfg(not(target_os = "windows"))]
            receive(app, paths, action);
        }))
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            updater::check_update,
            updater::install_update,
            inspect_archive,
            extract_archive,
            verify_archive,
            create_archive,
            cancel_job,
            pending_files,
            take_progress_tasks,
            close_progress_window,
            preferences::get_preferences,
            preferences::set_preference,
            integration::reveal,
            integration::set_default,
            integration::platform,
            integration::open_folder,
            integration::suggest_output,
            integration::suggest_unique_output,
            integration::shell_settings
        ])
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.state::<State>().jobs.busy.load(Ordering::SeqCst) {
                    api.prevent_close();
                    let _ = window.emit("exit-blocked", ());
                }
            }
        })
        .setup(|app| {
            let (paths, action) = parse_open_args(std::env::args().skip(1));
            let progress_launch = is_progress_action(action) && !paths.is_empty();
            if let Some(window) = app.get_webview_window("main") {
                round_window_corners(&window);
                if progress_launch {
                    let _ = window.hide();
                } else {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
            receive(app.handle(), paths, action);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("DalZip 초기화 실패")
        .run(|app, event| {
            #[cfg(target_os = "windows")]
            let _ = app;
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Opened { urls } = &event {
                for url in urls {
                    if url.scheme() == "dalzip" {
                        let mut paths = Vec::new();
                        let mut mode = String::new();
                        for (key, value) in url.query_pairs() {
                            match key.as_ref() {
                                "path" => paths.push(value.into_owned()),
                                "mode" => mode = value.into_owned(),
                                _ => {}
                            }
                        }
                        let action = match url.host_str() {
                            Some("compress") if mode == "options" => Some("compress-options"),
                            Some("compress") => Some("compress"),
                            Some("extract") => Some(if mode == "here" {
                                "extract-here"
                            } else {
                                "extract-named"
                            }),
                            _ => None,
                        };
                        if let Some(action) = action {
                            receive(app, paths, action);
                        }
                    } else if let Ok(path) = url.to_file_path() {
                        receive(app, vec![path.to_string_lossy().into()], "open");
                    }
                }
            }
            if let tauri::RunEvent::ExitRequested { api, .. } = event {
                if app.state::<State>().jobs.busy.load(Ordering::SeqCst) {
                    api.prevent_exit();
                    let _ = app.emit("exit-blocked", ());
                }
            }
        });
}
#[cfg(test)]
mod tests {
    use super::*;
    fn args(value: &[&str]) -> Vec<String> {
        value.iter().map(|v| v.to_string()).collect()
    }
    #[test]
    fn parses_create_archive_request_fields() {
        let request: CreateArchiveArgs = serde_json::from_str(
            r#"{"sources":["a.txt"],"output":"a.zip","level":6,"format":"zip","trashAfter":true,"password":"pw","zipCrypto":true,"encryptHeader":false,"zipZstd":true,"splitSize":67108864}"#,
        )
        .unwrap();
        assert_eq!(request.sources, ["a.txt"]);
        assert_eq!(request.output, "a.zip");
        assert_eq!(request.level, 6);
        assert_eq!(request.format, "zip");
        assert!(request.trash_after);
        assert_eq!(request.password.as_deref(), Some("pw"));
        assert!(request.zip_crypto);
        assert!(!request.encrypt_header);
        assert!(request.zip_zstd);
        assert_eq!(request.split_size, Some(64 * 1024 * 1024));
        let defaults: CreateArchiveArgs =
            serde_json::from_str(r#"{"sources":[],"output":"a.7z","level":1,"format":"7z"}"#)
                .unwrap();
        assert!(!defaults.trash_after);
        assert!(!defaults.zip_crypto);
        assert!(!defaults.encrypt_header);
        assert!(!defaults.zip_zstd);
        assert!(defaults.split_size.is_none());
        assert!(defaults.password.is_none());
    }
    #[test]
    fn parses_shell_actions_and_paths() {
        assert_eq!(
            parse_open_args(args(&["--extract", "C:\\a.zip", "C:\\b.zip"])),
            (args(&["C:\\a.zip", "C:\\b.zip"]), "extract-here")
        );
        assert_eq!(
            parse_open_args(args(&["--extract-to", "C:\\a.zip"])),
            (args(&["C:\\a.zip"]), "extract-named")
        );
        assert_eq!(
            parse_open_args(args(&["--compress", "C:\\a.txt"])),
            (args(&["C:\\a.txt"]), "compress")
        );
        let (paths, action) =
            parse_open_args(args(&["--compress-options", "C:\\a.txt", "C:\\b.txt"]));
        assert_eq!(paths, args(&["C:\\a.txt", "C:\\b.txt"]));
        assert_eq!(action, "compress-options");
        assert!(is_progress_action(action));
        assert_eq!(
            parse_open_args(args(&["C:\\a.zip"])),
            (args(&["C:\\a.zip"]), "open")
        );
    }
}
