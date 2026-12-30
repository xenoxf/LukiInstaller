use serde::{Deserialize, Serialize};
use std::{
    collections::hash_map::DefaultHasher,
    env, fs,
    hash::{Hash, Hasher},
    io::Read,
    os::unix::fs::PermissionsExt,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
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
    /// Data URL (`data:image/png;base64,...`) with the real icon of the package.
    pub logo: Option<String>,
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

// ---------------------------------------------------------------------------
// Images and desktop entries
// ---------------------------------------------------------------------------

struct Image {
    bytes: Vec<u8>,
    ext: String,
    mime: &'static str,
}

impl Image {
    fn from_bytes(bytes: Vec<u8>, path: &str) -> Option<Self> {
        if bytes.is_empty() || bytes.len() > 4 * 1024 * 1024 {
            return None;
        }
        let (ext, mime) = sniff_image(&bytes, path)?;
        Some(Image { bytes, ext, mime })
    }

    fn data_url(&self) -> String {
        format!("data:{};base64,{}", self.mime, base64(&self.bytes))
    }
}

fn sniff_image(bytes: &[u8], path: &str) -> Option<(String, &'static str)> {
    if let Some(mime) = sniff_mime(bytes) {
        let ext = match mime {
            "image/png" => "png",
            "image/jpeg" => "jpg",
            "image/webp" => "webp",
            "image/gif" => "gif",
            "image/x-icon" => "ico",
            "image/svg+xml" => "svg",
            _ => "img",
        };
        return Some((ext.to_string(), mime));
    }
    let ext = path.rsplit('.').next()?.to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        _ => return None,
    };
    Some((ext, mime))
}

