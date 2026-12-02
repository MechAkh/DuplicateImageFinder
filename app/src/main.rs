//! Duplicate Image Finder: the Tauri shell. Thin glue only: every
//! command forwards to `dupapp::backend::Backend` (docs/IPC.md).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::Arc;
use std::time::Duration;

use dupapp::backend::{
    AppInfo, Backend, ClipboardReport, DeleteReport, PickedImage, RestoreReport, ScanEvents,
    ScanStarted, ThumbPlan, ThumbReply,
};
use dupapp::paths::AppPaths;
use dupapp::thumbproto::LifoPool;
use dupcore::{CacheInfo, KeepRule, ScanFinished, ScanProgress, ScanRequest, ScanResult, Settings};
use tauri::http::{Response, header};
use tauri::webview::PageLoadEvent;
use tauri::window::Color;
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, State, WebviewWindow, WebviewWindowBuilder,
};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_window_state::StateFlags;

type B<'a> = State<'a, Arc<Backend>>;

/// Threads of the thumbnail pool (DESIGN 10: a small pool of its own).
const THUMB_THREADS: usize = 3;
/// The window is shown at the latest after this, even if the page never
/// reports that it finished loading.
const SHOW_TIMEOUT: Duration = Duration::from_secs(3);

struct TauriEvents(AppHandle);

impl ScanEvents for TauriEvents {
    fn progress(&self, p: &ScanProgress) {
        let _ = self.0.emit("scan-progress", p);
    }
    fn finished(&self, f: &ScanFinished) {
        let _ = self.0.emit("scan-finished", f);
    }
}

fn tauri_theme(t: dupcore::Theme) -> Option<tauri::Theme> {
    match t {
        dupcore::Theme::Dark => Some(tauri::Theme::Dark),
        dupcore::Theme::Light => Some(tauri::Theme::Light),
        dupcore::Theme::System => None,
    }
}

/// Runs blocking backend work on Tauri's blocking pool.
async fn blocking<T: Send + 'static>(
    b: &Arc<Backend>,
    f: impl FnOnce(&Backend) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let b = Arc::clone(b);
    tauri::async_runtime::spawn_blocking(move || f(&b))
        .await
        .map_err(|e| format!("internal error: {e}"))?
}

#[tauri::command]
fn get_settings(b: B<'_>) -> Settings {
    b.settings()
}

#[tauri::command]
fn set_settings(b: B<'_>, settings: serde_json::Value) -> Result<Settings, String> {
    b.set_settings(&settings)
}

#[tauri::command]
fn set_window_theme(window: WebviewWindow, theme: dupcore::Theme) -> Result<(), String> {
    window
        .set_theme(tauri_theme(theme))
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn pick_folders(window: WebviewWindow) -> Result<Vec<String>, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("Choose the folders to search")
        .pick_folders(move |picked| {
            let _ = tx.send(picked);
        });
    let picked = tauri::async_runtime::spawn_blocking(move || rx.recv().ok().flatten())
        .await
        .map_err(|e| format!("internal error: {e}"))?;
    Ok(picked
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| p.into_path().ok())
        .map(|p| p.to_string_lossy().into_owned())
        .collect())
}

#[tauri::command]
async fn resolve_drop(paths: Vec<String>) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || dupcore::resolve_drop(&paths))
        .await
        .map_err(|e| format!("internal error: {e}"))
}

#[tauri::command]
async fn pick_image(window: WebviewWindow, b: B<'_>) -> Result<Option<PickedImage>, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let extensions = dupapp::backend::image_extensions();
    window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("Choose the image to search for")
        .add_filter("Images", &extensions)
        .add_filter("All files", &["*"])
        .pick_file(move |picked| {
            let _ = tx.send(picked);
        });
    let picked = tauri::async_runtime::spawn_blocking(move || rx.recv().ok().flatten())
        .await
        .map_err(|e| format!("internal error: {e}"))?;
    Ok(picked
        .and_then(|p| p.into_path().ok())
        .map(|p| b.register_picked(&p)))
}

#[tauri::command]
async fn resolve_drop_image(b: B<'_>, paths: Vec<String>) -> Result<Option<PickedImage>, String> {
    blocking(&b, move |b| Ok(b.resolve_drop_image(&paths))).await
}

#[tauri::command]
fn start_scan(app: AppHandle, b: B<'_>, request: ScanRequest) -> Result<ScanStarted, String> {
    b.start_scan(request, Arc::new(TauriEvents(app)))
}

#[tauri::command]
fn cancel_scan(b: B<'_>) {
    b.cancel_scan();
}

#[tauri::command]
async fn get_results(b: B<'_>) -> Result<Option<ScanResult>, String> {
    blocking(&b, |b| Ok(b.results())).await
}

#[tauri::command]
async fn auto_select(b: B<'_>, rule: KeepRule, folder: Option<String>) -> Result<Vec<u32>, String> {
    blocking(&b, move |b| Ok(b.auto_select(rule, folder.as_deref()))).await
}

#[tauri::command]
async fn set_keep_rule(
    b: B<'_>,
    rule: KeepRule,
    folder: Option<String>,
) -> Result<Option<ScanResult>, String> {
    blocking(&b, move |b| Ok(b.set_keep_rule(rule, folder.as_deref()))).await
}

#[tauri::command]
async fn select_exact(
    b: B<'_>,
    rule: KeepRule,
    folder: Option<String>,
) -> Result<Vec<u32>, String> {
    blocking(&b, move |b| Ok(b.select_exact(rule, folder.as_deref()))).await
}

#[tauri::command]
async fn delete_files(b: B<'_>, file_ids: Vec<u32>) -> Result<DeleteReport, String> {
    blocking(&b, move |b| b.delete_files(&file_ids)).await
}

