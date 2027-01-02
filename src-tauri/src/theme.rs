//! Best-effort system theme detection and live change events for Linux.
//!
//! The webview already exposes the standard `prefers-color-scheme` media
//! query, which the frontend uses as its baseline. Some Linux desktops (notably
//! Cinnamon/MATE and certain GTK configurations) do not reliably map the GTK
//! theme to that media query, so this module adds defensive, dependency-free
//! detection from the native settings stores:
//!
//! - `gsettings` (GNOME/Cinnamon/MATE), including `color-scheme` and GTK name
//! - `xfconf-query` (Xfce)
//! - KDE `kdeglobals`
//! - `~/.config/gtk-3.0/settings.ini`
//! - `GTK_THEME`
//!
//! Every source is optional. When nothing confident is found [`detect`]
//! returns `None` and the frontend keeps using the webview media query instead
//! of being forced to a possibly wrong default. No polling is performed: live
//! changes use a single event-driven `gsettings monitor` process that is tied
//! to the parent lifetime.

use std::fs;
use std::io::BufRead;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter};

const THEME_EVENT: &str = "system-theme-changed";

/// Child settings monitors kept so they can be stopped on graceful exit.
static WATCHERS: Mutex<Vec<Child>> = Mutex::new(Vec::new());

fn command_stdout(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn gsettings(schema: &str, key: &str) -> Option<String> {
    let raw = command_stdout("gsettings", &["get", schema, key])?;
    let value = raw.trim();
    let value = value
        .strip_prefix('\'')
        .and_then(|v| v.strip_suffix('\''))
        .unwrap_or(value);
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

/// Infers a theme from names that conventionally contain `dark`/`light`.
fn theme_from_name(name: &str) -> Option<&'static str> {
    let normalized = name.to_ascii_lowercase();
    if normalized.contains("dark") {
        Some("dark")
    } else if normalized.contains("light") {
        Some("light")
    } else {
        None
    }
}

fn config_dir() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg));
        }
    }
    std::env::var_os("HOME").map(|home| Path::new(&home).join(".config"))
}

/// Reads a simple `key=value` pair from an INI section.
fn ini_value(text: &str, section: &str, wanted: &str) -> Option<String> {
    let mut in_section = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_section = &line[1..line.len() - 1].trim() == &section;
            continue;
        }
        if in_section {
            if let Some((key, value)) = line.split_once('=') {
                if key.trim().eq_ignore_ascii_case(wanted) {
                    let value = value.trim().trim_matches('"').trim();
                    if !value.is_empty() {
                        return Some(value.to_string());
                    }
                }
            }
        }
    }
    None
}

fn kde_scheme() -> Option<String> {
    let home = std::env::var("HOME").ok()?;
    for relative in [".config/kdeglobals", ".config/kdedefaults/kdeglobals"] {
        if let Ok(text) = fs::read_to_string(Path::new(&home).join(relative)) {
            if let Some(scheme) = ini_value(&text, "General", "ColorScheme") {
                return Some(scheme);
            }
        }
    }
    None
}

fn gtk_settings_theme() -> Option<&'static str> {
    let path = config_dir()?.join("gtk-3.0").join("settings.ini");
    let text = fs::read_to_string(path).ok()?;

    if let Some(flag) = ini_value(&text, "Settings", "gtk-application-prefer-dark-theme") {
        let flag = flag.to_ascii_lowercase();
        if flag == "1" || flag == "true" {
            return Some("dark");
        }
    }
    if let Some(name) = ini_value(&text, "Settings", "gtk-theme-name") {
        if let Some(theme) = theme_from_name(&name) {
            return Some(theme);
        }
    }
    None
}

