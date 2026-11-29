//! Todo lo que cambia entre macOS, Linux y Windows, en un solo lugar.

use std::path::Path;
use std::process::Command;

pub const IS_MAC: bool = cfg!(target_os = "macos");

/// Fuentes monoespaciadas del sistema, en orden de preferencia.
pub fn mono_fonts() -> &'static [&'static str] {
    if cfg!(target_os = "macos") {
        &["/System/Library/Fonts/SFNSMono.ttf", "/System/Library/Fonts/Menlo.ttc"]
    } else if cfg!(windows) {
        &["C:\\Windows\\Fonts\\CascadiaMono.ttf", "C:\\Windows\\Fonts\\CascadiaCode.ttf", "C:\\Windows\\Fonts\\consola.ttf"]
    } else {
        &[
            "/usr/share/fonts/truetype/jetbrains-mono/JetBrainsMono-Regular.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
            "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
            "/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono.ttf",
            "/usr/share/fonts/truetype/ubuntu/UbuntuMono-R.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
        ]
    }
}

/// Fuentes de respaldo para los símbolos que usan los agentes (⏺ ✻ ⎿ ◐ ...).
pub fn symbol_fonts() -> &'static [&'static str] {
    if cfg!(target_os = "macos") {
        &["/System/Library/Fonts/Apple Symbols.ttf", "/System/Library/Fonts/Supplemental/Arial Unicode.ttf"]
    } else if cfg!(windows) {
        &["C:\\Windows\\Fonts\\seguisym.ttf", "C:\\Windows\\Fonts\\segoeui.ttf"]
    } else {
        &[
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/noto/NotoSansSymbols2-Regular.ttf",
            "/usr/share/fonts/noto/NotoSansSymbols2-Regular.ttf",
        ]
    }
}

/// Abre una URL o un archivo con la app predeterminada.
pub fn open(target: &str) {
    let _ = if cfg!(target_os = "macos") {
        Command::new("open").arg(target).spawn()
    } else if cfg!(windows) {
        Command::new("cmd").args(["/C", "start", "", target]).spawn()
    } else {
        Command::new("xdg-open").arg(target).spawn()
    };
}

/// Abre `archivo:línea:columna`: con el comando de `[terminal] editor` si hay uno, si no con
/// VS Code, Cursor o Zed (que saben saltar a la línea), y si no con la app del sistema.
pub fn open_at(path: &Path, line: Option<u32>, col: Option<u32>, editor: Option<&str>) {
    let file = path.to_string_lossy().to_string();
    let (l, c) = (line.unwrap_or(1).to_string(), col.unwrap_or(1).to_string());
    if let Some(tpl) = editor.map(str::trim).filter(|e| !e.is_empty()) {
        let mut parts = tpl.split_whitespace().map(|p| p.replace("{file}", &file).replace("{line}", &l).replace("{col}", &c));
        if let Some(prog) = parts.next() {
            let prog = which(&prog).map(|p| p.to_string_lossy().to_string()).unwrap_or(prog);
            let _ = Command::new(prog).args(parts).spawn();
            return;
        }
    }
    if line.is_some() && path.is_file() {
        for (bin, goto) in [("code", true), ("cursor", true), ("zed", false)] {
            if let Some(exe) = editor_cli(bin) {
                let target = format!("{file}:{l}:{c}");
                let mut cmd = Command::new(exe);
                if goto {
                    cmd.arg("-g");
                }
                let _ = cmd.arg(target).spawn();
                return;
            }
        }
    }
    open(&file);
}

/// El comando de un editor aunque no esté en el PATH: VS Code y Cursor no instalan `code` / `cursor`
/// solos, pero lo traen dentro de la app.
fn editor_cli(bin: &str) -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    if let Some(p) = which(bin) {
        return Some(p);
    }
    let home = dirs::home_dir().unwrap_or_default();
    let inside: &[&str] = match bin {
        "code" if cfg!(target_os = "macos") => &["Visual Studio Code.app/Contents/Resources/app/bin/code"],
        "cursor" if cfg!(target_os = "macos") => &["Cursor.app/Contents/Resources/app/bin/cursor"],
        "zed" if cfg!(target_os = "macos") => &["Zed.app/Contents/MacOS/cli"],
        "code" if cfg!(windows) => &["Microsoft VS Code/bin/code.cmd"],
        "cursor" if cfg!(windows) => &["cursor/resources/app/bin/cursor.cmd"],
        _ => &[],
    };
    let roots: Vec<PathBuf> = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Programs")).into_iter().collect()
    } else {
        vec![PathBuf::from("/Applications"), home.join("Applications")]
    };
    roots.iter().flat_map(|r| inside.iter().map(move |i| r.join(i))).find(|p| p.is_file())
}

/// Abre un archivo de texto en el editor del sistema.
pub fn open_text(path: &Path) {
    let _ = if cfg!(target_os = "macos") {
        Command::new("open").arg("-t").arg(path).spawn()
    } else if cfg!(windows) {
        Command::new("notepad").arg(path).spawn()
    } else {
        Command::new("xdg-open").arg(path).spawn()
    };
}

