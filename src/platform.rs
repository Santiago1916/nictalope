//! Platform-specific differences across macOS, Linux, and Windows in one place.

use std::path::Path;
use std::process::Command;

pub const IS_MAC: bool = cfg!(target_os = "macos");

/// Launches a process nobody waits on (opening a link, the editor, a notification) and reaps it on a
/// short-lived thread. A `Child` dropped without `wait` stays as a zombie until the app exits, and an
/// agent that notifies on every turn would pile up thousands of them over a long session.
fn spawn_reaped(cmd: &mut Command) -> Option<u32> {
    let mut child = cmd.spawn().ok()?;
    let pid = child.id();
    let _ = std::thread::Builder::new().name("nictalope-reap".into()).spawn(move || {
        let _ = child.wait();
    });
    Some(pid)
}

/// System monospace fonts, in order of preference.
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

/// Fallback fonts for symbols used by agents (⏺ ✻ ⎿ ◐ ...).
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

/// Validates a target for [`open`]: only safe schemes (`http://`, `https://`, `mailto:`,
/// `file://`) or existing local paths, with no control characters or flag injection (`-`).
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
    // SAFETY: `op` and `file` are NUL-terminated UTF-16 strings; null pointers are valid.
    unsafe {
        ShellExecuteW(std::ptr::null_mut(), op.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
    }
}

/// Opens a URL or file with the default application.
pub fn open(target: &str) {
    let Some(safe) = sanitize_open_target(target) else {
        return;
    };
    #[cfg(target_os = "macos")]
    {
        spawn_reaped(Command::new("open").arg(&safe));
    }
    #[cfg(windows)]
    {
        open_windows(&safe);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        spawn_reaped(Command::new("xdg-open").arg(&safe));
    }
}

/// Opens `file:line:column`: uses `[terminal] editor` if configured, otherwise VS Code, Cursor, or
/// Zed (which support jumping to a line), and falls back to the system default app.
pub fn open_at(path: &Path, line: Option<u32>, col: Option<u32>, editor: Option<&str>) {
    let file = path.to_string_lossy().to_string();
    let (l, c) = (line.unwrap_or(1).to_string(), col.unwrap_or(1).to_string());
    if let Some(tpl) = editor.map(str::trim).filter(|e| !e.is_empty()) {
        let mut parts = tpl.split_whitespace().map(|p| p.replace("{file}", &file).replace("{line}", &l).replace("{col}", &c));
        if let Some(prog) = parts.next() {
            let prog = which(&prog).map(|p| p.to_string_lossy().to_string()).unwrap_or(prog);
            spawn_reaped(Command::new(prog).args(parts));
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
                spawn_reaped(cmd.arg(target));
                return;
            }
        }
    }
    open(&file);
}

/// Resolves an editor CLI even when it is not on PATH: VS Code and Cursor do not install `code` /
/// `cursor` automatically, but bundle them inside the app.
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

/// Opens a text file in the system editor.
pub fn open_text(path: &Path) {
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        c.arg("-t");
        c
    } else if cfg!(windows) {
        Command::new("notepad")
    } else {
        Command::new("xdg-open")
    };
    spawn_reaped(cmd.arg(path));
}

/// Sanitizes outbound text (desktop notification, push): strips control characters and redacts
/// secrets. Inputs may come from a pane (OSC 2 title, OSC 133 command, agent request), so they are
/// never interpolated into a script—always passed separately as data.
pub fn outgoing(s: &str) -> String {
    crate::secrets_guard::redact(&s.chars().filter(|c| !c.is_control()).collect::<String>())
}

/// Formats the toast text for `nictalope notify`: sanitized like a desktop notification (no control
/// characters, secrets redacted).
pub fn notify_toast(title: &str, body: &str) -> String {
    if body.is_empty() { outgoing(title) } else { format!("{} — {}", outgoing(title), outgoing(body)) }
}

/// Fixed AppleScript: title and body are passed as arguments (`argv`).
const MAC_NOTIFY: [&str; 3] = ["on run argv", "display notification (item 2 of argv) with title (item 1 of argv)", "end run"];

