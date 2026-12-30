use serde::Serialize;
use std::{
    collections::hash_map::DefaultHasher,
    env, fs,
    hash::{Hash, Hasher},
    io::Read,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Deb,
    Rpm,
    Flatpak,
    FlatpakRef,
    AppImage,
    Portable,
    Script,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Package {
    pub path: String,
    pub filename: String,
    pub name: String,
    pub format: String,
    pub version: Option<String>,
    pub description: Option<String>,
    pub size: u64,
    pub action: String,
    pub available: bool,
    pub requirement: Option<String>,
}

fn classify(path: &Path) -> Option<Kind> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "deb" => Some(Kind::Deb),
        "rpm" => Some(Kind::Rpm),
        "flatpak" => Some(Kind::Flatpak),
        "flatpakref" => Some(Kind::FlatpakRef),
        "appimage" => Some(Kind::AppImage),
        "bin" | "x86_64" | "aarch64" => Some(Kind::Portable),
        "sh" | "run" => Some(Kind::Script),
        _ => {
            let mut magic = [0; 4];
            let mut file = fs::File::open(path).ok()?;
            if file.read_exact(&mut magic).is_ok() && magic == *b"\x7fELF" {
                Some(Kind::Portable)
            } else {
                None
            }
        }
    }
}

fn executable(name: &str) -> bool {
    env::var_os("PATH")
        .map(|paths| {
            env::split_paths(&paths).any(|dir| {
                fs::metadata(dir.join(name))
                    .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

fn validate(path: &str) -> Result<(PathBuf, Kind), String> {
    let p = fs::canonicalize(path).map_err(|e| format!("No se pudo abrir el archivo: {e}"))?;
    if !p.is_file() {
        return Err("Selecciona un archivo válido.".into());
    }
    let kind = classify(&p).ok_or("Formato no compatible.")?;
    Ok((p, kind))
}

fn field(command: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(command).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if value.is_empty() { None } else { Some(value) }
}

fn requirement(kind: Kind) -> Option<String> {
    match kind {
        Kind::Deb if !executable("pkexec") || !executable("apt-get") => {
            Some("Se necesitan pkexec y apt-get.".into())
        }
        Kind::Rpm
            if !executable("pkexec")
                || !(executable("dnf") || executable("zypper") || executable("rpm")) =>
        {
            Some("Se necesitan pkexec y un gestor RPM.".into())
        }
        Kind::Flatpak | Kind::FlatpakRef if !executable("flatpak") => {
            Some("Instala Flatpak para continuar.".into())
        }
        _ => None,
    }
}

pub fn inspect(path: &str) -> Result<Package, String> {
    let (p, kind) = validate(path)?;
    let filename = p
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let fallback = p
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let s = p.to_string_lossy();
    let (format, name, version, description, action) = match kind {
        Kind::Deb => (
            "DEB",
            field("dpkg-deb", &["-f", &s, "Package"]),
            field("dpkg-deb", &["-f", &s, "Version"]),
            field("dpkg-deb", &["-f", &s, "Description"])
                .map(|v| v.lines().next().unwrap_or("").to_string()),
            "install",
        ),
        Kind::Rpm => (
            "RPM",
            field("rpm", &["-qp", "--queryformat", "%{NAME}", &s]),
            field(
                "rpm",
                &["-qp", "--queryformat", "%{VERSION}-%{RELEASE}", &s],
            ),
            field("rpm", &["-qp", "--queryformat", "%{SUMMARY}", &s]),
            "install",
        ),
        Kind::Flatpak => ("Flatpak", None, None, None, "install"),
        Kind::FlatpakRef => ("Flatpak Ref", None, None, None, "install"),
        Kind::AppImage => ("AppImage", None, None, None, "install"),
        Kind::Portable => ("Ejecutable", None, None, None, "install"),
        Kind::Script => ("Script", None, None, None, "run"),
    };
    let req = requirement(kind);
    Ok(Package {
        path: s.into_owned(),
        filename,
        name: name.unwrap_or(fallback),
        format: format.into(),
        version,
        description,
        size: fs::metadata(p).map_err(|e| e.to_string())?.len(),
        action: action.into(),
        available: req.is_none(),
        requirement: req,
    })
}

pub fn choose_file() -> Result<Option<String>, String> {
    let mut cmd = if executable("zenity") {
        let mut c = Command::new("zenity");
        c.args(["--file-selection", "--title=Seleccionar paquete para LukiInstaller",
            "--file-filter=Paquetes y ejecutables | *.deb *.rpm *.flatpak *.flatpakref *.AppImage *.appimage *.bin *.run *.sh *.x86_64 *.aarch64",
            "--file-filter=Todos los archivos | *"]);
        c
    } else if executable("kdialog") {
        let mut c = Command::new("kdialog");
        c.args(["--getopenfilename", ".", "*.deb *.rpm *.flatpak *.flatpakref *.AppImage *.appimage *.bin *.run *.sh|Paquetes y ejecutables"]);
        c
    } else {
        return Err("Instala Zenity o KDialog para seleccionar archivos.".into());
    };
    let out = cmd
        .output()
        .map_err(|e| format!("No se pudo abrir el selector: {e}"))?;
    if !out.status.success() {
        return Ok(None);
    }
    let path = String::from_utf8_lossy(&out.stdout)
        .trim_end_matches(['\n', '\r'])
        .to_string();
    Ok(if path.is_empty() { None } else { Some(path) })
}

fn run(mut command: Command) -> Result<String, String> {
    let out = command
        .output()
        .map_err(|e| format!("No se pudo iniciar la operación: {e}"))?;
    finish(out)
}

fn finish(out: Output) -> Result<String, String> {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let output = format!("{stdout}\n{stderr}").trim().to_string();
    if out.status.success() {
        Ok(if output.is_empty() {
            "Operación completada.".into()
        } else {
            output
        })
    } else {
        Err(format!(
            "La operación terminó con código {:?}.\n{}",
            out.status.code(),
            output
        ))
    }
}

fn privileged(program: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new("pkexec");
    cmd.arg(program).args(args);
    cmd
}

fn clean_name(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn desktop_exec(path: &Path) -> String {
    let escaped = path
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('`', "\\`")
        .replace('$', "\\$")
        .replace('%', "%%");
    // Desktop entry string escaping is applied before Exec argument parsing.
    format!("\"{}\"", escaped.replace('\\', "\\\\"))
}

fn install_portable(path: &Path) -> Result<String, String> {
    let home = env::var_os("HOME").ok_or("No se encontró el directorio personal.")?;
    let data = env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(&home).join(".local/share"));
    install_portable_at(path, Path::new(&home), &data)
}

fn install_portable_at(path: &Path, home: &Path, data: &Path) -> Result<String, String> {
    let filename = path
        .file_name()
        .ok_or("Nombre de archivo inválido.")?
        .to_string_lossy();
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let mut hasher = DefaultHasher::new();
    filename.hash(&mut hasher);
    let id = format!("luki-{:016x}", hasher.finish());
    let dir = home.join(".local/opt/lukiinstaller").join(&id);
    let apps = data.join("applications");
    fs::create_dir_all(&dir)
        .and_then(|_| fs::create_dir_all(&apps))
        .map_err(|e| e.to_string())?;
    let dest = dir.join(filename.as_ref());
    let temp = dir.join(".installing");
    fs::copy(path, &temp)
        .and_then(|_| fs::set_permissions(&temp, fs::Permissions::from_mode(0o755)))
        .and_then(|_| fs::rename(&temp, &dest))
        .map_err(|e| format!("No se pudo copiar el ejecutable: {e}"))?;
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName={}\nExec={}\nIcon=application-x-executable\nTerminal=false\nCategories=Utility;\n",
        clean_name(&stem),
        desktop_exec(&dest)
    );
    fs::write(apps.join(format!("{id}.desktop")), entry)
        .map_err(|e| format!("No se pudo crear el lanzador: {e}"))?;
    if executable("update-desktop-database") {
        let _ = Command::new("update-desktop-database").arg(&apps).output();
    }
    Ok(format!(
        "Aplicación instalada en {}\nLanzador creado en el menú de aplicaciones.",
        dest.display()
    ))
}

pub fn contents(path: &str) -> Result<String, String> {
    let (p, kind) = validate(path)?;
    let mut cmd = match kind {
        Kind::Deb => {
            let mut cmd = Command::new("dpkg-deb");
            cmd.arg("--contents");
            cmd
        }
        Kind::Rpm => {
            let mut cmd = Command::new("rpm");
            cmd.args(["-qpl", "--"]);
            cmd
        }
        _ => return Err("Este formato no ofrece una lista de archivos.".into()),
    };
    cmd.arg(p);
    let output = run(cmd)?;
    let mut lines = output.lines();
    let mut result = lines.by_ref().take(10_000).collect::<Vec<_>>().join("\n");
    if lines.next().is_some() {
        result.push_str("\nLa lista se ha limitado a 10 000 líneas.");
    }
    Ok(result)
}

fn run_script(path: &Path) -> Result<String, String> {
    let mut magic = [0; 4];
    let is_elf = fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut magic))
        .map(|_| magic == *b"\x7fELF")
        .unwrap_or(false);
    if !is_elf {
        let mut cmd = Command::new(if executable("bash") { "bash" } else { "sh" });
        cmd.arg(path);
        return run(cmd);
    }
    if fs::metadata(path)
        .map(|m| m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
    {
        return run(Command::new(path));
    }
    // Run a temporary executable copy without changing the original file's permissions.
    use std::os::unix::fs::DirBuilderExt;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let dir = env::temp_dir().join(format!("luki-run-{}-{stamp}", std::process::id()));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|e| e.to_string())?;
    let copy = dir.join("installer");
    let result = (|| {
        fs::copy(path, &copy)
            .and_then(|_| fs::set_permissions(&copy, fs::Permissions::from_mode(0o700)))
            .map_err(|e| format!("No se pudo preparar el instalador: {e}"))?;
        run(Command::new(&copy))
    })();
    let _ = fs::remove_dir_all(&dir);
    result
}

pub fn install(path: &str) -> Result<String, String> {
    let (p, kind) = validate(path)?;
    if let Some(req) = requirement(kind) {
        return Err(req);
    }
    let s = p
        .to_str()
        .ok_or("La ruta contiene caracteres no compatibles.")?;
    match kind {
        Kind::Deb => run(privileged("apt-get", &["install", "-y", "--", s])),
        Kind::Rpm if executable("dnf") => run(privileged("dnf", &["install", "-y", "--", s])),
        Kind::Rpm if executable("zypper") => run(privileged(
            "zypper",
            &["--non-interactive", "install", "--", s],
        )),
        Kind::Rpm => run(privileged("rpm", &["-Uvh", "--", s])),
        Kind::Flatpak | Kind::FlatpakRef => {
            let mut cmd = Command::new("flatpak");
            cmd.args([
                "install",
                "--user",
                "--assumeyes",
                "--noninteractive",
                "--",
                s,
            ]);
            run(cmd)
        }
        Kind::AppImage | Kind::Portable => install_portable(&p),
        Kind::Script => run_script(&p),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recognizes_formats_case_insensitively() {
        for (name, kind) in [
            ("a.DEB", Kind::Deb),
            ("a.rpm", Kind::Rpm),
            ("a.AppImage", Kind::AppImage),
            ("a.flatpak", Kind::Flatpak),
            ("a.flatpakref", Kind::FlatpakRef),
            ("a.run", Kind::Script),
            ("a.bin", Kind::Portable),
        ] {
            assert_eq!(classify(Path::new(name)), Some(kind));
        }
    }
    #[test]
    fn rejects_missing_files() {
        assert!(validate("/this-file-does-not-exist-luki.deb").is_err());
    }
    #[test]
    fn desktop_arguments_are_quoted() {
        let value = desktop_exec(Path::new("/home/user/My app%name"));
        assert!(value.starts_with('"') && value.ends_with('"'));
        assert!(value.contains("%%"));
    }
    #[test]
    fn desktop_names_do_not_inject_entries() {
        assert_eq!(clean_name("a\nExec=bad"), "a Exec=bad");
    }
    fn test_dir(label: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("luki-test-{label}-{}-{stamp}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn portable_install_creates_executable_and_launcher() {
        let dir = test_dir("portable");
        let source = dir.join("My App.AppImage");
        fs::write(&source, b"example").unwrap();
        let home = dir.join("home");
        let data = dir.join("data");
        install_portable_at(&source, &home, &data).unwrap();
        let launcher = fs::read_dir(data.join("applications"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().is_some_and(|ext| ext == "desktop"))
            .unwrap();
        let entry = fs::read_to_string(launcher).unwrap();
        assert!(entry.contains("Name=My App"));
        assert!(entry.contains("Exec=\""));
        let installed = fs::read_dir(home.join(".local/opt/lukiinstaller"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path()
            .join("My App.AppImage");
        assert_eq!(fs::read(&installed).unwrap(), b"example");
        assert_ne!(
            fs::metadata(installed).unwrap().permissions().mode() & 0o111,
            0
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn runs_text_installer_without_changing_permissions() {
        let dir = test_dir("script");
        let script = dir.join("test.run");
        fs::write(&script, b"printf 'installer test'").unwrap();
        assert_eq!(run_script(&script).unwrap(), "installer test");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reads_deb_metadata_and_contents() {
        if !executable("dpkg-deb") {
            return;
        }
        let dir = test_dir("deb");
        let root = dir.join("root");
        fs::create_dir_all(root.join("DEBIAN")).unwrap();
        fs::create_dir_all(root.join("usr/share/luki-test")).unwrap();
        fs::write(root.join("DEBIAN/control"), "Package: luki-test\nVersion: 1.2.3\nArchitecture: all\nMaintainer: Test <test@example.org>\nDescription: Test package\n").unwrap();
        fs::write(root.join("usr/share/luki-test/example"), "test").unwrap();
        let deb = dir.join("test.deb");
        assert!(
            Command::new("dpkg-deb")
                .arg("--build")
                .arg(&root)
                .arg(&deb)
                .output()
                .unwrap()
                .status
                .success()
        );
        let path = deb.to_str().unwrap();
        let package = inspect(path).unwrap();
        assert_eq!(package.name, "luki-test");
        assert_eq!(package.version.as_deref(), Some("1.2.3"));
        assert!(
            contents(path)
                .unwrap()
                .contains("usr/share/luki-test/example")
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
