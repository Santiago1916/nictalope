//! Daemon dueño de los PTY (`[daemon] enabled = true`, apagado por defecto; macOS y Linux).
//!
//! Con el daemon, cerrar la ventana no mata los procesos de los paneles: siguen corriendo y, al
//! reabrir nictalope, cada panel vuelve a su lugar del layout con lo último de su pantalla.
//!
//! ## Decisiones
//!
//! - **Mismo binario** (`nictalope daemon run`), lanzado por la app como hijo desacoplado (`setsid`,
//!   sin terminal, entrada/salida ni entorno heredados: no recibe el SIGHUP de la ventana ni de la
//!   terminal desde donde se abrió la app). No se instala un LaunchAgent: el daemon solo tiene
//!   sentido mientras viva la sesión del usuario (al cerrarla mueren también los procesos de los
//!   paneles), y así no queda nada instalado fuera de la carpeta de datos.
//! - **El daemon guarda bytes, no pantallas** (como dtach/abduco): un búfer circular por panel con
//!   la salida cruda reciente (`buffer_kib`, 2 MiB por defecto). Al reconectar, la app la pasa por
//!   un `Term` nuevo y alacritty reconstruye la pantalla, con colores, modos y título. Es mucho más
//!   simple que el mux de WezTerm o el servidor de herdr (que mantienen la grilla en el servidor y
//!   mandan su estado) y alcanza para lo que importa: ver dónde quedó el agente o el build. El
//!   costo: si el búfer se recortó, el historial empieza más tarde (ver `ring.rs` para el borde
//!   seguro, los modos que se restituyen y lo que se saca para que repetir no conteste ni avise).
//! - **Arriba nada cambia.** [`RemotePty`] cumple lo que pide el `EventLoop` de alacritty, así que
//!   la grabación, las marcas OSC 133, las imágenes, los avisos de agy y la grilla siguen igual que
//!   con un PTY local. El pid del shell lo da el daemon y el grupo en primer plano también (lo mira
//!   con `tcgetpgrp` y avisa cuando cambia), así que el monitor de procesos, el cwd y la detección
//!   de agentes funcionan como siempre.
//! - **Una conexión por panel** (sin multiplexar): el socket de un panel lleva su salida y su
//!   entrada, y cerrarlo es desconectarse. Protocolo versionado en `proto.rs`, con el saludo
//!   congelado entre versiones.
//! - **Ciclo de vida.** Cerrar un panel desde la app lo mata (SIGHUP al shell y a lo que esté en
//!   primer plano, como sin daemon; SIGKILL si a los 2 s sigue). Cerrar la ventana con la
//!   restauración prendida solo desconecta los paneles que van al estado guardado; los demás (la
//!   terminal rápida, o todos con `restore_sessions = false`) se matan. Si la app se cae, todo
//!   queda desconectado: al reabrir se reconecta lo que el estado reclama y se cierra lo demás. El
//!   estado guardado recuerda el id, la clave y el tamaño de cada panel en el daemon; si al
//!   reabrir ya no está, el panel se restaura como siempre (cwd y `claude --resume`). El daemon
//!   termina solo cuando no le quedan paneles ni conexiones por `linger_secs`.
//! - **Versiones.** Si al abrir la app hay un daemon de otra versión, se lo cierra (SIGTERM a su pid,
//!   que da el propio socket) antes de restaurar: sus paneles no se pueden reconectar y, si
//!   siguieran vivos, habría dos agentes sobre la misma conversación. Se avisa con un mensaje.
//! - **Windows queda como hoy**: sin ConPTY desacoplable ni sockets Unix de por medio, `[daemon]` se
//!   ignora y los paneles corren dentro de la app.
//!
//! ## Seguridad
//!
//! Quien habla con el daemon tiene un shell (y en macOS, los permisos de privacidad que la persona
//! le dio a nictalope.app, que heredan los procesos de los paneles). Por eso:
//!
//! - Socket Unix (sin TCP) en `<datos>/daemon/sock`, el socket en 0600 y la carpeta en 0700, dentro
//!   de una carpeta que no pueden tocar otros usuarios.
//! - Las dos puntas verifican que el par sea **el mismo usuario corriendo este mismo ejecutable**
//!   (`peer.rs`). Un script, un `npm install` o un servidor MCP que corre en un panel no puede
//!   hablar el protocolo por su cuenta: tendría que pasar por el binario de nictalope, cuyo CLI
//!   solo deja listar, matar y parar (no abrir, leer ni escribir paneles).
//! - Además del ejecutable, hace falta la **clave del daemon** (`<datos>/daemon/key`, 0600, nunca
//!   en el entorno de los paneles) para cualquier pedido, y la **clave de cada panel** (la guarda
//!   state.json, 0600) para reconectarse a él.
//! - La API de los agentes (`nictalope read-screen`, `send`…) sigue pasando por la app, así que
//!   `[api] read_other_panes` y `send_other_panes` valen igual con el daemon.
//!
//! El límite honesto: un proceso que corre como tu usuario puede leer tus archivos (la clave y
//! state.json), lanzar nictalope con otra carpeta de datos o inyectarse en procesos tuyos (ptrace,
//! `DYLD_INSERT_LIBRARIES` donde se permita). Contra eso no protege ningún socket local; el daemon
//! evita que alcance con conectarse.
//!
//! ## Límites conocidos
//!
//! - Los procesos que ya corrían conservan el entorno con que nacieron: el token de los hooks y de
//!   la API (`NICTALOPE_HOOK_TOKEN`, `NICTALOPE_HOOK_ADDR`) es de la ventana anterior, así que los
//!   avisos exactos de un agente que siguió vivo no llegan a la ventana nueva hasta que se reabra
//!   el agente (el estado por la salida del panel sí funciona).
//! - Las imágenes del protocolo de kitty no se repiten al reconectar (vte descarta los APC); las
//!   de sixel sí.