/// Fixed PowerShell script: title and body are passed via environment variables.
const WINDOWS_NOTIFY: &str = "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null; \
     $t = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02); \
     $x = $t.GetElementsByTagName('text'); $x[0].AppendChild($t.CreateTextNode($env:NT_TITLE)) > $null; $x[1].AppendChild($t.CreateTextNode($env:NT_BODY)) > $null; \
     [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe').Show([Windows.UI.Notifications.ToastNotification]::new($t))";

/// Notification command for each OS: program, arguments, and environment variables.
fn notify_command(os: &str, title: &str, body: &str) -> (&'static str, Vec<String>, Vec<(&'static str, String)>) {
    let (title, body) = (outgoing(title), outgoing(body));
    match os {
        "macos" => {
            let mut args: Vec<String> = MAC_NOTIFY.iter().flat_map(|l| ["-e".to_string(), l.to_string()]).collect();
            // `--`: ensures a title starting with `-e` is treated as an argument, not another script line.
            args.extend(["--".to_string(), title, body]);
            ("osascript", args, Vec::new())
        }
        "windows" => {
            let args = ["-NoProfile", "-WindowStyle", "Hidden", "-Command", WINDOWS_NOTIFY].map(String::from).to_vec();
            ("powershell", args, vec![("NT_TITLE", title), ("NT_BODY", body)])
        }
        // `--`: ensures a title starting with a dash is not treated as a flag.
        _ => ("notify-send", vec!["--app-name=nictalope".into(), "--".into(), title, body], Vec::new()),
    }
}

/// Sends a desktop notification of `kind`, about `pane` if it came from one. On macOS, inside
/// `nictalope.app`, it carries nictalope's icon and a thumbnail with the notifications' pet on the kind's
/// color, and clicking it takes you to that pane (see native_notify.rs and notice.rs); otherwise it goes
/// through the system's command line tool.
pub fn notify(kind: crate::notice::Kind, pane: Option<crate::layout::PaneId>, title: &str, body: &str) {
    if !crate::native_notify::send(&outgoing(title), &outgoing(body), pane, crate::notice::badge_png(kind)) {
        notify_script(title, body);
    }
}

/// Sends a desktop notification through the system's command line tool (`osascript`, PowerShell or
/// `notify-send`).
pub fn notify_script(title: &str, body: &str) {
    let os = if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(windows) {
        "windows"
    } else {
        "linux"
    };
    let (program, args, envs) = notify_command(os, title, body);
    spawn_reaped(Command::new(program).args(args).envs(envs));
}

/// Reads text from the clipboard (for Ctrl+Shift+V on Linux and Windows; macOS delivers it as an event).
pub fn clipboard_text() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok()
}

/// Command to update an installation built from source.
pub fn update_command(repo_dir: &str) -> String {
    if cfg!(windows) {
        format!("cd \"{repo_dir}\"; git pull; .\\scripts\\install.ps1")
    } else {
        format!("cd \"{repo_dir}\" && git pull && ./scripts/install.sh")
    }
}

/// `curl` ships with macOS, Linux, and Windows 10+.
pub fn curl() -> &'static str {
    if cfg!(windows) {
        "curl.exe"
    } else if Path::new("/usr/bin/curl").exists() {
        "/usr/bin/curl"
    } else {
        "curl"
    }
}

/// Candidate paths for `gh` (launching from the Dock/app menu may lack the shell's PATH).
pub fn gh_candidates() -> &'static [&'static str] {
    if cfg!(windows) {
        &["gh.exe", "C:\\Program Files\\GitHub CLI\\gh.exe"]
    } else {
        &["/opt/homebrew/bin/gh", "/usr/local/bin/gh", "/usr/bin/gh", "/home/linuxbrew/.linuxbrew/bin/gh", "gh"]
    }
}