/// Notificación de escritorio.
pub fn notify(title: &str, body: &str) {
    let clean = |s: &str| s.chars().filter(|c| !c.is_control()).collect::<String>().replace(['"', '\''], "’");
    let (title, body) = (clean(title), clean(body));
    let _ = if cfg!(target_os = "macos") {
        Command::new("osascript").arg("-e").arg(format!("display notification \"{body}\" with title \"{title}\"")).spawn()
    } else if cfg!(windows) {
        let script = format!(
            "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null; \
             $t = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02); \
             $x = $t.GetElementsByTagName('text'); $x[0].AppendChild($t.CreateTextNode('{title}')) > $null; $x[1].AppendChild($t.CreateTextNode('{body}')) > $null; \
             [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}}\\WindowsPowerShell\\v1.0\\powershell.exe').Show([Windows.UI.Notifications.ToastNotification]::new($t))"
        );
        Command::new("powershell").args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script]).spawn()
    } else {
        Command::new("notify-send").args(["--app-name=nictalope", &title, &body]).spawn()
    };
}

/// Lee texto del portapapeles (para Ctrl+Shift+V en Linux y Windows; en macOS llega como evento).
pub fn clipboard_text() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok()
}

/// Comando para actualizar una instalación hecha desde el código.
pub fn update_command(repo_dir: &str) -> String {
    if cfg!(windows) {
        format!("cd \"{repo_dir}\"; git pull; .\\scripts\\install.ps1")
    } else {
        format!("cd \"{repo_dir}\" && git pull && ./scripts/install.sh")
    }
}

/// `curl` viene con macOS, Linux y Windows 10+.
pub fn curl() -> &'static str {
    if cfg!(windows) {
        "curl.exe"
    } else if Path::new("/usr/bin/curl").exists() {
        "/usr/bin/curl"
    } else {
        "curl"
    }
}

/// Dónde puede estar `gh` (desde el Dock/menú de apps no siempre está el PATH del shell).
pub fn gh_candidates() -> &'static [&'static str] {
    if cfg!(windows) {
        &["gh.exe", "C:\\Program Files\\GitHub CLI\\gh.exe"]
    } else {
        &["/opt/homebrew/bin/gh", "/usr/local/bin/gh", "/usr/bin/gh", "/home/linuxbrew/.linuxbrew/bin/gh", "gh"]
    }
}

/// `node` para integraciones como cauce. Desde el Dock o el menú de apps no siempre está el PATH
/// del shell, así que también se buscan nvm, Volta, fnm y Homebrew.
pub fn node() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    let exe = if cfg!(windows) { "node.exe" } else { "node" };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let p = dir.join(exe);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    let home = dirs::home_dir()?;
    let mut found: Vec<PathBuf> =
        ["/opt/homebrew/bin/node", "/usr/local/bin/node", "/usr/bin/node", "C:\\Program Files\\nodejs\\node.exe"]
            .iter()
            .map(PathBuf::from)
            .chain([home.join(".volta/bin").join(exe)])
            .filter(|p| p.is_file())
            .collect();
    // nvm: la versión más nueva instalada.
    if let Ok(rd) = std::fs::read_dir(home.join(".nvm/versions/node")) {
        let mut versions: Vec<PathBuf> =
            rd.filter_map(|e| e.ok()).map(|e| e.path().join("bin").join(exe)).filter(|p| p.is_file()).collect();
        versions.sort();
        found.extend(versions.pop());
    }
    found.into_iter().next()
}

/// Busca un ejecutable (p. ej. `claude`) en el PATH y en las carpetas habituales de nvm, Volta,
/// Homebrew y `~/.local/bin`, porque desde el Dock o el menú de apps no siempre está el PATH del shell.
pub fn which(name: &str) -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    let cmd = if cfg!(windows) { format!("{name}.cmd") } else { String::new() };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for candidate in [&exe, &cmd] {
                let p = dir.join(candidate);
                if !candidate.is_empty() && p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    let home = dirs::home_dir()?;
    let mut found: Vec<PathBuf> = [
        home.join(".local/bin").join(&exe),
        home.join(".volta/bin").join(&exe),
        PathBuf::from("/opt/homebrew/bin").join(&exe),
        PathBuf::from("/usr/local/bin").join(&exe),
    ]
    .into_iter()
    .filter(|p| p.is_file())
    .collect();
    if let Ok(rd) = std::fs::read_dir(home.join(".nvm/versions/node")) {
        let mut v: Vec<PathBuf> =
            rd.filter_map(|e| e.ok()).map(|e| e.path().join("bin").join(&exe)).filter(|p| p.is_file()).collect();
        v.sort();
        found.extend(v.pop());
    }
    found.into_iter().next()
}

/// Aviso al celular por HTTP (ntfy u otro servicio que acepte un POST con texto). Opt-in.
pub fn push(url: &str, title: &str, body: &str) {
    if url.is_empty() || !url.starts_with("https://") {
        return;
    }
    let (url, title, body) = (url.to_string(), title.to_string(), body.to_string());
    std::thread::spawn(move || {
        let _ = Command::new(curl())
            .args(["-fsS", "-m", "8", "-H"])
            .arg(format!("Title: {title}"))
            .arg("-d")
            .arg(body)
            .arg(url)
            .output();
    });
}
