mod installer;

use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Emitter};

static INSTALLING: AtomicBool = AtomicBool::new(false);

const INSTALL_EVENT: &str = "install-output";

#[derive(Serialize)]
struct InstallResult {
    output: String,
}

#[derive(Clone, Serialize)]
struct InstallLine {
    line: String,
    /// One of `stdout`, `stderr` or `system`.
    stream: String,
}

#[tauri::command]
fn startup_file() -> Option<String> {
    std::env::args_os()
        .skip(1)
        .find(|arg| !arg.to_string_lossy().starts_with('-') && std::path::Path::new(arg).is_file())
        .map(|arg| arg.to_string_lossy().into_owned())
}

#[tauri::command]
async fn choose_file() -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(installer::choose_file)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn inspect_file(path: String) -> Result<installer::Package, String> {
    tauri::async_runtime::spawn_blocking(move || installer::inspect(&path))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn package_contents(path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || installer::contents(&path))
        .await
        .map_err(|e| e.to_string())?
}

struct InstallGuard;
impl Drop for InstallGuard {
    fn drop(&mut self) {
        INSTALLING.store(false, Ordering::Release);
    }
}

#[tauri::command]
async fn install_file(app: AppHandle, path: String) -> Result<InstallResult, String> {
    if INSTALLING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err("Ya hay una operación en curso.".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = InstallGuard;
        let file_name = std::path::Path::new(&path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.clone());
        let _ = app.emit(
            INSTALL_EVENT,
            InstallLine {
                line: format!("Iniciando instalación de {file_name}..."),
                stream: "system".into(),
            },
        );
        installer::install(&path, &mut |line, is_stderr| {
            let _ = app.emit(
                INSTALL_EVENT,
                InstallLine {
                    line: line.to_string(),
                    stream: if is_stderr { "stderr" } else { "stdout" }.into(),
                },
            );
        })
        .map(|output| InstallResult { output })
    })
    .await
    .map_err(|e| e.to_string())?
}

pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            startup_file,
            choose_file,
            inspect_file,
            package_contents,
            install_file
        ])
        .run(tauri::generate_context!())
        .expect("No se pudo iniciar LukiInstaller");
}