fn sniff_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(b"\xff\xd8\xff") {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.starts_with(b"\x00\x00\x01\x00") {
        return Some("image/x-icon");
    }
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    let head = &bytes[start..bytes.len().min(start + 512)];
    let text = String::from_utf8_lossy(head);
    let lower = text.to_ascii_lowercase();
    if lower.starts_with("<svg") || (lower.starts_with("<?xml") && lower.contains("<svg")) {
        return Some("image/svg+xml");
    }
    None
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        let b = *chunk.get(1).unwrap_or(&0);
        let c = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(a >> 2) as usize] as char);
        out.push(TABLE[(((a & 0x03) << 4) | (b >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b & 0x0f) << 2) | (c >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(c & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[derive(Debug, Default, Clone)]
struct DesktopEntry {
    name: Option<String>,
    generic_name: Option<String>,
    comment: Option<String>,
    icon: Option<String>,
    categories: Option<String>,
    keywords: Option<String>,
    mime_type: Option<String>,
    startup_wm_class: Option<String>,
    exec: Option<String>,
    version: Option<String>,
    terminal: bool,
}

fn parse_desktop(text: &str) -> DesktopEntry {
    let mut entry = DesktopEntry::default();
    let mut in_main = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            in_main = line == "[Desktop Entry]";
            continue;
        }
        if !in_main || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "Name" => entry.name = Some(value.to_string()),
            "Name[es]" => entry.name = Some(value.to_string()),
            "Comment" => entry.comment = Some(value.to_string()),
            "Comment[es]" => entry.comment = Some(value.to_string()),
            "GenericName" => entry.generic_name = Some(value.to_string()),
            "Icon" => entry.icon = Some(value.to_string()),
            "Categories" => entry.categories = Some(value.to_string()),
            "Keywords" => entry.keywords = Some(value.to_string()),
            "MimeType" => entry.mime_type = Some(value.to_string()),
            "StartupWMClass" => entry.startup_wm_class = Some(value.to_string()),
            "Exec" => entry.exec = Some(value.to_string()),
            "X-AppImage-Version" => entry.version = Some(value.to_string()),
            "Terminal" => entry.terminal = value.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }
    entry
}

fn clean_name(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

fn desktop_exec(path: &Path) -> String {
    let escaped = path
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('`', "\\`")
        .replace('$', "\\$")
        .replace('%', "%%");
    format!("\"{escaped}\"")
}

/// Returns the first Exec token and the rest of the command line, honouring quotes.
fn split_first_exec_token(input: &str) -> Option<(&str, &str)> {
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= bytes.len() {
        return None;
    }
    let start = i;
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    while i < bytes.len() {
        let c = bytes[i];
        if escaped {
            escaped = false;
        } else if c == b'\\' {
            escaped = true;
        } else if let Some(q) = quote {
            if c == q {
                quote = None;
            }
        } else if c == b'"' || c == b'\'' {
            quote = Some(c);
        } else if c.is_ascii_whitespace() {
            break;
        }
        i += 1;
    }
    Some((&input[start..i], input[i..].trim()))
}

fn exec_with_arguments(path: &Path, original: &str) -> String {
    let quoted = desktop_exec(path);
    let Some((first, rest)) = split_first_exec_token(original) else {
        return quoted;
    };
    // Wrappers such as `env` or `sh -c` cannot have their first token replaced safely.
    if first == "env" || first == "sh" || first == "bash" || rest.is_empty() {
        return quoted;
    }
    format!("{quoted} {}", clean_name(rest))
}

fn render_desktop_entry(
    desktop: Option<&DesktopEntry>,
    name: &str,
    exec: &Path,
    icon: &str,
) -> String {
    let mut lines = vec![
        "[Desktop Entry]".to_string(),
        "Type=Application".to_string(),
        format!("Name={}", clean_name(name)),
    ];
    if let Some(d) = desktop {
        if let Some(v) = &d.generic_name {
            lines.push(format!("GenericName={}", clean_name(v)));
        }
        if let Some(v) = &d.comment {
            lines.push(format!("Comment={}", clean_name(v)));
        }
    }
    let exec_line = desktop
        .and_then(|d| d.exec.as_deref())
        .map(|original| exec_with_arguments(exec, original))
        .unwrap_or_else(|| desktop_exec(exec));
    lines.push(format!("Exec={exec_line}"));
    lines.push(format!("Icon={}", clean_name(icon)));
    lines.push(format!(
        "Terminal={}",
        if desktop.is_some_and(|d| d.terminal) {
            "true"
        } else {
            "false"
        }
    ));
    let categories = desktop
        .and_then(|d| d.categories.as_deref())
        .filter(|v| !v.trim().is_empty())
        .unwrap_or("Utility;");
    lines.push(format!("Categories={}", clean_name(categories)));
    if let Some(d) = desktop {
        if let Some(v) = &d.mime_type {
            lines.push(format!("MimeType={}", clean_name(v)));
        }
        if let Some(v) = &d.keywords {
            lines.push(format!("Keywords={}", clean_name(v)));
        }
        if let Some(v) = &d.startup_wm_class {
            lines.push(format!("StartupWMClass={}", clean_name(v)));
        }
    }
    lines.push("X-LukiInstaller=true".to_string());
    format!("{}\n", lines.join("\n"))
}

// ---------------------------------------------------------------------------
// Package archives (used to read the embedded .desktop file and icon)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Member {
    /// Path relative to the archive root (no leading `./` or `/`).
    path: String,
    /// Symlink target as stored in the archive.
    link: Option<String>,
    dir: bool,
}

fn clean_member(raw: &str) -> Option<String> {
    let mut p = raw.trim();
    while let Some(rest) = p.strip_prefix("./") {
        p = rest;
    }
    let p = p.trim_start_matches('/');
    if p.is_empty() {
        None
    } else {
        Some(p.to_string())
    }
}

trait Archive {
    fn members(&self) -> Result<Vec<Member>, String>;
    fn read(&self, member: &str) -> Result<Vec<u8>, String>;
}

fn parse_dpkg_line(line: &str) -> Option<Member> {
    let bytes = line.as_bytes();
    if bytes.is_empty() || !matches!(bytes[0], b'-' | b'd' | b'l' | b'c' | b'b' | b'p' | b's') {
        return None;
    }
    let idx = line.find("./")?;
    let body = &line[idx..];
    let (path, link) = match body.split_once(" -> ") {
        Some((p, l)) => (p, Some(l.trim().to_string())),
        None => (body, None),
    };
    Some(Member {
        path: clean_member(path)?,
        link,
        dir: bytes[0] == b'd',
    })
}

struct DebArchive {
    file: PathBuf,
}

impl Archive for DebArchive {
    fn members(&self) -> Result<Vec<Member>, String> {
        let out = Command::new("dpkg-deb")
            .arg("--contents")
            .arg(&self.file)
            .output()
            .map_err(|e| format!("No se pudo leer el paquete: {e}"))?;
        if !out.status.success() {
            return Err("No se pudo leer el contenido del paquete DEB.".into());
        }
        let text = String::from_utf8_lossy(&out.stdout);
        Ok(text.lines().filter_map(parse_dpkg_line).collect())
    }

    fn read(&self, member: &str) -> Result<Vec<u8>, String> {
        let mut producer = Command::new("dpkg-deb")
            .arg("--fsys-tarfile")
            .arg(&self.file)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("No se pudo extraer el archivo: {e}"))?;
        let Some(stdout) = producer.stdout.take() else {
            return Err("No se pudo leer el flujo del paquete.".into());
        };
        let out = Command::new("tar")
            .args(["-xOf", "-", &format!("./{member}")])
            .stdin(Stdio::from(stdout))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .map_err(|e| format!("No se pudo extraer el archivo: {e}"))?;
        let _ = producer.wait();
        if out.status.success() {
            Ok(out.stdout)
        } else {
            Err(format!("No se pudo extraer {member} del paquete."))
        }
    }
}

struct RpmArchive {
    file: PathBuf,
}

fn cpio_read(file: &Path, member: &str) -> Result<Vec<u8>, String> {
    for pattern in [format!("./{member}"), member.to_string()] {
        let mut producer = Command::new("rpm2cpio")
            .arg(file)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("No se pudo extraer el paquete RPM: {e}"))?;
        let Some(stdout) = producer.stdout.take() else {
            continue;
        };
        let out = Command::new("cpio")
            .args(["-i", "--quiet", "--to-stdout", &pattern])
            .stdin(Stdio::from(stdout))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .map_err(|e| format!("No se pudo extraer el archivo: {e}"))?;
        let _ = producer.wait();
        if out.status.success() && !out.stdout.is_empty() {
            return Ok(out.stdout);
        }
    }
    Err(format!("No se pudo extraer {member} del paquete RPM."))
}