#[tauri::command]
async fn delete_files_permanently(b: B<'_>, file_ids: Vec<u32>) -> Result<DeleteReport, String> {
    blocking(&b, move |b| b.delete_files_permanently(&file_ids)).await
}

#[tauri::command]
async fn undo_delete(b: B<'_>) -> Result<RestoreReport, String> {
    blocking(&b, |b| b.undo_delete()).await
}

#[tauri::command]
async fn open_file(b: B<'_>, file_id: u32) -> Result<(), String> {
    blocking(&b, move |b| b.open_file(file_id)).await
}

#[tauri::command]
async fn reveal_file(b: B<'_>, file_id: u32) -> Result<(), String> {
    blocking(&b, move |b| b.reveal_file(file_id)).await
}

#[tauri::command]
fn copy_text(app: AppHandle, text: String) -> Result<(), String> {
    app.clipboard().write_text(text).map_err(|e| e.to_string())
}

#[tauri::command]
async fn copy_files(b: B<'_>, file_ids: Vec<u32>, cut: bool) -> Result<ClipboardReport, String> {
    blocking(&b, move |b| b.copy_files(&file_ids, cut)).await
}

#[tauri::command]
async fn sync_missing(b: B<'_>) -> Result<Vec<u32>, String> {
    blocking(&b, |b| b.sync_missing()).await
}

#[tauri::command]
async fn cache_info(b: B<'_>) -> Result<CacheInfo, String> {
    blocking(&b, |b| Ok(b.cache_info())).await
}

#[tauri::command]
async fn clear_cache(b: B<'_>) -> Result<(), String> {
    blocking(&b, |b| b.clear_cache()).await
}

#[tauri::command]
fn app_info(b: B<'_>) -> AppInfo {
    b.app_info()
}

fn http_reply(r: ThumbReply) -> Response<Vec<u8>> {
    let cache = if r.immutable {
        "max-age=31536000, immutable"
    } else {
        "no-store"
    };
    Response::builder()
        .status(r.status)
        .header(header::CONTENT_TYPE, r.content_type)
        .header(header::CACHE_CONTROL, cache)
        .body(r.body)
        .unwrap_or_else(|_| {
            let mut fallback = Response::new(Vec::new());
            *fallback.status_mut() = tauri::http::StatusCode::INTERNAL_SERVER_ERROR;
            fallback
        })
}

fn show(window: &WebviewWindow) {
    let _ = window.show();
}

fn create_main_window(app: &tauri::App, window_pos: Option<(i32, i32)>) -> tauri::Result<()> {
    let theme = app.state::<Arc<Backend>>().settings().theme;
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "main")
        .cloned()
        .ok_or_else(|| tauri::Error::WindowNotFound)?;
    // The family ground colour (--bg of the app family), so no white flash.
    let background = if theme == dupcore::Theme::Light {
        Color(0xee, 0xf0, 0xf3, 0xff)
    } else {
        Color(0x0e, 0x10, 0x14, 0xff)
    };
    let window = WebviewWindowBuilder::from_config(app.handle(), &config)?
        .theme(tauri_theme(theme))
        .background_color(background)
        .on_page_load(|w, p| {
            if p.event() == PageLoadEvent::Finished {
                show(&w);
            }
        })
        .build()?;
    if let Some((x, y)) = window_pos {
        let _ = window.set_position(PhysicalPosition::new(x, y));
    }
    let late = window.clone();
    std::thread::spawn(move || {
        std::thread::sleep(SHOW_TIMEOUT);
        show(&late);
    });
    Ok(())
}

fn main() {
    // Before anything opens a file in the data folder, and before the
    // WebView starts: move older data folders into place (DESIGN 12).
    let paths = AppPaths::prepare();
    dupapp::crash::install(paths.crash_log.clone());
    let window_pos = dupapp::args::window_pos(std::env::args().skip(1));
    let backend = Arc::new(Backend::new(paths));

    let pool = match LifoPool::new(THUMB_THREADS, "thumb") {
        Ok(p) => Arc::new(p),
        Err(e) => panic!("the thumbnail threads could not start: {e}"),
    };

    // Size, position and maximised state; never the visibility (the
    // window is shown once the page has loaded). --window-pos skips both
    // the restore and the save.
    let mut window_state = tauri_plugin_window_state::Builder::new()
        .with_state_flags(StateFlags::all() - StateFlags::VISIBLE);
    if window_pos.is_some() {
        window_state = window_state.with_denylist(&["main"]);
    }

    let result = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .plugin(window_state.build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(backend)
        .register_asynchronous_uri_scheme_protocol("thumb", move |ctx, request, responder| {
            let b = Arc::clone(ctx.app_handle().state::<Arc<Backend>>().inner());
            let uri = request.uri();
            match b.thumb(uri.path(), uri.query()) {
                ThumbPlan::Ready(r) => responder.respond(http_reply(r)),
                ThumbPlan::Render(job) => {
                    pool.submit(move || responder.respond(http_reply(job.run())))
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_settings,
            set_settings,
            set_window_theme,
            pick_folders,
            resolve_drop,
            pick_image,
            resolve_drop_image,
            start_scan,
            cancel_scan,
            get_results,
            auto_select,
            set_keep_rule,
            select_exact,
            delete_files,
            delete_files_permanently,
            undo_delete,
            open_file,
            reveal_file,
            copy_text,
            copy_files,
            sync_missing,
            cache_info,
            clear_cache,
            app_info,
        ])
        .setup(move |app| {
            create_main_window(app, window_pos)?;
            Ok(())
        })
        .run(tauri::generate_context!());
    if let Err(e) = result {
        panic!("the app could not start: {e}");
    }
}