/// Returns `"dark"` or `"light"` only when a native source is confident,
/// otherwise `None` (the caller should defer to the webview media query).
pub fn detect() -> Option<&'static str> {
    // 1. Explicit color-scheme preference (GNOME / portal-compatible).
    if let Some(scheme) = gsettings("org.gnome.desktop.interface", "color-scheme") {
        match scheme.to_ascii_lowercase().as_str() {
            "prefer-dark" => return Some("dark"),
            "prefer-light" => return Some("light"),
            _ => {} // "default" -> keep looking at the actual theme name.
        }
    }

    // 2. GTK theme name across the common gsettings-based desktops.
    for (schema, key) in [
        ("org.cinnamon.desktop.interface", "gtk-theme"),
        ("org.gnome.desktop.interface", "gtk-theme"),
        ("org.mate.interface", "gtk-theme"),
    ] {
        if let Some(name) = gsettings(schema, key) {
            if let Some(theme) = theme_from_name(&name) {
                return Some(theme);
            }
        }
    }

    // 3. Xfce / XSettings.
    if let Some(name) = command_stdout(
        "xfconf-query",
        &["-c", "xsettings", "-p", "/Net/ThemeName"],
    ) {
        if let Some(theme) = theme_from_name(&name) {
            return Some(theme);
        }
    }

    // 4. KDE colour scheme.
    if let Some(scheme) = kde_scheme() {
        if let Some(theme) = theme_from_name(&scheme) {
            return Some(theme);
        }
    }

    // 5. gtk-3.0/settings.ini.
    if let Some(theme) = gtk_settings_theme() {
        return Some(theme);
    }

    // 6. GTK_THEME=`Name` or `Name:dark`.
    if let Ok(gtk_theme) = std::env::var("GTK_THEME") {
        if let Some(theme) = theme_from_name(&gtk_theme) {
            return Some(theme);
        }
    }

    None
}

/// Marks a spawned child to receive SIGTERM when the parent dies, so a crash or
/// direct `process::exit` cannot orphan the monitor.
fn die_with_parent(command: &mut Command) {
    // SAFETY: the pre_exec hook only calls an async-signal-safe prctl before
    // exec, as recommended by Linux's PR_SET_PDEATHSIG documentation.
    unsafe {
        command.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
}

fn pick_monitor_schema() -> Option<String> {
    let schemas = command_stdout("gsettings", &["list-schemas"])?;
    for candidate in [
        "org.cinnamon.desktop.interface",
        "org.gnome.desktop.interface",
        "org.mate.interface",
    ] {
        if schemas.lines().any(|line| line.trim() == candidate) {
            return Some(candidate.to_string());
        }
    }
    None
}

/// Starts one event-driven monitor that emits [`THEME_EVENT`] only when the
/// resolved theme actually changes. Every failure is silent: theming still
/// works through the media query and focus re-checks.
pub fn start_watcher(app: AppHandle) {
    std::thread::Builder::new()
        .name("theme-watch".to_string())
        .spawn(move || {
            let Some(schema) = pick_monitor_schema() else {
                return;
            };

            let mut command = Command::new("gsettings");
            command
                .args(["monitor", schema.as_str()])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            die_with_parent(&mut command);

            let mut child = match command.spawn() {
                Ok(child) => child,
                Err(_) => return,
            };
            let Some(stdout) = child.stdout.take() else {
                let _ = child.kill();
                return;
            };
            if let Ok(mut watchers) = WATCHERS.lock() {
                watchers.push(child);
            }

            let mut last = detect().map(str::to_string);
            let reader = std::io::BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                if line.trim().is_empty() {
                    continue;
                }
                let next = detect().map(str::to_string);
                if next != last {
                    last = next.clone();
                    let payload = next.unwrap_or_else(|| "unknown".to_string());
                    let _ = app.emit(THEME_EVENT, payload);
                }
            }
        })
        .ok();
}

/// Best-effort graceful shutdown of the monitor child.
pub fn stop_watcher() {
    if let Ok(mut watchers) = WATCHERS.lock() {
        for child in watchers.iter_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
        watchers.clear();
    }
}
