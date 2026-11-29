//! Integración de shell: zsh y bash mandan las marcas OSC 133 (ver shell_marks.rs) sin que el
//! usuario configure nada y sin tocar su `~/.zshrc` ni su `~/.bashrc`.
//!
//! - **zsh**: el panel arranca con `ZDOTDIR` apuntando a una carpeta propia cuyo `.zshenv`
//!   devuelve `ZDOTDIR` a lo que era, carga el `.zshenv` del usuario y, si el shell es
//!   interactivo, `nictalope.zsh`. Ese script engancha `precmd`/`preexec` recién en el primer
//!   prompt, al final de la lista, para correr después de los temas (p10k, starship...).
//! - **bash**: `PROMPT_COMMAND` (fin del comando y prompt) y `PS0` (empieza la salida, bash 4.4+)
//!   por variables de entorno. Si el `.bashrc` del usuario pisa `PROMPT_COMMAND`, no hay marcas.
//!
//! Se apaga con `[shell] integration = false`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// `[shell]` en config.toml.
#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct ShellConfig {
    /// Inyectar las marcas de prompt en zsh y bash (saltar entre prompts, copiar la salida).
    pub integration: bool,
    /// Avisar al terminar un comando que tardó al menos esto (segundos; 0 = nunca).
    pub notify_after_secs: u64,
}