impl Archive for RpmArchive {
    fn members(&self) -> Result<Vec<Member>, String> {
        let out = Command::new("rpm")
            .args(["-qpl", "--"])
            .arg(&self.file)
            .output()
            .map_err(|e| format!("No se pudo leer el paquete RPM: {e}"))?;
        if !out.status.success() {
            return Err("No se pudo leer el contenido del paquete RPM.".into());
        }
        let text = String::from_utf8_lossy(&out.stdout);
        Ok(text
            .lines()
            .filter_map(clean_member)
            .map(|path| Member {
                path,
                link: None,
                dir: false,
            })
            .collect())
    }

    fn read(&self, member: &str) -> Result<Vec<u8>, String> {
        cpio_read(&self.file, member)
    }
}

struct SquashfsArchive {
    file: PathBuf,
    offset: u64,
}

fn squashfs_valid(file: &Path, offset: u64) -> bool {
    Command::new("unsquashfs")
        .args(["-o", &offset.to_string(), "-s"])
        .arg(file)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Finds the embedded squashfs without executing the AppImage.
fn find_squashfs_offset(file: &Path) -> Option<u64> {
    let meta = fs::metadata(file).ok()?;
    if meta.len() < 4 {
        return None;
    }
    let wanted = meta.len().min(16 * 1024 * 1024) as usize;
    let mut data = vec![0u8; wanted];
    let mut handle = fs::File::open(file).ok()?;
    let mut got = 0;
    while got < wanted {
        let n = handle.read(&mut data[got..]).ok()?;
        if n == 0 {
            break;
        }
        got += n;
    }
    data.truncate(got);
    if data.len() < 4 {
        return None;
    }
    for i in 0..=data.len() - 4 {
        if &data[i..i + 4] == b"hsqs" {
            let offset = i as u64;
            if squashfs_valid(file, offset) {
                return Some(offset);
            }
        }
    }
    None
}

fn parse_squashfs_line(line: &str) -> Option<Member> {
    let idx = line.find("squashfs-root/")?;
    let rest = &line[idx + "squashfs-root/".len()..];
    let dir = line.starts_with('d');
    let (path, link) = match rest.split_once(" -> ") {
        Some((p, l)) => (p, Some(l.trim().to_string())),
        None => (rest, None),
    };
    Some(Member {
        path: clean_member(path)?,
        link,
        dir,
    })
}

impl Archive for SquashfsArchive {
    fn members(&self) -> Result<Vec<Member>, String> {
        let out = Command::new("unsquashfs")
            .args(["-o", &self.offset.to_string(), "-ll"])
            .arg(&self.file)
            .output()
            .map_err(|e| format!("No se pudo leer la imagen: {e}"))?;
        if !out.status.success() {
            return Err("No se pudo leer el contenido de la AppImage.".into());
        }
        let text = String::from_utf8_lossy(&out.stdout);
        Ok(text.lines().filter_map(parse_squashfs_line).collect())
    }

    fn read(&self, member: &str) -> Result<Vec<u8>, String> {
        let out = Command::new("unsquashfs")
            .args(["-o", &self.offset.to_string(), "-cat"])
            .arg(&self.file)
            .arg(member)
            .output()
            .map_err(|e| format!("No se pudo extraer el archivo: {e}"))?;
        if out.status.success() {
            Ok(out.stdout)
        } else {
            Err(format!("No se pudo extraer {member} de la imagen."))
        }
    }
}

struct Extracted {
    desktop: Option<DesktopEntry>,
    icon: Option<Image>,
}

fn archive_for(kind: Kind, path: &Path) -> Option<Box<dyn Archive>> {
    match kind {
        Kind::Deb => Some(Box::new(DebArchive {
            file: path.to_path_buf(),
        })),
        Kind::Rpm => Some(Box::new(RpmArchive {
            file: path.to_path_buf(),
        })),
        Kind::AppImage => {
            let offset = find_squashfs_offset(path)?;
            Some(Box::new(SquashfsArchive {
                file: path.to_path_buf(),
                offset,
            }))
        }
        _ => None,
    }
}

fn resolve_member(members: &[Member], path: &str) -> String {
    let mut current = path.to_string();
    for _ in 0..8 {
        let Some(member) = members.iter().find(|m| m.path == current) else {
            return current;
        };
        let Some(link) = &member.link else {
            return current;
        };
        let target = link.trim();
        let mut base = PathBuf::new();
        if !target.starts_with('/') {
            if let Some(parent) = Path::new(&current).parent() {
                base.push(parent);
            }
        }
        base.push(target.trim_start_matches('/'));
        let mut parts: Vec<String> = Vec::new();
        for component in base.components() {
            match component {
                Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
                Component::ParentDir => {
                    parts.pop();
                }
                _ => {}
            }
        }
        let next = parts.join("/");
        if next.is_empty() || next == current {
            return current;
        }
        current = next;
    }
    current
}

fn pick_desktop(members: &[Member], hint: &str) -> Option<String> {
    let hint = hint.to_ascii_lowercase();
    let mut scored: Vec<(u8, &str)> = members
        .iter()
        .filter(|m| !m.dir && m.link.is_none() && m.path.ends_with(".desktop"))
        .map(|m| {
            let stem = Path::new(&m.path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let in_applications = m.path.starts_with("usr/share/applications/")
                || m.path.starts_with("usr/local/share/applications/");
            let mut rank = if in_applications { 0 } else { 10 };
            if stem == hint {
                rank += 0;
            } else if stem.contains(&hint) || hint.contains(&stem) {
                rank += 1;
            } else {
                rank += 2;
            }
            (rank, m.path.as_str())
        })
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
    scored.first().map(|(_, path)| path.to_string())
}

fn icon_score(path: &str) -> i32 {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "svg" => 1000,
        "png" => path
            .split('/')
            .find_map(|part| {
                let (w, _h) = part.split_once('x')?;
                w.parse::<i32>().ok().filter(|v| (16..=1024).contains(v))
            })
            .unwrap_or(48),
        "ico" => 64,
        "jpg" | "jpeg" | "webp" => 40,
        _ => 0,
    }
}

fn pick_icon(members: &[Member], desktop: Option<&DesktopEntry>, hint: &str) -> Option<String> {
    let icon = desktop
        .and_then(|d| d.icon.as_deref())
        .map(|v| v.trim().trim_matches('"'))
        .filter(|v| !v.is_empty());
    let hint = hint.to_ascii_lowercase();
    let mut best: Option<(i32, &str)> = None;
    for member in members.iter().filter(|m| !m.dir && icon_score(&m.path) > 0) {
        let file_name = Path::new(&member.path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let stem = file_name
            .rsplit_once('.')
            .map(|(s, _)| s)
            .unwrap_or(file_name);
        let matches = match icon {
            Some(wanted) => {
                let wanted_clean = clean_member(wanted).unwrap_or_else(|| wanted.to_string());
                member.path == wanted_clean
                    || file_name.eq_ignore_ascii_case(wanted)
                    || stem.eq_ignore_ascii_case(wanted)
            }
            None => stem.eq_ignore_ascii_case(&hint),
        };
        if matches {
            let score = icon_score(&member.path);
            if best.is_none_or(|(current, _)| score > current) {
                best = Some((score, member.path.as_str()));
            }
        }
    }
    best.map(|(_, path)| path.to_string())
}

fn system_icon(icon: &str) -> Option<Image> {
    let icon = icon.trim().trim_matches('"');
    if icon.is_empty() || icon.contains('/') {
        return None;
    }
    let mut roots: Vec<PathBuf> = vec![
        PathBuf::from("/usr/share/icons"),
        PathBuf::from("/usr/local/share/icons"),
        PathBuf::from("/usr/share/pixmaps"),
    ];
    if let Some(home) = env::var_os("HOME") {
        roots.push(Path::new(&home).join(".local/share/icons"));
        roots.push(
            Path::new(&home).join(".local/share/flatpak/exports/share/icons"),
        );
    }
    if let Some(data) = env::var_os("XDG_DATA_HOME") {
        roots.push(Path::new(&data).join("icons"));
    }
    roots.push(PathBuf::from("/var/lib/flatpak/exports/share/icons"));
    let sizes = [
        "512x512", "256x256", "128x128", "96x96", "64x64", "48x48", "32x32", "scalable",
    ];
    for root in roots {
        for size in sizes {
            for ext in ["png", "svg"] {
                let candidate = root
                    .join("hicolor")
                    .join(size)
                    .join("apps")
                    .join(format!("{icon}.{ext}"));
                if let Ok(bytes) = fs::read(&candidate) {
                    if let Some(image) = Image::from_bytes(bytes, &candidate.to_string_lossy()) {
                        return Some(image);
                    }
                }
            }
        }
        for ext in ["png", "svg"] {
            let candidate = root.join(format!("{icon}.{ext}"));
            if let Ok(bytes) = fs::read(&candidate) {
                if let Some(image) = Image::from_bytes(bytes, &candidate.to_string_lossy()) {
                    return Some(image);
                }
            }
        }
    }
    None
}

fn read_icon(
    archive: &dyn Archive,
    members: &[Member],
    candidate: Option<String>,
) -> Option<Image> {
    let mut candidates: Vec<String> = Vec::new();
    if let Some(candidate) = candidate {
        candidates.push(candidate);
    }
    if let Some(dir_icon) = members
        .iter()
        .find(|m| !m.dir && (m.path == ".DirIcon" || m.path.ends_with("/.DirIcon")))
    {
        candidates.push(dir_icon.path.clone());
    }
    for candidate in candidates {
        let resolved = resolve_member(members, &candidate);
        if let Ok(bytes) = archive.read(&resolved) {
            if let Some(image) = Image::from_bytes(bytes, &resolved) {
                return Some(image);
            }
        }
    }
    None
}

fn extract_info(kind: Kind, path: &Path, hint: &str) -> Option<Extracted> {
    let archive = archive_for(kind, path)?;
    let members = archive.members().ok()?;
    let desktop = pick_desktop(&members, hint)
        .and_then(|member| archive.read(&member).ok())
        .map(|bytes| parse_desktop(&String::from_utf8_lossy(&bytes)));

    let mut icon = read_icon(
        archive.as_ref(),
        &members,
        pick_icon(&members, desktop.as_ref(), hint),
    );
    if icon.is_none() {
        if let Some(name) = desktop.as_ref().and_then(|d| d.icon.as_deref()) {
            icon = system_icon(name);
        }
    }
    Some(Extracted { desktop, icon })
}

// ---------------------------------------------------------------------------
// Flatpak helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
struct FlatpakRef {
    title: Option<String>,
    name: Option<String>,
    branch: Option<String>,
    url: Option<String>,
}

fn parse_flatpakref(text: &str) -> FlatpakRef {
    let mut result = FlatpakRef::default();
    let mut in_ref = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            in_ref = line == "[Flatpak Ref]";
            continue;
        }
        if !in_ref {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "Title" => result.title = Some(value.to_string()),
            "Name" => result.name = Some(value.to_string()),
            "Branch" => result.branch = Some(value.to_string()),
            "Url" => result.url = Some(value.to_string()),
            _ => {}
        }
    }
    result
}

