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

/// Valida un destino para [`open`]: solo esquemas seguros (`http://`, `https://`, `mailto:`,
/// `file://`) o rutas locales existentes, sin caracteres de control ni inyección de opciones (`-`).
fn sanitize_open_target(target: &str) -> Option<String> {
    let target = target.trim();
    if target.is_empty() || target.chars().any(char::is_control) {
        return None;
    }
    let lower = target.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("file://")
    {
        return Some(target.to_string());
    }
    if Path::new(target).exists() {
        if target.starts_with('-') {
            return Some(Path::new(".").join(target).to_string_lossy().into_owned());
        }
        return Some(target.to_string());
    }
    None
}

#[cfg(windows)]
fn open_windows(target: &str) {
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: *mut std::ffi::c_void,
            lp_operation: *const u16,
            lp_file: *const u16,
            lp_parameters: *const u16,
            lp_directory: *const u16,
            n_show_cmd: i32,
        ) -> isize;
    }
    const SW_SHOWNORMAL: i32 = 1;
    let op: Vec<u16> = "open\0".encode_utf16().collect();
    let file: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `op` y `file` son cadenas UTF-16 terminadas en NUL; los punteros nulos son válidos.
    unsafe {
        ShellExecuteW(std::ptr::null_mut(), op.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
    }
}

/// Abre una URL o un archivo con la app predeterminada.
pub fn open(target: &str) {
    let Some(safe) = sanitize_open_target(target) else {
        return;
    };
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(&safe).spawn();
    }
    #[cfg(windows)]
    {
        open_windows(&safe);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = Command::new("xdg-open").arg(&safe).spawn();
    }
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

/// Texto que sale de la app (aviso del sistema, push): sin caracteres de control y con los secretos
/// tapados. Lo que llega acá puede venir de un panel (título por OSC 2, comando por OSC 133, el
/// pedido de un agente), así que nunca se mete en un script: va como dato aparte.
pub fn outgoing(s: &str) -> String {
    crate::secrets_guard::redact(&s.chars().filter(|c| !c.is_control()).collect::<String>())
}

/// El texto del aviso flotante de `nictalope notify`: limpio como la notificación del sistema
/// (sin caracteres de control y con los secretos tapados).
pub fn notify_toast(title: &str, body: &str) -> String {
    if body.is_empty() { outgoing(title) } else { format!("{} — {}", outgoing(title), outgoing(body)) }
}

/// El script de AppleScript es fijo: el título y el cuerpo llegan como argumentos (`argv`).
const MAC_NOTIFY: [&str; 3] = ["on run argv", "display notification (item 2 of argv) with title (item 1 of argv)", "end run"];

/// El script de PowerShell es fijo: el título y el cuerpo llegan por variables de entorno.
const WINDOWS_NOTIFY: &str = "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null; \
     $t = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02); \
     $x = $t.GetElementsByTagName('text'); $x[0].AppendChild($t.CreateTextNode($env:NT_TITLE)) > $null; $x[1].AppendChild($t.CreateTextNode($env:NT_BODY)) > $null; \
     [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe').Show([Windows.UI.Notifications.ToastNotification]::new($t))";

/// El comando del aviso en cada sistema: programa, argumentos y variables de entorno.
fn notify_command(os: &str, title: &str, body: &str) -> (&'static str, Vec<String>, Vec<(&'static str, String)>) {
    let (title, body) = (outgoing(title), outgoing(body));
    match os {
        "macos" => {
            let mut args: Vec<String> = MAC_NOTIFY.iter().flat_map(|l| ["-e".to_string(), l.to_string()]).collect();
            // `--`: un título que empieza con `-e` es un argumento, no otra línea del script.
            args.extend(["--".to_string(), title, body]);
            ("osascript", args, Vec::new())
        }
        "windows" => {
            let args = ["-NoProfile", "-WindowStyle", "Hidden", "-Command", WINDOWS_NOTIFY].map(String::from).to_vec();
            ("powershell", args, vec![("NT_TITLE", title), ("NT_BODY", body)])
        }
        // `--`: un título que empieza con guion no es una opción.
        _ => ("notify-send", vec!["--app-name=nictalope".into(), "--".into(), title, body], Vec::new()),
    }
}