// En Windows el daemon no corre: el protocolo y el búfer se compilan (y se prueban) igual.
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

use std::path::{Path, PathBuf};

use serde::Deserialize;

#[cfg(unix)]
mod peer;
mod proto;
#[cfg(unix)]
mod remote;
mod ring;
#[cfg(unix)]
mod server;

#[cfg(unix)]
pub use proto::{Size, SpawnSpec};
#[cfg(unix)]
pub use remote::RemotePty;

/// Nombres dentro de la carpeta del daemon.
const SOCKET: &str = "sock";
const LOCK: &str = "lock";
const KEY: &str = "key";
const LOG: &str = "daemon.log";
/// El log se vacía al lanzar el daemon si pasa de esto.
const LOG_MAX: u64 = 1 << 20;

/// `[daemon]` en config.toml.
#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct DaemonConfig {
    /// Los procesos de los paneles sobreviven al cierre de la ventana (macOS y Linux).
    pub enabled: bool,
    /// Salida reciente que se guarda por panel para mostrarla al reconectar, en KiB.
    pub buffer_kib: u32,
    /// Sin paneles ni ventanas conectadas por este tiempo, el daemon termina.
    pub linger_secs: u64,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self { enabled: false, buffer_kib: 2048, linger_secs: 30 }
    }
}

impl DaemonConfig {
    /// ¿Se usa en esta plataforma?
    pub fn active(&self) -> bool {
        cfg!(unix) && self.enabled
    }

    fn buffer_bytes(&self) -> usize {
        (self.buffer_kib.clamp(64, 64 * 1024) as usize) << 10
    }
}

/// Lo que puede quedar encolado para una app que no lee antes de desconectarla: el doble del
/// búfer (la repetición entera más otro tanto en vivo), y nunca menos de 8 MiB.
fn queue_limit(buffer: usize) -> usize {
    (buffer * 2).max(8 << 20)
}

/// Carpeta del socket: `<datos>/daemon` (respeta `NICTALOPE_DATA_DIR`).
pub fn dir() -> PathBuf {
    crate::config::data_dir().join("daemon")
}

