//! `nictalope demo-agent`: un agente de mentira para la bienvenida. En unos 30 segundos hace lo
//! que hace uno de verdad, por el mismo canal de hooks (`bridge`): empieza a trabajar, pide
//! permiso para un comando (la tarjeta pasa a «te necesita», llega el aviso y la mascota lo
//! cuenta) y termina. No toca ningún archivo: todo lo que muestra es simulado.
//!
//! nictalope lo reconoce como agente por su línea de comando (ver `sessions::agent_kind`), y al
//! reabrir no se retoma (`state::resume_command`).

use std::io::{BufRead, Write};
use std::thread::sleep;
use std::time::Duration;

use serde_json::{Value, json};

use crate::i18n::{t, tf};

/// El subcomando (y lo que lo distingue de nictalope en la lista de procesos).
pub const COMMAND: &str = "demo-agent";
/// El comando que «pide permiso» para ejecutar.
const TOOL_COMMAND: &str = "cargo test parse_duration";

const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const CYAN: &str = "\x1b[36m";
const RED: &str = "\x1b[31m";
const RESET: &str = "\x1b[0m";

pub fn cli() -> i32 {
    if let Ok(cfg) = crate::config::load(None) {
        crate::i18n::set(crate::i18n::resolve(&cfg.ui.language));
    }
    let cwd = std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    let prompt = t("demo.prompt");

    // El título de la pestaña y de la tarjeta.
    print!("\x1b]0;{}\x07", t("demo.title"));
    println!("{BOLD}{CYAN}✻ {}{RESET}", t("demo.title"));
    println!("{DIM}{}{RESET}", t("demo.sub"));
    println!();
    crate::bridge::notify_event("SessionStart", json!({ "cwd": cwd }));
    pause(0.8);
    println!("{CYAN}❯{RESET} {BOLD}{prompt}{RESET}");
    println!();
    crate::bridge::notify_event("UserPromptSubmit", json!({ "prompt": prompt, "cwd": cwd }));
    for step in ["demo.step1", "demo.step2", "demo.step3"] {
        spin(t(step), 1.6);
    }

    println!();
    println!("{YELLOW}⏸ {}{RESET}", tf("demo.ask", &[("cmd", TOOL_COMMAND)]));
    println!("{DIM}{}{RESET}", t("demo.ask_where"));
    let request = json!({
        "tool_name": "Bash",
        "tool_input": { "command": TOOL_COMMAND, "description": prompt },
        "cwd": cwd,
        "permission_suggestions": [],
    });
    // Si nadie contesta desde la barra lateral (bandeja apagada o nictalope no está), se pregunta acá.
    let allowed = match crate::bridge::ask_permission(request) {
        Some(answer) => allowed(&answer),
        None => ask_here(),
    };
    crate::bridge::notify_event("UserPromptSubmit", json!({ "prompt": prompt, "cwd": cwd }));
    println!();
    let summary = if allowed {
        println!("{CYAN}▶{RESET} {}", tf("demo.running", &[("cmd", TOOL_COMMAND)]));
        for line in ["running 3 tests", "test parses_minutes ... ok", "test parses_hours ... ok", "test rejects_garbage ... ok"] {
            pause(0.45);
            println!("  {DIM}{line}{RESET}");
        }
        pause(0.4);
        println!("{GREEN}✓ {}{RESET}", t("demo.passed"));
        t("demo.summary").to_string()
    } else {
        println!("{RED}✗ {}{RESET}", t("demo.denied"));
        t("demo.denied").to_string()
    };
    crate::bridge::notify_event("Stop", json!({ "last_assistant_message": summary, "cwd": cwd }));

    println!();
    println!("{BOLD}{}{RESET}", t("demo.end1"));
    println!("{}", t("demo.end2"));
    println!();
    print!("{DIM}{}{RESET}", t("demo.enter"));
    let _ = std::io::stdout().flush();
    let _ = std::io::stdin().lock().read_line(&mut String::new());
    0
}

/// ¿La respuesta de la barra lateral (formato de Claude Code) permite el comando?
fn allowed(answer: &str) -> bool {
    serde_json::from_str::<Value>(answer)
        .ok()
        .and_then(|v| v["hookSpecificOutput"]["decision"]["behavior"].as_str().map(|b| b == "allow"))
        .unwrap_or(false)
}

/// Sin barra lateral que conteste: se pregunta en la terminal (sí con s, y o Enter vacío no).
fn ask_here() -> bool {
    print!("{YELLOW}{}{RESET}", t("demo.ask_here"));
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    matches!(line.trim().to_lowercase().as_str(), "s" | "si" | "sí" | "y" | "yes" | "sim")
}

fn pause(secs: f64) {
    sleep(Duration::from_secs_f64(secs));
}

/// Una línea con spinner mientras «trabaja», que termina en ✓.
fn spin(text: &str, secs: f64) {
    const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    let mut out = std::io::stdout();
    let n = (secs / 0.08) as usize;
    for i in 0..n {
        let _ = write!(out, "\r\x1b[2K{CYAN}{}{RESET} {text}…", FRAMES[i % FRAMES.len()]);
        let _ = out.flush();
        pause(0.08);
    }
    let _ = writeln!(out, "\r\x1b[2K{GREEN}✓{RESET} {text}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_sidebar_decision() {
        assert!(allowed(&crate::bridge::allow()));
        assert!(!allowed(&crate::bridge::deny("no")));
        assert!(!allowed(""));
        assert!(!allowed("no es json"));
    }
}