impl Default for ShellConfig {
    fn default() -> Self {
        Self { integration: true, notify_after_secs: 15 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Zsh,
    Bash,
}

fn kind(shell: &str) -> Option<Kind> {
    let name = shell.rsplit(['/', '\\']).next().unwrap_or(shell);
    match name {
        "zsh" => Some(Kind::Zsh),
        "bash" => Some(Kind::Bash),
        _ => None,
    }
}

/// Carpeta con los archivos de la integración de zsh.
pub fn dir() -> PathBuf {
    crate::config::data_dir().join("shell-integration")
}

const ZSHENV: &str = r#"# nictalope: integración de shell (se regenera sola; no la edites).
# Devuelve ZDOTDIR a lo que era y carga tu .zshenv como siempre.
if [[ -n "${NICTALOPE_ZSH_ZDOTDIR+x}" ]]; then
  ZDOTDIR="$NICTALOPE_ZSH_ZDOTDIR"
else
  builtin unset ZDOTDIR
fi
typeset -g _nictalope_here="${${(%):-%x}:A:h}"
[[ -f "${ZDOTDIR:-$HOME}/.zshenv" ]] && builtin source "${ZDOTDIR:-$HOME}/.zshenv"
if [[ -o interactive && -f "$_nictalope_here/nictalope.zsh" ]]; then
  builtin source "$_nictalope_here/nictalope.zsh"
fi
builtin unset _nictalope_here
"#;

const ZSH_HOOKS: &str = r#"# nictalope: marcas de prompt (OSC 133) para saltar entre comandos, copiar su salida y avisar
# cuando termina uno largo. Se apaga con `[shell] integration = false` en la config de nictalope.
[[ -n "${_nictalope_hooks-}" ]] && builtin return
typeset -g _nictalope_hooks=1
typeset -gi _nictalope_ran=0

_nictalope_precmd() {
  builtin local ret=$?
  if (( _nictalope_ran )); then
    builtin printf '\e]133;D;%s\a' "$ret"
    _nictalope_ran=0
  fi
  # La marca va dentro del prompt (después del PROMPT_SP de zsh); si el tema lo rehízo, se repone.
  [[ "$PS1" == *$'\e]133;A'* ]] || PS1=$'%{\e]133;A\a%}'"$PS1"
}

_nictalope_preexec() {
  _nictalope_ran=1
  builtin local cmd="${1//[[:cntrl:]]/ }"
  builtin printf '\e]133;C;cmdline=%s\a' "${cmd[1,200]}"
}

# Recién en el primer prompt (ya cargó tu .zshrc) y al final: así corre después de tu tema.
_nictalope_install() {
  precmd_functions=(${precmd_functions:#_nictalope_install})
  precmd_functions+=(_nictalope_precmd)
  preexec_functions+=(_nictalope_preexec)
  _nictalope_precmd
}
typeset -ga precmd_functions preexec_functions
precmd_functions+=(_nictalope_install)
"#;

/// `PROMPT_COMMAND` para bash: el código del comando anterior, el comienzo del prompt y, al
/// final del prompt, la marca B (si el `.bashrc` rehízo `PS1`, se repone). Termina devolviendo el
/// código del comando (`(exit …)`): el `PROMPT_COMMAND` que ya tenías, que va después, lo sigue viendo en `$?`.
const BASH_PROMPT_COMMAND: &str = r#"__nictalope_s=$?; builtin printf '\033]133;D;%s\007\033]133;A\007' "$__nictalope_s"; [[ $PS1 == *133\;B* ]] || PS1="$PS1"'\[\033]133;B\007\]'; (exit "$__nictalope_s")"#;

/// Escribe los archivos si cambiaron (cada versión de nictalope trae los suyos).
fn write_files(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    for (name, body) in [(".zshenv", ZSHENV), ("nictalope.zsh", ZSH_HOOKS)] {
        let path = dir.join(name);
        if std::fs::read_to_string(&path).ok().as_deref() != Some(body) {
            std::fs::write(&path, body)?;
        }
    }
    Ok(())
}

/// `'texto'` para sh, con las comillas simples escapadas.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Prepara el entorno (y los argumentos) del shell de un panel para que mande las marcas.
/// `args` son los de `pane::shell_args`: con un comando, el shell que queda después es un
/// `exec <shell> -l` que tiene que volver a entrar por nuestra carpeta.
pub fn apply(cfg: &ShellConfig, shell: &str, env: &mut HashMap<String, String>, args: &mut [String]) {
    if !cfg.integration || cfg!(windows) {
        return;
    }
    match kind(shell) {
        Some(Kind::Zsh) => {
            let dir = dir();
            if write_files(&dir).is_err() {
                return;
            }
            // El ZDOTDIR original: el del perfil del panel (su `env`) o el de nictalope.
            let orig = env.get("ZDOTDIR").cloned().or_else(|| std::env::var("ZDOTDIR").ok());
            zsh_env(&dir, orig, env);
            let tail = format!("exec {shell} -l");
            if let Some(last) = args.last_mut()
                && let Some(head) = last.strip_suffix(&tail)
            {
                *last = format!("{head}exec env ZDOTDIR={} {shell} -l", sh_quote(&dir.to_string_lossy()));
            }
        }
        Some(Kind::Bash) => {
            let prev = std::env::var("PROMPT_COMMAND").ok().filter(|p| !p.trim().is_empty());
            let pc = match prev {
                Some(p) => format!("{BASH_PROMPT_COMMAND}; {p}"),
                None => BASH_PROMPT_COMMAND.to_string(),
            };
            env.insert("PROMPT_COMMAND".into(), pc);
            env.insert("PS0".into(), r"\e]133;C\a".into());
        }
        None => {}
    }
}

fn zsh_env(dir: &Path, current: Option<String>, env: &mut HashMap<String, String>) {
    // Si nictalope ya venía de un panel suyo, el ZDOTDIR heredado es el nuestro: no es el original.
    if let Some(orig) = current.filter(|z| Path::new(z) != dir) {
        env.insert("NICTALOPE_ZSH_ZDOTDIR".into(), orig);
    }
    env.insert("ZDOTDIR".into(), dir.to_string_lossy().into_owned());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zsh_gets_our_zdotdir_and_remembers_the_original() {
        let dir = Path::new("/tmp/nict");
        let mut env = HashMap::new();
        zsh_env(dir, Some("/home/u/.config/zsh".into()), &mut env);
        assert_eq!(env["ZDOTDIR"], dir.to_string_lossy());
        assert_eq!(env["NICTALOPE_ZSH_ZDOTDIR"], "/home/u/.config/zsh");
        let mut env = HashMap::new();
        zsh_env(dir, Some(dir.to_string_lossy().into_owned()), &mut env);
        assert!(!env.contains_key("NICTALOPE_ZSH_ZDOTDIR"));
    }

    #[test]
    fn shells_detected_by_name() {
        assert_eq!(kind("/bin/zsh"), Some(Kind::Zsh));
        assert_eq!(kind("/opt/homebrew/bin/bash"), Some(Kind::Bash));
        assert_eq!(kind("/usr/bin/fish"), None);
        assert_eq!(kind("powershell.exe"), None);
    }

    #[test]
    fn opt_out_leaves_everything_alone() {
        let cfg = ShellConfig { integration: false, ..Default::default() };
        let mut env = HashMap::new();
        let mut args = vec!["-l".to_string()];
        apply(&cfg, "/bin/zsh", &mut env, &mut args);
        assert!(env.is_empty() && args == ["-l"]);
    }

    #[test]
    fn quoting_for_sh() {
        assert_eq!(sh_quote("/Users/a/Library/Application Support/x"), "'/Users/a/Library/Application Support/x'");
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
    }

    #[test]
    fn scripts_are_written_once() {
        let dir = std::env::temp_dir().join(format!("nictalope-shell-{}", std::process::id()));
        write_files(&dir).unwrap();
        let zshenv = std::fs::read_to_string(dir.join(".zshenv")).unwrap();
        assert!(zshenv.contains("NICTALOPE_ZSH_ZDOTDIR"));
        assert!(std::fs::read_to_string(dir.join("nictalope.zsh")).unwrap().contains("133;C"));
        write_files(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// El `PROMPT_COMMAND` que ya tenías ve en `$?` el código del comando, no el de nuestras marcas.
    #[cfg(unix)]
    #[test]
    fn bash_keeps_the_exit_code_for_your_prompt_command() {
        if !Path::new("/bin/bash").exists() {
            return;
        }
        let script = format!("PS1='$ '; (exit 7); {BASH_PROMPT_COMMAND}; echo \"code=$?\"");
        let out = std::process::Command::new("/bin/bash").args(["--norc", "--noprofile", "-c", &script]).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.ends_with("code=7\n"), "{text:?}");
    }
}