/// Crea la carpeta en 0700 y comprueba que sea tuya y no un enlace, dentro de una carpeta que otro
/// usuario no pueda cambiar (tuya o de root, y sin escritura ajena salvo con sticky bit, como /tmp).
#[cfg(unix)]
fn prepare_dir(dir: &Path) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let denied = |msg: String| std::io::Error::new(std::io::ErrorKind::PermissionDenied, msg);
    let me = unsafe { libc::getuid() };
    std::fs::create_dir_all(dir)?;
    if let Some(parent) = dir.parent().filter(|p| !p.as_os_str().is_empty()) {
        let m = std::fs::metadata(parent)?;
        let sticky = m.mode() & 0o1000 /* S_ISVTX */ != 0;
        if (m.uid() != me && m.uid() != 0) || (m.mode() & 0o022 != 0 && !sticky) {
            return Err(denied(format!("{} la pueden cambiar otros usuarios", parent.display())));
        }
    }
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.uid() != me {
        return Err(denied(format!("{} no es una carpeta tuya", dir.display())));
    }
    if meta.mode() & 0o777 != 0o700 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    // sun_path tiene ~104 bytes: mejor un error claro que un bind que falla raro.
    let sock = dir.join(SOCKET);
    if sock.as_os_str().len() >= 100 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("ruta del socket muy larga: {}", sock.display()),
        ));
    }
    Ok(dir.to_path_buf())
}

/// Candado exclusivo (flock) para que no corran dos daemons sobre la misma carpeta. `None` si ya
/// lo tiene otro. Se suelta solo al cerrar el archivo (o al morir el proceso).
#[cfg(unix)]
fn try_lock(path: &Path) -> std::io::Result<Option<std::fs::File>> {
    use std::os::fd::AsRawFd;
    let f = peer::open_private(path, false)?;
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let e = std::io::Error::last_os_error();
        return if e.kind() == std::io::ErrorKind::WouldBlock { Ok(None) } else { Err(e) };
    }
    Ok(Some(f))
}

/// Un solo lanzamiento a la vez (el de fondo al abrir la app y el del primer panel).
#[cfg(unix)]
static ENSURE: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// Tras un lanzamiento fallido, no se reintenta por esto (los paneles abren sin daemon al toque).
#[cfg(unix)]
const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(30);

/// Lanza el daemon si no responde y espera a que atienda (hasta ~3 s).
#[cfg(unix)]
pub fn ensure_running(cfg: &DaemonConfig) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let mut failed = ENSURE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = prepare_dir(&dir())?;
    match remote::connect(&dir) {
        Ok(_) => return Ok(()),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        Err(_) => {}
    }
    if failed.is_some_and(|at| at.elapsed() < RETRY_AFTER) {
        return Err(std::io::Error::other("el daemon no arrancó hace poco"));
    }
    // Lo que el daemon tenga para decir queda en daemon.log (que no crece sin fin).
    let log_path = dir.join(LOG);
    if std::fs::symlink_metadata(&log_path).is_ok_and(|m| m.len() > LOG_MAX) {
        let _ = std::fs::remove_file(&log_path);
    }
    let log = peer::open_private(&log_path, true);
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.args(["daemon", "run", "--buffer-kib", &cfg.buffer_kib.to_string(), "--linger", &cfg.linger_secs.to_string()])
        .arg("--dir")
        .arg(&dir)
        // Sin el entorno de la app: cada panel lleva el suyo en el pedido.
        .env_clear()
        .envs(["PATH", "HOME", "USER", "LOGNAME", "LANG", "TMPDIR"].iter().filter_map(|k| std::env::var_os(k).map(|v| (k, v))))
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log.map(Stdio::from).unwrap_or_else(|_| Stdio::null()));
    unsafe {
        // Sesión propia: sin terminal de control y fuera del grupo de la app.
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    // Mientras la app viva es su padre: que no quede zombi si termina antes.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        match remote::connect(&dir) {
            Ok(_) => {
                *failed = None;
                return Ok(());
            }
            Err(e) if std::time::Instant::now() > until => {
                *failed = Some(std::time::Instant::now());
                return Err(e);
            }
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(30)),
        }
    }
}