/// Reads the `app/<id>/<arch>/<branch>` ref stored in the header of a .flatpak bundle.
fn flatpak_bundle_ref(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    let wanted = meta.len().min(4 * 1024 * 1024) as usize;
    let mut data = vec![0u8; wanted];
    let mut handle = fs::File::open(path).ok()?;
    let mut got = 0;
    while got < wanted {
        let n = handle.read(&mut data[got..]).ok()?;
        if n == 0 {
            break;
        }
        got += n;
    }
    let start = data.windows(4).position(|w| w == b"app/")?;
    let end = data[start..]
        .iter()
        .position(|b| b.is_ascii_whitespace() || *b == 0)
        .map(|len| start + len)
        .unwrap_or(data.len());
    let raw = String::from_utf8_lossy(&data[start..end]);
    let mut parts = raw.split('/');
    let kind = parts.next()?;
    let id = parts.next()?;
    let arch = parts.next()?;
    let branch = parts.next()?;
    if kind == "app" && !id.is_empty() && !arch.is_empty() && !branch.is_empty() {
        Some(format!("{id}/{arch}/{branch}"))
    } else {
        None
    }
}

fn valid_app_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 255
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
}

fn curl(args: &[&str], url: &str, max_time: &str) -> Option<Vec<u8>> {
    if !executable("curl") {
        return None;
    }
    let out = Command::new("curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--max-time",
            max_time,
            "--proto",
            "=https",
            "--max-filesize",
            "4000000",
        ])
        .args(args)
        .arg(url)
        .output()
        .ok()?;
    if out.status.success() && !out.stdout.is_empty() {
        Some(out.stdout)
    } else {
        None
    }
}