/// Resolves `node` for integrations like cauce. Launching from the Dock or app menu may lack the
/// shell's PATH, so nvm, Volta, fnm, and Homebrew locations are also checked.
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
    // nvm: newest installed version.
    if let Ok(rd) = std::fs::read_dir(home.join(".nvm/versions/node")) {
        let mut versions: Vec<PathBuf> =
            rd.filter_map(|e| e.ok()).map(|e| e.path().join("bin").join(exe)).filter(|p| p.is_file()).collect();
        versions.sort();
        found.extend(versions.pop());
    }
    found.into_iter().next()
}

/// Looks up an executable (e.g. `claude`) on PATH and in common nvm, Volta, Homebrew, and
/// `~/.local/bin` directories, since launching from the Dock or app menu may lack the shell's PATH.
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

/// `curl` arguments for push notifications. The body is not passed here: it goes via stdin
/// (`--data-binary @-`), so a body starting with `@` never makes curl upload a file.
fn push_args(url: &str, title: &str, click: Option<&str>) -> Vec<String> {
    let title = outgoing(title);
    let mut args: Vec<String> = ["-fsS", "-m", "8", "-H", &format!("Title: {title}")].map(String::from).to_vec();
    // ntfy opens this when the notification is tapped: the remote page, never with its token.
    if let Some(c) = click.map(outgoing).filter(|c| c.starts_with("http://") || c.starts_with("https://")) {
        args.extend(["-H".to_string(), format!("Click: {c}")]);
    }
    args.extend(["--data-binary", "@-", "--", url].map(String::from));
    args
}

/// Sends a mobile push notification over HTTP (ntfy or any service accepting a plain-text POST). Opt-in.
/// `click` is a link the phone opens when the notification is tapped (ntfy's `Click`).
pub fn push_click(url: &str, title: &str, body: &str, click: Option<&str>) {
    if url.is_empty() || !url.starts_with("https://") {
        return;
    }
    let (args, body) = (push_args(url, title, click), outgoing(body));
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

    /// Payloads attempting to break out of quotes in each scripting language.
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
            // The script is always identical; the text stays verbatim in the last two arguments.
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
        // The script reads env vars and embeds no quoted user text that could be escaped.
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
        assert!(!push_args("https://ntfy.sh/x", &key, None).iter().any(|a| a.contains(&key)));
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
        let args = push_args("https://ntfy.sh/tema", "nictalope\r\nX-Evil: 1", None);
        assert_eq!(args[4], "Title: nictalopeX-Evil: 1");
        // A `@/etc/passwd` body is never passed as an argument: curl reads the body from stdin.
        assert_eq!(&args[5..], ["--data-binary", "@-", "--", "https://ntfy.sh/tema"]);
        let with = push_args("https://ntfy.sh/tema", "t", Some("http://100.64.0.1:7681/\r\nX-Evil: 1"));
        assert!(with.iter().any(|a| a.starts_with("Click: http://100.64.0.1:7681/") && !a.contains('\n')));
        assert!(!push_args("https://ntfy.sh/tema", "t", Some("javascript:alert(1)")).iter().any(|a| a.starts_with("Click")));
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
        // An existing local path is accepted.
        let tmp = std::env::temp_dir().join(format!("nictalope-open-{}.txt", uuid::Uuid::new_v4().simple()));
        std::fs::write(&tmp, "ok").unwrap();
        let s = tmp.to_string_lossy().into_owned();
        assert_eq!(sanitize_open_target(&s).as_deref(), Some(s.as_str()));
        let _ = std::fs::remove_file(&tmp);
    }

    /// A zombie still answers `kill(pid, 0)`; once reaped the pid stops existing.
    #[cfg(unix)]
    #[test]
    fn detached_processes_are_reaped() {
        let pid = spawn_reaped(&mut Command::new("true")).expect("spawn true");
        let gone = (0..300).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            // SAFETY: signal 0 only checks that the pid exists; nothing is sent.
            unsafe { libc::kill(pid as libc::pid_t, 0) != 0 }
        });
        assert!(gone, "el proceso {pid} quedó como zombi");
    }

    /// End-to-end check: `osascript` returns the argument verbatim without evaluating it.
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
