// Learn more about Tauri commands at https://tauri.app/develop/calling-rust/
mod commands;

use std::path::Path;
use std::process::Command;
use std::sync::Mutex;

struct StartupFile(Mutex<Option<String>>);

#[tauri::command]
fn get_startup_file(state: tauri::State<StartupFile>) -> Option<String> {
    state.0.lock().unwrap().clone()
}

fn get_type_bin(dir: &str) -> Option<String> {
    Path::new(dir)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|s| s.to_lowercase())
}

#[tauri::command]
fn orquest(state: tauri::State<StartupFile>) -> Result<String, String> {
    let dir = state
        .0
        .lock()
        .unwrap()
        .clone()
        .ok_or_else(|| "no hay archivo de inicio".to_string())?;

    let type_bin = get_type_bin(&dir)
        .ok_or_else(|| format!("no se pudo determinar el tipo de: {dir}"))?;

    match type_bin.as_str() {
        "deb" => deb_bin(&dir),
        "appimage" => apg_bin(&dir),
        otro => Err(format!("tipo de binario no soportado: {otro}")),
    }
}

fn deb_bin(dir: &str) -> Result<String, String> {
    let pass = Command::new("pkexec")
        .arg("apt")
        .arg("install")
        .arg("-y")
        .arg(dir)
        .output()
        .map_err(|e| format!("no se pudo ejecutar pkexec: {e}"))?;

    let stdout = String::from_utf8_lossy(&pass.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&pass.stderr).into_owned();

    if pass.status.success() {
        Ok(stdout)
    } else {
        Err(format!("apt falló (código {:?}):\n{stderr}", pass.status.code()))
    }
}

fn apg_bin(dir: &str) -> Result<String, String> {
    let pass = Command::new("chmod")
        .arg("+x")
        .arg(dir)
        .output()
        .map_err(|e| format!("no se pudo ejecutar chmod: {e}"))?;

    let stdout = String::from_utf8_lossy(&pass.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&pass.stderr).into_owned();

    if pass.status.success() {
        Ok(stdout)
    } else {
        Err(format!("chmod falló (código {:?}):\n{stderr}", pass.status.code()))
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let args: Vec<String> = std::env::args().collect();
    let startup_file = if args.len() > 1 {
        let file_path = args[1].clone();
        println!("Archivo recibido: {}", file_path);
        Some(file_path)
    } else {
        None
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(StartupFile(Mutex::new(startup_file)))
        .invoke_handler(tauri::generate_handler![orquest, get_startup_file])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