/// Lanza el daemon en segundo plano (al abrir la app), para que el primer panel no lo espere.
#[cfg(unix)]
pub fn prewarm(cfg: &DaemonConfig) {
    let cfg = cfg.clone();
    let _ = std::thread::Builder::new().name("nictalope-daemon-start".into()).spawn(move || {
        if let Err(e) = ensure_running(&cfg) {
            eprintln!("nictalope: el daemon no arrancó ({e}); los paneles corren dentro de la app");
        }
    });
}

/// Abre el proceso de un panel en el daemon (lo lanza si hace falta).
#[cfg(unix)]
pub fn spawn(cfg: &DaemonConfig, spec: SpawnSpec) -> std::io::Result<RemotePty> {
    ensure_running(cfg)?;
    RemotePty::spawn(&dir(), spec)
}

/// Se reconecta a un panel que siguió vivo en el daemon.
#[cfg(unix)]
pub fn attach(id: u64, key: &str, size: Size) -> std::io::Result<RemotePty> {
    RemotePty::attach(&dir(), id, key, size)
}

/// Paneles vivos en el daemon. Vacío si no está corriendo (no lo lanza).
#[cfg(unix)]
pub fn list() -> Vec<proto::SessionInfo> {
    list_in(&dir())
}

#[cfg(unix)]
fn list_in(dir: &Path) -> Vec<proto::SessionInfo> {
    match remote::request(dir, &proto::Frame::List) {
        Ok(proto::Frame::Sessions(l)) => l,
        _ => Vec::new(),
    }
}

/// Mata el proceso de un panel del daemon (espera la respuesta: sirve al cerrar la app).
#[cfg(unix)]
pub fn kill(id: u64) -> bool {
    matches!(remote::request(&dir(), &proto::Frame::Kill { id }), Ok(proto::Frame::Ok))
}

/// Igual, sin frenar a quien lo pide (se usa al cerrar un panel).
#[cfg(unix)]
pub fn kill_in_background(id: u64) {
    let _ = std::thread::Builder::new().name("nictalope-daemon-kill".into()).spawn(move || kill(id));
}

/// Si hay un daemon de otra versión de nictalope, lo cierra (SIGTERM a su pid; al cerrarse sus PTY
/// los procesos reciben SIGHUP, como al cerrar la ventana sin daemon). Devuelve si cerró alguno.
#[cfg(unix)]
pub fn retire_incompatible() -> bool {
    retire_in(&dir())
}