/// Notificación de escritorio.
pub fn notify(title: &str, body: &str) {
    let os = if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(windows) {
        "windows"
    } else {
        "linux"
    };
    let (program, args, envs) = notify_command(os, title, body);
    let _ = Command::new(program).args(args).envs(envs).spawn();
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

/// Los argumentos de `curl` para el push. El cuerpo no va acá: sale por la entrada estándar
/// (`--data-binary @-`), así un texto que empieza con `@` no hace que curl suba un archivo.
fn push_args(url: &str, title: &str) -> Vec<String> {
    let title = outgoing(title);
    ["-fsS", "-m", "8", "-H", &format!("Title: {title}"), "--data-binary", "@-", "--", url].map(String::from).to_vec()
}

/// Aviso al celular por HTTP (ntfy u otro servicio que acepte un POST con texto). Opt-in.
pub fn push(url: &str, title: &str, body: &str) {
    if url.is_empty() || !url.starts_with("https://") {
        return;
    }
    let (args, body) = (push_args(url, title), outgoing(body));
    std::thread::spawn(move || {
        use std::io::Write;
        use std::process::Stdio;
        let Ok(mut child) =
            Command::new(curl()).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
        else {
            return;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(body.as_bytes());
        }
        let _ = child.wait();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Textos que intentan salirse de las comillas de cada lenguaje.
    const EVIL: &[&str] = &[
        "x\" & (do shell script \"touch /tmp/pwn\") & \"",
        "x\\\" & (do shell script \"touch /tmp/pwn\") & \\\"",
        "x’); Start-Process calc; (‘",
        "x‘) ; iex 'calc' ; (’",
        "$(calc) `calc` ${env:PATH}",
        "-e do shell script \"id\"",
    ];

    #[test]
    fn mac_notification_passes_text_as_arguments() {
        for evil in EVIL {
            let (program, args, envs) = notify_command("macos", evil, evil);
            assert_eq!(program, "osascript");
            assert!(envs.is_empty());
            // El script es siempre el mismo; el texto queda en los dos últimos argumentos, tal cual.
            let script: Vec<&str> = args.iter().skip(1).step_by(2).take(3).map(String::as_str).collect();
            assert_eq!(script, MAC_NOTIFY);
            assert_eq!(&args[6..], ["--".to_string(), evil.to_string(), evil.to_string()]);
            assert_eq!(args.len(), 9);
        }
    }

    #[test]
    fn windows_notification_passes_text_by_environment() {
        for evil in EVIL {
            let (program, args, envs) = notify_command("windows", evil, "cuerpo");
            assert_eq!(program, "powershell");
            assert_eq!(args.last().map(String::as_str), Some(WINDOWS_NOTIFY));
            assert!(!args.iter().any(|a| a.contains("calc") || a.contains("pwn")), "{args:?}");
            assert_eq!(envs, vec![("NT_TITLE", evil.to_string()), ("NT_BODY", "cuerpo".to_string())]);
        }
        // El script lee las variables, no tiene texto propio entre comillas que se pueda cerrar.
        assert!(
            WINDOWS_NOTIFY.contains("CreateTextNode($env:NT_TITLE)") && WINDOWS_NOTIFY.contains("CreateTextNode($env:NT_BODY)")
        );
    }

    #[test]
    fn linux_notification_ends_the_options() {
        let (program, args, _) = notify_command("linux", "-u critical", "cuerpo");
        assert_eq!(program, "notify-send");
        assert_eq!(args, ["--app-name=nictalope", "--", "-u critical", "cuerpo"]);
    }

    #[test]
    fn outgoing_text_hides_secrets_and_control_chars() {
        let key = format!("sk-ant-api03-{}", "a".repeat(90));
        let (_, args, _) = notify_command("linux", "t\x1b]0;x\x07", &format!("export KEY={key}"));
        assert!(!args[3].contains(&key), "{}", args[3]);
        assert!(!args[2].chars().any(char::is_control));
        assert!(!push_args("https://ntfy.sh/x", &key).iter().any(|a| a.contains(&key)));
    }

    #[test]
    fn notify_toast_hides_secrets_and_control_chars() {
        let key = format!("sk-ant-api03-{}", "a".repeat(90));
        let both = notify_toast("t\x1b]0;x\x07", &format!("export KEY={key}"));
        assert!(!both.contains(&key), "{both}");
        assert!(!both.chars().any(char::is_control));
        assert!(both.starts_with("t]0;x — "), "{both}");
        let only = notify_toast(&key, "");
        assert!(!only.contains(&key) && !only.contains(" — "), "{only}");
    }

    #[test]
    fn push_body_goes_by_stdin() {
        let args = push_args("https://ntfy.sh/tema", "nictalope\r\nX-Evil: 1");
        assert_eq!(args[4], "Title: nictalopeX-Evil: 1");
        // Un cuerpo `@/etc/passwd` nunca es un argumento: curl lee el cuerpo de la entrada estándar.
        assert_eq!(&args[5..], ["--data-binary", "@-", "--", "https://ntfy.sh/tema"]);
        assert!(!args.iter().any(|a| a == "-d"));
    }

    #[test]
    fn sanitize_open_target_blocks_flags_and_unsafe_schemes() {
        for ok in [
            "https://example.com/a?b=1",
            "http://127.0.0.1:3000",
            "HTTPS://EXAMPLE.COM",
            "mailto:test@example.com",
            "file:///tmp/demo.html",
        ] {
            assert_eq!(sanitize_open_target(ok).as_deref(), Some(ok), "{ok}");
        }
        for bad in [
            "",
            "   ",
            "-a Calculator",
            "--help",
            "-n",
            "javascript:alert(1)",
            "ms-msdt:/id",
            "smb://evil/share",
            "https://example.com\nwhoami",
            "https://example.com\0bad",
            "/ruta/que/no/existe/jamas",
        ] {
            assert!(sanitize_open_target(bad).is_none(), "no debería aceptar {bad:?}");
        }
        // Una ruta local existente se acepta.
        let tmp = std::env::temp_dir().join(format!("nictalope-open-{}.txt", uuid::Uuid::new_v4().simple()));
        std::fs::write(&tmp, "ok").unwrap();
        let s = tmp.to_string_lossy().into_owned();
        assert_eq!(sanitize_open_target(&s).as_deref(), Some(s.as_str()));
        let _ = std::fs::remove_file(&tmp);
    }

    /// El mecanismo de verdad: `osascript` devuelve el argumento tal cual, sin interpretarlo.
    #[cfg(target_os = "macos")]
    #[test]
    fn osascript_keeps_arguments_as_data() {
        for evil in EVIL {
            let out = Command::new("osascript")
                .args(["-e", "on run argv", "-e", "return item 1 of argv", "-e", "end run", "--", evil])
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim_end_matches('\n'), *evil);
        }
    }
}