#[derive(Deserialize)]
struct FlathubApp {
    name: Option<String>,
    summary: Option<String>,
    icon: Option<String>,
}

fn flathub_info(app_id: &str) -> Option<FlathubApp> {
    if !valid_app_id(app_id) {
        return None;
    }
    let url = format!("https://flathub.org/api/v2/appstream/{app_id}");
    let body = curl(&[], &url, "4")?;
    serde_json::from_slice(&body).ok()
}

fn flatpak_app_id(path: &Path, kind: Kind, ref_data: &FlatpakRef) -> Option<String> {
    match kind {
        Kind::FlatpakRef => ref_data.name.clone(),
        Kind::Flatpak => {
            if let Some(reference) = flatpak_bundle_ref(path) {
                reference.split('/').next().map(|s| s.to_string())
            } else {
                None
            }
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Inspection and file listing
// ---------------------------------------------------------------------------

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
    let s = p.to_string_lossy().into_owned();
    let (format, mut name, mut version, mut description, action) = match kind {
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

    let mut ref_data = FlatpakRef::default();
    let mut logo = None;

    if matches!(kind, Kind::Flatpak | Kind::FlatpakRef) {
        let app_id = match kind {
            Kind::FlatpakRef => {
                if let Ok(text) = fs::read_to_string(&p) {
                    ref_data = parse_flatpakref(&text);
                }
                name = ref_data.title.clone().or_else(|| ref_data.name.clone());
                version = ref_data.branch.clone();
                flatpak_app_id(&p, kind, &ref_data)
            }
            _ => flatpak_app_id(&p, kind, &ref_data),
        };
        if let Some(app_id) = app_id.as_deref() {
            if let Some(info) = flathub_info(app_id) {
                name = name.or(info.name);
                description = description.or(info.summary);
                if let Some(url) = info.icon.as_deref().filter(|u| u.starts_with("https://")) {
                    logo = curl(&[], url, "6")
                        .and_then(|bytes| Image::from_bytes(bytes, url))
                        .map(|image| image.data_url());
                }
            }
        }
    } else if matches!(kind, Kind::Deb | Kind::Rpm | Kind::AppImage) {
        let hint = name.clone().unwrap_or_else(|| fallback.clone());
        if let Some(extracted) = extract_info(kind, &p, &hint) {
            if kind == Kind::AppImage {
                if let Some(desktop) = &extracted.desktop {
                    name = name.or_else(|| desktop.name.clone());
                    description = description.or_else(|| desktop.comment.clone());
                    version = version.or_else(|| desktop.version.clone());
                }
                if name.is_none() {
                    name = Some(fallback.clone());
                }
            }
            logo = extracted.icon.map(|image| image.data_url());
        }
        if logo.is_none() {
            if let Some(app_id) = name.as_deref() {
                logo = system_icon(app_id).map(|image| image.data_url());
            }
        }
    }

    let req = requirement(kind);
    Ok(Package {
        path: s,
        filename,
        name: name.unwrap_or(fallback),
        format: format.into(),
        version,
        description,
        size: fs::metadata(p).map_err(|e| e.to_string())?.len(),
        action: action.into(),
        available: req.is_none(),
        requirement: req,
        logo,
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

fn run_capture(mut command: Command) -> Result<String, String> {
    let out = command
        .output()
        .map_err(|e| format!("No se pudo iniciar la operación: {e}"))?;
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

fn read_lines<R: Read>(mut reader: R, is_err: bool, tx: mpsc::Sender<(String, bool)>) {
    let mut buf = [0u8; 4096];
    let mut pending: Vec<u8> = Vec::new();
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        for &byte in &buf[..n] {
            if byte == b'\n' || byte == b'\r' {
                emit_pending(&mut pending, &tx, is_err);
            } else {
                pending.push(byte);
            }
        }
    }
    emit_pending(&mut pending, &tx, is_err);
}

fn emit_pending(pending: &mut Vec<u8>, tx: &mpsc::Sender<(String, bool)>, is_err: bool) {
    if pending.is_empty() {
        return;
    }
    let text = String::from_utf8_lossy(pending);
    let line = text.trim().to_string();
    pending.clear();
    if !line.is_empty() {
        let _ = tx.send((line, is_err));
    }
}

fn run_streaming(
    mut command: Command,
    on_line: &mut dyn FnMut(&str, bool),
) -> Result<String, String> {
    command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null());
    let mut child = command
        .spawn()
        .map_err(|e| format!("No se pudo iniciar la operación: {e}"))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (tx, rx) = mpsc::channel::<(String, bool)>();
    let out_thread = stdout.map(|reader| {
        let tx = tx.clone();
        thread::spawn(move || read_lines(reader, false, tx))
    });
    let err_thread = stderr.map(|reader| {
        let tx = tx.clone();
        thread::spawn(move || read_lines(reader, true, tx))
    });
    drop(tx);
    let mut output = String::new();
    for (line, is_err) in rx {
        if !output.is_empty() {
            output.push('\n');
        }
        output.push_str(&line);
        on_line(&line, is_err);
    }
    if let Some(handle) = out_thread {
        let _ = handle.join();
    }
    if let Some(handle) = err_thread {
        let _ = handle.join();
    }
    let status = child
        .wait()
        .map_err(|e| format!("No se pudo esperar al proceso: {e}"))?;
    if status.success() {
        Ok(output)
    } else {
        Err(format!(
            "La operación terminó con código {:?}.\n{}",
            status.code(),
            output
        ))
    }
}

fn privileged(program: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new("pkexec");
    cmd.arg(program).args(args);
    cmd
}

fn privileged_env(program: &str, args: &[&str], vars: &[(&str, &str)]) -> Command {
    let mut cmd = Command::new("pkexec");
    cmd.arg("env");
    for (key, value) in vars {
        cmd.arg(format!("{key}={value}"));
    }
    cmd.arg(program).args(args);
    cmd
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
        .to_string_lossy()
        .into_owned();
    let stem = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let mut hasher = DefaultHasher::new();
    filename.hash(&mut hasher);
    let id = format!("luki-{:016x}", hasher.finish());
    let dir = home.join(".local/opt/lukiinstaller").join(&id);
    let apps = data.join("applications");
    fs::create_dir_all(&dir)
        .and_then(|_| fs::create_dir_all(&apps))
        .map_err(|e| e.to_string())?;
    let dest = dir.join(&filename);
    let temp = dir.join(".installing");
    fs::copy(path, &temp)
        .and_then(|_| fs::set_permissions(&temp, fs::Permissions::from_mode(0o755)))
        .and_then(|_| fs::rename(&temp, &dest))
        .map_err(|e| format!("No se pudo copiar el ejecutable: {e}"))?;

    let is_appimage = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("appimage"));
    let extracted = if is_appimage {
        extract_info(Kind::AppImage, path, &stem)
    } else {
        None
    };
    let desktop = extracted.as_ref().and_then(|e| e.desktop.clone());
    let icon = extracted.and_then(|e| e.icon);
    let icon_field = match icon {
        Some(image) => {
            let icon_path = dir.join(format!("icon.{}", image.ext));
            fs::write(&icon_path, &image.bytes)
                .map_err(|e| format!("No se pudo guardar el icono: {e}"))?;
            icon_path.to_string_lossy().into_owned()
        }
        None => "application-x-executable".to_string(),
    };
    let name = desktop
        .as_ref()
        .and_then(|d| d.name.clone())
        .filter(|value| !clean_name(value).is_empty())
        .unwrap_or_else(|| stem.clone());
    let entry = render_desktop_entry(desktop.as_ref(), &name, &dest, &icon_field);
    fs::write(apps.join(format!("{id}.desktop")), entry)
        .map_err(|e| format!("No se pudo crear el lanzador: {e}"))?;
    if executable("update-desktop-database") {
        let _ = Command::new("update-desktop-database").arg(&apps).output();
    }
    Ok(format!(
        "Aplicación instalada en {}\nLanzador creado en el gestor de aplicaciones.",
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
    let output = run_capture(cmd)?;
    let mut lines = output.lines();
    let mut result = lines.by_ref().take(10_000).collect::<Vec<_>>().join("\n");
    if lines.next().is_some() {
        result.push_str("\nLa lista se ha limitado a 10 000 líneas.");
    }
    Ok(result)
}

fn run_script(path: &Path, on_line: &mut dyn FnMut(&str, bool)) -> Result<String, String> {
    let mut magic = [0; 4];
    let is_elf = fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut magic))
        .map(|_| magic == *b"\x7fELF")
        .unwrap_or(false);
    if !is_elf {
        let mut cmd = Command::new(if executable("bash") { "bash" } else { "sh" });
        cmd.arg(path);
        return run_streaming(cmd, on_line);
    }
    if fs::metadata(path)
        .map(|m| m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
    {
        return run_streaming(Command::new(path), on_line);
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
        run_streaming(Command::new(&copy), on_line)
    })();
    let _ = fs::remove_dir_all(&dir);
    result
}

pub fn install(path: &str, on_line: &mut dyn FnMut(&str, bool)) -> Result<String, String> {
    let (p, kind) = validate(path)?;
    if let Some(req) = requirement(kind) {
        return Err(req);
    }
    let s = p
        .to_str()
        .ok_or("La ruta contiene caracteres no compatibles.")?;
    match kind {
        Kind::Deb => {
            let mut cmd = privileged_env(
                "apt-get",
                &["install", "-y", "--", s],
                &[("DEBIAN_FRONTEND", "noninteractive")],
            );
            cmd.env("DEBIAN_FRONTEND", "noninteractive");
            run_streaming(cmd, on_line)
        }
        Kind::Rpm if executable("dnf") => {
            let mut cmd = privileged("dnf", &["install", "-y", "--", s]);
            cmd.env("LC_ALL", "C.UTF-8");
            run_streaming(cmd, on_line)
        }
        Kind::Rpm if executable("zypper") => run_streaming(
            privileged("zypper", &["--non-interactive", "install", "--", s]),
            on_line,
        ),
        Kind::Rpm => run_streaming(privileged("rpm", &["-Uvh", "--", s]), on_line),
        Kind::Flatpak => {
            let mut cmd = Command::new("flatpak");
            cmd.args([
                "install",
                "--user",
                "--assumeyes",
                "--noninteractive",
                "--bundle",
                s,
            ]);
            run_streaming(cmd, on_line)
        }
        Kind::FlatpakRef => {
            let mut cmd = Command::new("flatpak");
            cmd.args([
                "install",
                "--user",
                "--assumeyes",
                "--noninteractive",
                "--from",
                s,
            ]);
            run_streaming(cmd, on_line)
        }
        Kind::AppImage | Kind::Portable => {
            let output = install_portable(&p)?;
            on_line(&output, false);
            Ok(output)
        }
        Kind::Script => run_script(&p, on_line),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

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

    #[test]
    fn desktop_entry_keeps_package_metadata() {
        let desktop = parse_desktop(
            "[Desktop Entry]\nType=Application\nName=Yapfast\nName[es]=Yapfast\nComment=Chat\nCategories=Network;Chat;\nIcon=io.github.yapfast.Yapfast\nExec=yapfast --open-link %u\nMimeType=x-scheme-handler/yapfast;\nKeywords=Matrix;Discord;\nStartupWMClass=io.github.yapfast.Yapfast\nTerminal=false\n",
        );
        let entry = render_desktop_entry(
            Some(&desktop),
            "Yapfast",
            Path::new("/home/user/.local/opt/lukiinstaller/app/Yapfast.AppImage"),
            "/home/user/.local/opt/lukiinstaller/app/icon.svg",
        );
        assert!(entry.contains("Name=Yapfast\n"));
        assert!(entry.contains("Comment=Chat\n"));
        assert!(entry.contains("Categories=Network;Chat;\n"));
        assert!(entry.contains("MimeType=x-scheme-handler/yapfast;\n"));
        assert!(entry.contains("Keywords=Matrix;Discord;\n"));
        assert!(entry.contains("StartupWMClass=io.github.yapfast.Yapfast\n"));
        assert!(entry.contains(
            "Exec=\"/home/user/.local/opt/lukiinstaller/app/Yapfast.AppImage\" --open-link %u\n"
        ));
        assert!(entry.contains("Icon=/home/user/.local/opt/lukiinstaller/app/icon.svg\n"));
        assert!(entry.contains("X-LukiInstaller=true\n"));
    }

    #[test]
    fn reads_base64_images() {
        assert_eq!(base64(b"hello"), "aGVsbG8=");
        assert_eq!(base64(b"f"), "Zg==");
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
        assert_eq!(
            run_script(&script, &mut |_, _| {}).unwrap(),
            "installer test"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn streams_both_standard_streams() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "printf 'uno\\ndos\\n'; printf 'error\\n' >&2"]);
        let mut lines: Vec<(String, bool)> = Vec::new();
        run_streaming(cmd, &mut |line, is_err| {
            lines.push((line.to_string(), is_err));
        })
        .unwrap();
        assert!(lines.contains(&("uno".to_string(), false)));
        assert!(lines.contains(&("dos".to_string(), false)));
        assert!(lines.contains(&("error".to_string(), true)));
    }

    #[test]
    fn install_streams_script_output() {
        let dir = test_dir("install-stream");
        let script = dir.join("installer.sh");
        fs::write(&script, b"echo primera; echo segunda\n").unwrap();
        let mut seen: Vec<String> = Vec::new();
        let result = install(script.to_str().unwrap(), &mut |line, _| {
            seen.push(line.to_string());
        });
        assert!(result.is_ok());
        assert_eq!(seen, vec!["primera".to_string(), "segunda".to_string()]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reads_deb_metadata_logo_and_contents() {
        if !executable("dpkg-deb") {
            return;
        }
        let dir = test_dir("deb");
        let root = dir.join("root");
        fs::create_dir_all(root.join("DEBIAN")).unwrap();
        fs::create_dir_all(root.join("usr/share/luki-test")).unwrap();
        fs::create_dir_all(root.join("usr/share/applications")).unwrap();
        fs::create_dir_all(root.join("usr/share/icons/hicolor/128x128/apps")).unwrap();
        fs::write(root.join("DEBIAN/control"), "Package: luki-test\nVersion: 1.2.3\nArchitecture: all\nMaintainer: Test <test@example.org>\nDescription: Test package\n").unwrap();
        fs::write(root.join("usr/share/luki-test/example"), "test").unwrap();
        fs::write(
            root.join("usr/share/applications/luki-test.desktop"),
            "[Desktop Entry]\nType=Application\nName=Luki Test\nExec=luki-test\nIcon=luki-test\n",
        )
        .unwrap();
        fs::write(
            root.join("usr/share/icons/hicolor/128x128/apps/luki-test.png"),
            b"\x89PNG\r\n\x1a\nfake",
        )
        .unwrap();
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
            package
                .logo
                .as_deref()
                .is_some_and(|l| l.starts_with("data:image/png;base64,"))
        );
        assert!(
            contents(path)
                .unwrap()
                .contains("usr/share/luki-test/example")
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn extracts_appimage_desktop_and_symlinked_icon() {
        if !executable("mksquashfs") || !executable("unsquashfs") {
            return;
        }
        let dir = test_dir("appimage");
        let root = dir.join("root");
        fs::create_dir_all(root.join("usr/share/applications")).unwrap();
        fs::create_dir_all(root.join("usr/share/icons/hicolor/scalable/apps")).unwrap();
        fs::write(
            root.join("usr/share/applications/test-app.desktop"),
            "[Desktop Entry]\nType=Application\nName=Test App\nComment=A test application\nCategories=Utility;Development;\nIcon=test-icon\nExec=test-app %U\n",
        )
        .unwrap();
        fs::write(
            root.join("usr/share/icons/hicolor/scalable/apps/test-icon.svg"),
            "<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"1\" height=\"1\"/></svg>",
        )
        .unwrap();
        std::os::unix::fs::symlink(
            "usr/share/icons/hicolor/scalable/apps/test-icon.svg",
            root.join(".DirIcon"),
        )
        .unwrap();
        let squashfs = dir.join("image.squashfs");
        assert!(
            Command::new("mksquashfs")
                .arg(&root)
                .arg(&squashfs)
                .args(["-noappend", "-no-progress"])
                .output()
                .unwrap()
                .status
                .success()
        );
        let appimage = dir.join("Test.AppImage");
        let mut out = fs::File::create(&appimage).unwrap();
        out.write_all(b"FAKE-APPIMAGE-RUNTIME-HEADER").unwrap();
        out.write_all(&fs::read(&squashfs).unwrap()).unwrap();
        drop(out);
        let path = appimage.to_str().unwrap();
        let package = inspect(path).unwrap();
        assert_eq!(package.name, "Test App");
        assert_eq!(package.description.as_deref(), Some("A test application"));
        assert!(
            package
                .logo
                .as_deref()
                .is_some_and(|l| l.starts_with("data:image/svg+xml;base64,"))
        );

        let home = dir.join("home");
        let data = dir.join("data");
        install_portable_at(&appimage, &home, &data).unwrap();
        let launcher = fs::read_dir(data.join("applications"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().is_some_and(|ext| ext == "desktop"))
            .unwrap();
        let entry = fs::read_to_string(&launcher).unwrap();
        assert!(entry.contains("Name=Test App"));
        assert!(entry.contains("Categories=Utility;Development;"));
        assert!(entry.contains("Comment=A test application"));
        assert!(entry.contains("Exec=\""));
        assert!(entry.contains(" %U"));
        let icon_path = fs::read_dir(
            home.join(".local/opt/lukiinstaller")
                .read_dir()
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path(),
        )
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("icon.")
        })
        .unwrap();
        assert!(entry.contains(&format!("Icon={}\n", icon_path.display())));
        assert!(fs::read(&icon_path).unwrap().starts_with(b"<svg"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reads_flatpak_bundle_ref() {
        let dir = test_dir("flatpak-ref");
        let file = dir.join("bundle.flatpak");
        fs::write(&file, b"\0\0\0\0app/org.example.Demo/aarch64/stable\0rest").unwrap();
        assert_eq!(
            flatpak_bundle_ref(&file).as_deref(),
            Some("org.example.Demo/aarch64/stable")
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