#[cfg(unix)]
fn retire_in(dir: &Path) -> bool {
    let Ok(remote::Probe::Incompatible { pid, reason }) = remote::probe(dir) else { return false };
    eprintln!("nictalope: cerrando el daemon de otra versión (pid {pid}, {reason})");
    unsafe { libc::kill(pid, libc::SIGTERM) };
    let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while std::time::Instant::now() < until {
        if !matches!(remote::probe(dir), Ok(remote::Probe::Incompatible { .. })) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    true
}

/// `nictalope daemon run | list | kill <id> | stop`.
pub fn cli(args: &[String]) -> i32 {
    #[cfg(not(unix))]
    {
        let _ = args;
        eprintln!("nictalope daemon: no está disponible en Windows (los paneles corren dentro de la app)");
        2
    }
    #[cfg(unix)]
    {
        let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1));
        let num = |name: &str| flag(name).and_then(|v| v.parse::<u64>().ok());
        let here = flag("--dir").map(PathBuf::from).unwrap_or_else(dir);
        match args.first().map(String::as_str) {
            Some("run") => {
                let cfg = DaemonConfig::default();
                let buffer_kib = num("--buffer-kib").unwrap_or(cfg.buffer_kib as u64) as u32;
                let buffer = DaemonConfig { buffer_kib, ..cfg.clone() }.buffer_bytes();
                let opts = server::Options {
                    dir: here,
                    buffer,
                    linger: std::time::Duration::from_secs(num("--linger").unwrap_or(cfg.linger_secs)),
                    queue_limit: queue_limit(buffer),
                };
                match server::run(opts) {
                    Ok(()) => 0,
                    Err(e) => {
                        eprintln!("nictalope daemon: {e}");
                        1
                    }
                }
            }
            Some("list") => {
                let list = list_in(&here);
                if list.is_empty() {
                    println!("(sin paneles en el daemon)");
                }
                for s in list {
                    let state = if s.exited {
                        "terminado"
                    } else if s.attached {
                        "conectado"
                    } else {
                        "en segundo plano"
                    };
                    println!("{}\tpid {}\t{}\t{}", s.id, s.pid, state, s.label);
                }
                0
            }
            Some("kill") => match args.get(1).and_then(|a| a.parse().ok()) {
                Some(id) if matches!(remote::request(&here, &proto::Frame::Kill { id }), Ok(proto::Frame::Ok)) => 0,
                Some(_) => {
                    eprintln!("nictalope daemon: no se pudo (¿está corriendo?)");
                    1
                }
                None => {
                    eprintln!("uso: nictalope daemon kill <id>");
                    2
                }
            },
            Some("stop") => match remote::request(&here, &proto::Frame::Stop) {
                Ok(proto::Frame::Ok) => 0,
                // Uno de otra versión no entiende `Stop`: se lo cierra por su pid.
                Err(e) if e.kind() == std::io::ErrorKind::Unsupported && retire_in(&here) => 0,
                _ => {
                    eprintln!("nictalope daemon: no está corriendo");
                    1
                }
            },
            _ => {
                eprintln!("uso: nictalope daemon run | list | kill <id> | stop");
                2
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::proto::{Frame, Size, SpawnSpec};
    use super::*;
    use alacritty_terminal::tty::{ChildEvent, EventedPty};
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    /// Carpeta corta en /tmp (sun_path es chico y el temp de macOS es largo).
    fn tmp_dir(name: &str) -> PathBuf {
        let d = PathBuf::from(format!("/tmp/nd-{name}-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn start_with(dir: &Path, queue_limit: usize) -> std::thread::JoinHandle<()> {
        let opts = server::Options { dir: dir.to_path_buf(), buffer: 1 << 20, linger: Duration::from_millis(400), queue_limit };
        let h = std::thread::spawn(move || server::run(opts).unwrap());
        let until = Instant::now() + Duration::from_secs(5);
        while remote::connect(dir).is_err() {
            assert!(Instant::now() < until, "el daemon no arrancó");
            std::thread::sleep(Duration::from_millis(20));
        }
        h
    }

    fn start(dir: &Path) -> std::thread::JoinHandle<()> {
        start_with(dir, 8 << 20)
    }

    fn spec(cmd: &str) -> SpawnSpec {
        SpawnSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), cmd.into()],
            cwd: Some("/tmp".into()),
            env: std::env::vars().collect(),
            size: Size { cols: 80, rows: 24, cell_w: 8, cell_h: 16 },
            window_id: 1,
            label: cmd.into(),
        }
    }

    const SIZE: Size = Size { cols: 80, rows: 24, cell_w: 8, cell_h: 16 };

    /// Lee del `RemotePty` (sin bloqueo, como el `EventLoop`) hasta que aparezca `needle`.
    fn read_until(p: &mut RemotePty, needle: &str, secs: u64) -> String {
        let mut out = Vec::new();
        let until = Instant::now() + Duration::from_secs(secs);
        let mut buf = [0u8; 65536];
        while !String::from_utf8_lossy(&out).contains(needle) {
            assert!(
                Instant::now() < until,
                "no llegó {needle:?}; llegó {:?}",
                String::from_utf8_lossy(&out[out.len().saturating_sub(300)..])
            );
            match p.read(&mut buf) {
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(5)),
                Err(e) => panic!("{e}"),
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    fn wait_exit(p: &mut RemotePty, secs: u64) -> Option<std::process::ExitStatus> {
        let until = Instant::now() + Duration::from_secs(secs);
        loop {
            if let Some(ChildEvent::Exited(s)) = p.next_child_event() {
                return s;
            }
            assert!(Instant::now() < until, "el proceso no terminó");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn kill_in(dir: &Path, id: u64) {
        assert!(matches!(remote::request(dir, &Frame::Kill { id }), Ok(Frame::Ok)));
    }

    fn done(dir: &Path, h: std::thread::JoinHandle<()>) {
        h.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn socket_key_and_folder_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmp_dir("perm");
        let h = start(&dir);
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join(SOCKET)), 0o600);
        assert_eq!(mode(&dir.join(KEY)), 0o600);
        // Un segundo daemon sobre la misma carpeta se va solo (el candado es del primero).
        let opts = server::Options { dir: dir.clone(), buffer: 1024, linger: Duration::from_secs(1), queue_limit: 1 << 20 };
        server::run(opts).unwrap();
        assert!(remote::connect(&dir).is_ok());
        // Sin paneles ni conexiones, termina solo (y se lleva el socket y la clave).
        h.join().unwrap();
        assert!(!dir.join(SOCKET).exists() && !dir.join(KEY).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wrong_protocol_version_is_refused() {
        let dir = tmp_dir("ver");
        let h = start(&dir);
        let mut s = std::os::unix::net::UnixStream::connect(dir.join(SOCKET)).unwrap();
        proto::write_frame(&mut s, &Frame::Hello { version: proto::VERSION + 1 }).unwrap();
        assert!(matches!(proto::read_frame(&mut s).unwrap(), Some(Frame::Error(_))));
        drop(s);
        done(&dir, h);
    }

    /// Sin la clave del daemon no hay pedido, y sin la del panel no hay reconexión.
    #[test]
    fn keys_are_required() {
        let dir = tmp_dir("keys");
        let h = start(&dir);
        let mut s = std::os::unix::net::UnixStream::connect(dir.join(SOCKET)).unwrap();
        proto::write_frame(&mut s, &Frame::Hello { version: proto::VERSION }).unwrap();
        assert!(matches!(proto::read_frame(&mut s).unwrap(), Some(Frame::Welcome { .. })));
        proto::write_frame(&mut s, &Frame::Auth { key: "0".repeat(64) }).unwrap();
        assert!(matches!(proto::read_frame(&mut s).unwrap(), Some(Frame::Error(_))));
        proto::write_frame(&mut s, &Frame::List).ok();
        assert!(!matches!(proto::read_frame(&mut s), Ok(Some(Frame::Sessions(_)))));

        let p = RemotePty::spawn(&dir, spec("sleep 5")).unwrap();
        let (id, key) = (p.id(), p.key().to_string());
        drop(p);
        std::thread::sleep(Duration::from_millis(100));
        assert!(RemotePty::attach(&dir, id, &"f".repeat(64), SIZE).is_err());
        assert!(RemotePty::attach(&dir, id, "", SIZE).is_err());
        let p = RemotePty::attach(&dir, id, &key, SIZE).unwrap();
        kill_in(&dir, id);
        drop(p);
        done(&dir, h);
    }

    /// Un proceso que no es nictalope (acá perl, del mismo usuario) no pasa del saludo aunque
    /// tenga la clave del daemon.
    #[test]
    fn foreign_client_is_refused() {
        let dir = tmp_dir("foreign");
        let h = start(&dir);
        let key = peer::read_key(&dir.join(KEY)).unwrap();
        let script = r#"use IO::Socket::UNIX;
my $s = IO::Socket::UNIX->new(Peer => $ARGV[0]) or die "conn";
my $hello = pack("VCv", 3, 1, $ARGV[1]);
my $auth = pack("VC", 1 + length($ARGV[2]), 9) . $ARGV[2];
my $list = pack("VC", 1, 6);
syswrite($s, $hello . $auth . $list);
my $n = sysread($s, my $buf, 4096);
print defined $n ? $n : -1;"#;
        let out = std::process::Command::new("perl")
            .args(["-e", script, &dir.join(SOCKET).to_string_lossy(), &proto::VERSION.to_string(), &key])
            .output();
        let Ok(out) = out else {
            eprintln!("sin perl: se salta");
            done(&dir, h);
            return;
        };
        // Sin un solo byte de respuesta: el daemon cortó antes del `Welcome`.
        assert_eq!(String::from_utf8_lossy(&out.stdout), "0", "{}", String::from_utf8_lossy(&out.stderr));
        done(&dir, h);
    }

    /// Un daemon de otra versión se cierra por su pid (el que da el socket, no lo que diga él).
    #[test]
    fn incompatible_daemon_is_retired() {
        let dir = tmp_dir("retire");
        prepare_dir(&dir).unwrap();
        let sock = dir.join(SOCKET);
        // Un «daemon viejo»: contesta el saludo con otra versión y se queda esperando.
        let script = r#"use IO::Socket::UNIX; $| = 1;
my $l = IO::Socket::UNIX->new(Local => $ARGV[0], Listen => 5) or die "bind";
print "ok\n";
while (my $c = $l->accept) { sysread($c, my $b, 7); syswrite($c, pack("VCvV", 7, 64, 999, $$)); }"#;
        let child = std::process::Command::new("perl")
            .args(["-e", script, &sock.to_string_lossy()])
            .stdout(std::process::Stdio::piped())
            .spawn();
        let Ok(mut child) = child else {
            eprintln!("sin perl: se salta");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        };
        let mut ok = [0u8; 3];
        child.stdout.take().unwrap().read_exact(&mut ok).unwrap();
        peer::TRUST_ANY_EXE.with(|t| t.set(true));
        assert!(matches!(remote::probe(&dir), Ok(remote::Probe::Incompatible { .. })));
        assert!(matches!(remote::connect(&dir), Err(e) if e.kind() == std::io::ErrorKind::Unsupported));
        assert!(retire_in(&dir));
        let until = Instant::now() + Duration::from_secs(5);
        while child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < until, "el daemon viejo sigue vivo");
            std::thread::sleep(Duration::from_millis(20));
        }
        peer::TRUST_ANY_EXE.with(|t| t.set(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ciclo completo con un proceso real: abrir, leer, desconectar (el proceso sigue), reconectar
    /// (llega su pantalla), ver que termina con su código y que el daemon se apaga solo.
    #[test]
    fn spawn_detach_attach_and_exit() {
        let dir = tmp_dir("cycle");
        let h = start(&dir);

        let mut p = RemotePty::spawn(&dir, spec("echo hola; read x; echo \"dijiste $x\"; sleep 1; exit 3")).unwrap();
        let (id, key) = (p.id(), p.key().to_string());
        assert!(p.pid() > 0);
        read_until(&mut p, "hola", 5);
        // Cerrar la ventana: solo desconecta.
        drop(p);
        std::thread::sleep(Duration::from_millis(100));
        let l = list_in(&dir);
        assert_eq!(l.len(), 1);
        assert!(!l[0].attached && !l[0].exited, "{l:?}");

        // Una segunda ventana no le puede robar el panel a la primera.
        let mut p = RemotePty::attach(&dir, id, &key, Size { cols: 100, rows: 30, cell_w: 8, cell_h: 16 }).unwrap();
        assert!(RemotePty::attach(&dir, id, &key, SIZE).is_err());
        // La pantalla anterior llega primero.
        read_until(&mut p, "hola", 5);
        p.write_all(b"nictalope\n").unwrap();
        read_until(&mut p, "dijiste nictalope", 5);
        let status = wait_exit(&mut p, 10).expect("estado de salida");
        assert_eq!(status.code(), Some(3));

        // Un id que no existe no se conecta.
        assert!(RemotePty::attach(&dir, 12345, &key, SIZE).is_err());
        drop(p);
        // El panel terminado sigue en la lista (para mostrar su pantalla) hasta que se lo mate.
        assert!(list_in(&dir).iter().any(|s| s.id == id && s.exited));
        // Matar uno ya cosechado no manda señales (su pid ya puede ser de otro).
        kill_in(&dir, id);
        assert!(list_in(&dir).is_empty());
        done(&dir, h);
    }

    /// El caso de la épica: `echo hola; sleep 1` termina mientras nadie mira y, al volver, se ve
    /// la salida y el fin. Y matar un panel mata su proceso y lo que corre en primer plano.
    #[test]
    fn exit_while_detached_and_kill() {
        let dir = tmp_dir("kill");
        let h = start(&dir);
        let p = RemotePty::spawn(&dir, spec("echo hola; sleep 1")).unwrap();
        let (id, key) = (p.id(), p.key().to_string());
        drop(p);
        std::thread::sleep(Duration::from_millis(1800));
        let mut p = RemotePty::attach(&dir, id, &key, SIZE).unwrap();
        read_until(&mut p, "hola", 5);
        assert_eq!(wait_exit(&mut p, 5).and_then(|s| s.code()), Some(0));
        drop(p);
        kill_in(&dir, id);

        let p = RemotePty::spawn(&dir, spec("sleep 600")).unwrap();
        let pid = p.pid() as i32;
        assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
        kill_in(&dir, p.id());
        let until = Instant::now() + Duration::from_secs(5);
        while unsafe { libc::kill(pid, 0) } == 0 {
            assert!(Instant::now() < until, "sleep 600 sigue vivo");
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(p);
        done(&dir, h);
    }

    /// Pegar mucho en un proceso que no lee su entrada no frena al `EventLoop` (seguiría sin leer la
    /// salida y se trabarían las dos puntas).
    #[test]
    fn big_paste_never_blocks_the_writer() {
        let dir = tmp_dir("paste");
        let h = start(&dir);
        let mut p = RemotePty::spawn(&dir, spec("echo listo; sleep 2")).unwrap();
        read_until(&mut p, "listo", 5);
        let t = Instant::now();
        p.write_all(&vec![b'x'; 4 << 20]).unwrap();
        assert!(t.elapsed() < Duration::from_secs(1), "la escritura se frenó {:?}", t.elapsed());
        kill_in(&dir, p.id());
        drop(p);
        done(&dir, h);
    }

    /// Una app que no lee no frena a los demás paneles; el daemon la suelta sin matar el proceso,
    /// ella se reconecta sola (pantalla borrada y repetida) y lo que se teclea después llega.
    #[test]
    fn slow_client_is_dropped_and_reconnects() {
        let dir = tmp_dir("slow");
        let h = start_with(&dir, 256 << 10);
        let mut a = RemotePty::spawn(&dir, spec("head -c 4000000 /dev/zero | tr '\\0' x; echo; echo FIN-A; exec cat")).unwrap();
        let mut b = RemotePty::spawn(&dir, spec("exec cat")).unwrap();
        // `a` no se lee por un rato: su cola se llena. `b` sigue respondiendo y el daemon atiende.
        std::thread::sleep(Duration::from_millis(600));
        let t = Instant::now();
        b.write_all(b"ping\n").unwrap();
        read_until(&mut b, "ping", 3);
        assert!(list_in(&dir).len() == 2);
        assert!(t.elapsed() < Duration::from_secs(2), "el daemon se frenó {:?}", t.elapsed());
        // Ahora sí se lee `a`: hubo reconexión (ESC c) y el proceso siguió.
        let seen = read_until(&mut a, "FIN-A", 30);
        assert!(seen.contains("\x1bc"), "no hubo reconexión");
        assert!(a.next_child_event().is_none());
        a.write_all(b"sigo\n").unwrap();
        read_until(&mut a, "sigo", 5);
        for p in [&a, &b] {
            kill_in(&dir, p.id());
        }
        drop((a, b));
        done(&dir, h);
    }
}
