// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::ipc::Response;

struct AppState {
    session: Mutex<Option<libretro_host::Session>>,
    /// Folder that holds the exe and the core library.
    base: PathBuf,
    /// Writable folder for logs and the core's system/save data.
    data: PathBuf,
}

/// Folder that holds the exe and the core library.
fn base_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Writable data folder. On macOS the app bundle itself must stay untouched,
/// so use Application Support; elsewhere keep everything next to the exe (portable).
fn data_dir(base: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join("Library/Application Support/VIS-EMU");
        }
    }
    base.to_path_buf()
}

#[tauri::command]
fn load_content(path: String, state: tauri::State<AppState>) -> Result<String, String> {
    let mut slot = state.session.lock().map_err(|_| "internal error (state lock)".to_string())?;
    if slot.is_some() {
        return Err("A game is already running. Close and reopen VIS-EMU to load another one (for now).".into());
    }
    let core = state.base.join(libretro_host::core_file_name());
    if !core.exists() {
        return Err(format!(
            "Emulator core not found. Expected {} next to the app.",
            core.display()
        ));
    }
    libretro_host::log(&format!("load_content: {path}"));
    let session = libretro_host::start(&core, Path::new(&path), &state.data.join("data"))?;
    let msg = format!("{} · {:.1} fps", session.core_name, session.fps);
    *slot = Some(session);
    Ok(msg)
}

#[tauri::command]
fn set_input(mask: u32) {
    libretro_host::set_input(mask);
}

/// Returns 12 header bytes (seq, width, height as little-endian u32) followed by
/// RGBA pixels, or an empty body if there is no new frame since `last_seq`.
#[tauri::command]
fn get_frame(last_seq: u32) -> Response {
    match libretro_host::latest_frame(last_seq) {
        Some((seq, w, h, pixels)) => {
            let mut out = Vec::with_capacity(12 + pixels.len());
            out.extend_from_slice(&seq.to_le_bytes());
            out.extend_from_slice(&w.to_le_bytes());
            out.extend_from_slice(&h.to_le_bytes());
            out.extend_from_slice(&pixels);
            Response::new(out)
        }
        None => Response::new(Vec::new()),
    }
}

fn main() {
    let base = base_dir();
    let data = data_dir(&base);
    let _ = std::fs::create_dir_all(&data);
    libretro_host::init_logging(&data.join("visemu.log"));
    libretro_host::log("VIS-EMU starting");

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState { session: Mutex::new(None), base, data })
        .invoke_handler(tauri::generate_handler![load_content, set_input, get_frame])
        .run(tauri::generate_context!())
        .expect("error while running VIS-EMU");
}
