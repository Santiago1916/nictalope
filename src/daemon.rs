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
//! - **Daemons ajenos.** Al abrir la app con `[daemon]` prendido (apagado, no toca nada), un
//!   daemon de otra versión se cierra (SIGTERM al pid que da el propio socket, SIGKILL si no
//!   termina) antes de restaurar, en segundo plano: sus paneles no se pueden reconectar y, si
//!   siguieran vivos, habría dos agentes sobre la misma conversación. Uno de **otro binario** con
//!   nuestra versión (la app instalada mientras corre un `cargo run` del repo, que comparte
//!   carpeta de datos) solo se cierra si su ejecutable ya no existe: si existe puede estar
//!   sirviendo a otra ventana abierta, así que se lo deja, los paneles corren dentro de la app y
//!   un mensaje recomienda `nictalope daemon stop`. Nunca se señala un pid 0, 1 o el propio (con
//!   `SO_PEERCRED` desde otro espacio de pids llega 0, y `kill(0, …)` es «todo mi grupo»).
//!   Mientras la restauración espera, no se escribe state.json; si la espera se vence con un
//!   cierre en curso, los agentes se abren sin `--resume`.
//! - **Windows queda como hoy**: sin ConPTY desacoplable ni sockets Unix de por medio, `[daemon]` se
//!   ignora y los paneles corren dentro de la app.
//!
//! ## Seguridad
//!
//! Quien habla con el daemon tiene un shell (y en macOS, los permisos de privacidad que la persona
//! le dio a nictalope.app, que heredan los procesos de los paneles). **Contra un proceso que corre
//! con tu mismo usuario no hay una frontera real**: con el daemon prendido, cualquier programa
//! tuyo (también uno dentro de un panel: un script, un `npm install`, un servidor MCP, un agente)
//! puede conectarse y leer o escribir los paneles que están desconectados. Mientras la ventana
//! está cerrada, `[api] read_other_panes` y `send_other_panes` dejan de aislar esos paneles (con
//! la ventana abierta, la API de los agentes pasa por la app y esos interruptores valen).
//!
//! Por qué no hay frontera, con ejemplos que funcionan:
//!
//! - La verificación del ejecutable mira qué corre el par en el momento de conectarse: un proceso
//!   conecta, hace `fork`, el padre hace `exec` de nictalope (`nictalope hook`, `daemon run --dir
//!   /otra`) y el hijo lee la clave y habla por el socket heredado.
//! - La app va firmada ad hoc, sin hardened runtime: `DYLD_INSERT_LIBRARIES` en macOS (y
//!   `LD_PRELOAD` en Linux) corre código dentro de nictalope.
//! - La clave del daemon y la de cada panel están en archivos tuyos (`<datos>/daemon/key`,
//!   `state.json`): cualquier proceso tuyo los lee. Y con ptrace, se inyecta en cualquiera.
//!
//! Lo que sí hay, y solo sube la vara contra errores y procesos torpes (no contra uno que lo
//! intente en serio):
//!
//! - Socket Unix (sin TCP) en `<datos>/daemon/sock`, el socket en 0600 y la carpeta en 0700, dentro
//!   de una carpeta que no pueden tocar otros usuarios: **otros usuarios** sí quedan afuera.
//! - Mientras el daemon vive (también con la ventana abierta), quien tenga la clave puede pedir
//!   `Spawn` (procesos nuevos, que en macOS heredan los permisos de privacidad de nictalope.app),
//!   `List`, `Kill` y `Stop`.
//! - El saludo se contesta a cualquier proceso del mismo usuario (así otro nictalope reconoce y
//!   retira a un daemon ajeno); el tráfico pide además el mismo ejecutable (`peer.rs`), la clave
//!   del daemon y, para reconectarse, la clave del panel.
//!
//! Siguiente paso, si hace falta una frontera de verdad en macOS: firmar con hardened runtime (sin
//! `DYLD_INSERT_LIBRARIES`), guardar las claves en el llavero con acceso solo para la app firmada y
//! verificar la firma del par (`SecCode`) en vez de la ruta. En Linux no hay un equivalente sin
//! cambiar de usuario o de sandbox.
//!
//! ## Límites conocidos
//!
//! - Los procesos que ya corrían conservan el entorno con que nacieron: el token de los hooks y de
//!   la API (`NICTALOPE_HOOK_TOKEN`, `NICTALOPE_HOOK_ADDR`) es de la ventana anterior, así que los
//!   avisos exactos de un agente que siguió vivo no llegan a la ventana nueva hasta que se reabra
//!   el agente (el estado por la salida del panel sí funciona).
//! - Las imágenes del protocolo de kitty no se repiten al reconectar (vte descarta los APC); las
//!   de sixel sí.
//! - Se repiten bytes, no la grilla: si la ventana nueva tiene otro ancho, lo que el shell dibujó
//!   al ancho anterior (p. ej. el relleno de `PROMPT_SP` de zsh al redibujar el prompt) puede verse
//!   cortado hasta que el programa vuelva a pintar.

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
pub use proto::{SessionInfo, Size, SpawnSpec};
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

/// Una app que no lee nada por esto (con la cola llena) se desconecta; antes, el panel solo espera.
const STALL_CUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Lo que puede quedar encolado para una app que no lee antes de desconectarla: el doble del
/// búfer (la repetición entera más otro tanto en vivo), y nunca menos de 8 MiB.
fn queue_limit(buffer: usize) -> usize {
    (buffer * 2).max(8 << 20)
}

/// Carpeta del socket: `<datos>/daemon` (respeta `NICTALOPE_DATA_DIR`).
pub fn dir() -> PathBuf {
    crate::paths::data_dir().join("daemon")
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

/// Hasta dónde se buscan descriptores para marcar con CLOEXEC antes de un `exec`.
#[cfg(unix)]
fn max_fd() -> i32 {
    let mut rl = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    let n = if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut rl) } == 0 { rl.rlim_cur } else { 1024 };
    n.clamp(64, 65536) as i32
}

/// Marca con CLOEXEC los descriptores desde `from` (en `pre_exec`: solo `fcntl`, que es seguro
/// entre `fork` y `exec`). Lo que el proceso tenga abierto sin CLOEXEC (en macOS `accept` y
/// `UnixStream::pair` no lo ponen de forma atómica) no llega al programa nuevo.
#[cfg(unix)]
fn cloexec_from(from: i32, max: i32) {
    for fd in from..max {
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags >= 0 && flags & libc::FD_CLOEXEC == 0 {
            unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
        }
    }
}

/// Lanza el daemon si no responde y espera a que atienda (hasta ~3 s). Con `wait = false` (desde
/// la interfaz) no espera a otro lanzamiento en curso: falla enseguida y el panel abre en la app.
#[cfg(unix)]
pub fn ensure_running(cfg: &DaemonConfig, wait: bool) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let mut failed = if wait {
        ENSURE.lock().unwrap_or_else(|e| e.into_inner())
    } else {
        match ENSURE.try_lock() {
            Ok(g) => g,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                return Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "el daemon está arrancando"));
            }
        }
    };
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
    let max = max_fd();
    unsafe {
        // Sesión propia: sin terminal de control, fuera del grupo de la app y sin sus descriptores.
        cmd.pre_exec(move || {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            cloexec_from(3, max);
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

/// Lo que pasó al abrir la app, fuera del hilo de la interfaz.
#[derive(Debug, Default)]
pub struct Startup {
    /// Se encontró un daemon que no es de este nictalope y se lo retiró.
    pub retired: Option<Retired>,
    /// Uno de otro binario que sigue en uso y se dejó vivo (pid y motivo): los paneles nuevos
    /// corren dentro de la app.
    pub left: Option<(i32, String)>,
}

/// En qué va el arranque en segundo plano (la restauración lo mira si se cansa de esperar).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Viendo si hay un daemon ajeno, o cerrándolo.
    Retiring,
    /// Lanzando el propio.
    Starting,
    Done,
}

/// Un daemon ajeno (otra versión u otro binario) que se mandó cerrar.
#[derive(Debug)]
pub struct Retired {
    pub pid: i32,
    pub reason: String,
    /// Si de verdad terminó.
    pub died: bool,
}

/// Al abrir la app, en segundo plano y solo con `[daemon]` prendido: retira un daemon ajeno que se
/// pueda cerrar sin romperle nada a nadie (ver [`remote::Probe::retirable`]) y lanza el propio,
/// para que el primer panel no lo espere. Con el daemon apagado no toca nada.
#[cfg(unix)]
pub fn start_background(cfg: &DaemonConfig) -> (std::sync::mpsc::Receiver<Startup>, std::sync::Arc<std::sync::Mutex<Phase>>) {
    use std::sync::{Arc, Mutex};
    let cfg = cfg.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let phase = Arc::new(Mutex::new(Phase::Retiring));
    let ph = phase.clone();
    let set = move |p| *ph.lock().unwrap_or_else(|e| e.into_inner()) = p;
    let _ = std::thread::Builder::new().name("nictalope-daemon-start".into()).spawn(move || {
        let mut report = Startup::default();
        if cfg.active() {
            match retire_in(&dir(), false) {
                Stranger::Retired(r) => report.retired = Some(r),
                Stranger::Left { pid, reason } => report.left = Some((pid, reason)),
                Stranger::None => {}
            }
            set(Phase::Starting);
            if report.left.is_none()
                && let Err(e) = ensure_running(&cfg, true)
            {
                eprintln!("nictalope: el daemon no arrancó ({e}); los paneles corren dentro de la app");
            }
        }
        set(Phase::Done);
        let _ = tx.send(report);
    });
    (rx, phase)
}

/// Abre el proceso de un panel en el daemon (lo lanza si hace falta, sin esperar a otro arranque).
#[cfg(unix)]
pub fn spawn(cfg: &DaemonConfig, spec: SpawnSpec) -> std::io::Result<RemotePty> {
    ensure_running(cfg, false)?;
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

/// Lo que se hizo con un daemon ajeno.
#[cfg(unix)]
enum Stranger {
    /// No había (o es el nuestro).
    None,
    Retired(Retired),
    /// Hay uno que no se tocó (de otro binario, en uso).
    Left {
        pid: i32,
        reason: String,
    },
}

/// Si hay un daemon que no es de este nictalope, lo cierra: SIGTERM al pid que da el propio socket
/// y, si a los 3 s sigue, SIGKILL. Al cerrarse sus PTY los procesos reciben SIGHUP, como al cerrar
/// la ventana sin daemon. Reconocerlo alcanza con el mismo usuario, el saludo congelado y el socket
/// en la carpeta 0700. Sin `force` (al abrir la app) solo cierra los que se pueden cerrar sin
/// romperle nada a nadie; con `force` (`nictalope daemon stop`), cualquiera.
#[cfg(unix)]
fn retire_in(dir: &Path, force: bool) -> Stranger {
    let Ok(probe) = remote::probe(dir) else { return Stranger::None };
    let Some((pid, reason)) = probe.stranger() else { return Stranger::None };
    if !force && !probe.retirable() {
        eprintln!("nictalope: hay un daemon de otro nictalope en uso (pid {pid}, {reason}); no se lo toca");
        return Stranger::Left { pid, reason };
    }
    // `stranger` ya descarta 0, 1 y el propio pid; por las dudas, de nuevo justo antes de la señal.
    if !peer::signalable(pid) {
        return Stranger::None;
    }
    eprintln!("nictalope: cerrando un daemon que no es de este nictalope (pid {pid}, {reason})");
    let gone = || {
        let dead = unsafe { libc::kill(pid, 0) } != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        dead || matches!(remote::probe(dir), Ok(remote::Probe::Missing))
    };
    let wait = |secs: u64| {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(secs);
        while std::time::Instant::now() < until {
            if gone() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        gone()
    };
    unsafe { libc::kill(pid, libc::SIGTERM) };
    let mut died = wait(3);
    if !died && peer::signalable(pid) {
        unsafe { libc::kill(pid, libc::SIGKILL) };
        died = wait(2);
    }
    Stranger::Retired(Retired { pid, reason, died })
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
                    stall_cut: STALL_CUT,
                    stall_cuts: Default::default(),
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
                // Uno de otra versión u otro binario no nos atiende: se lo cierra por su pid.
                Err(e) if e.kind() == std::io::ErrorKind::Unsupported => match retire_in(&here, true) {
                    Stranger::Retired(r) if r.died => {
                        println!("se cerró un daemon que no era de este nictalope (pid {}, {})", r.pid, r.reason);
                        0
                    }
                    Stranger::Retired(r) => {
                        eprintln!("nictalope daemon: el daemon ajeno (pid {}) no terminó", r.pid);
                        1
                    }
                    _ => 1,
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    eprintln!("nictalope daemon: no está corriendo");
                    1
                }
                Err(e) => {
                    eprintln!("nictalope daemon: {e}");
                    1
                }
                Ok(_) => 1,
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
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// Carpeta corta en /tmp (sun_path es chico y el temp de macOS es largo).
    fn tmp_dir(name: &str) -> PathBuf {
        let d = PathBuf::from(format!("/tmp/nd-{name}-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn start_with(dir: &Path, queue_limit: usize, stall_cut: Duration) -> std::thread::JoinHandle<()> {
        start_counting(dir, queue_limit, stall_cut, Default::default())
    }

    /// Como `start_with`, con el contador de apps desconectadas por no leer a la vista.
    fn start_counting(
        dir: &Path,
        queue_limit: usize,
        stall_cut: Duration,
        stall_cuts: Arc<std::sync::atomic::AtomicUsize>,
    ) -> std::thread::JoinHandle<()> {
        let opts = server::Options {
            dir: dir.to_path_buf(),
            buffer: 1 << 20,
            linger: Duration::from_millis(400),
            queue_limit,
            stall_cut,
            stall_cuts,
        };
        let h = std::thread::spawn(move || server::run(opts).unwrap());
        let until = Instant::now() + Duration::from_secs(5);
        while remote::connect(dir).is_err() {
            assert!(Instant::now() < until, "el daemon no arrancó");
            std::thread::sleep(Duration::from_millis(20));
        }
        h
    }

    fn start(dir: &Path) -> std::thread::JoinHandle<()> {
        start_with(dir, 8 << 20, Duration::from_secs(10))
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
        let opts = server::Options {
            dir: dir.clone(),
            buffer: 1024,
            linger: Duration::from_secs(1),
            queue_limit: 1 << 20,
            stall_cut: Duration::from_secs(1),
            stall_cuts: Default::default(),
        };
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
        // Sin paneles ni conexiones, el daemon de prueba se va a los 400 ms, y perl puede tardar más
        // en conectarse (en CI, el binario Intel corre bajo Rosetta): una conexión propia lo sostiene.
        let hold = remote::connect(&dir).unwrap();
        let script = r#"use IO::Socket::UNIX;
my $s = IO::Socket::UNIX->new(Peer => $ARGV[0]) or die "conn";
my $hello = pack("VCv", 3, 1, $ARGV[1]);
my $auth = pack("VC", 1 + length($ARGV[2]), 9) . $ARGV[2];
my $list = pack("VC", 1, 6);
syswrite($s, $hello . $auth . $list);
my $all = 0;
while (1) { my $n = sysread($s, my $buf, 4096); last if !defined $n || $n == 0; $all += $n; }
print $all;"#;
        let out = std::process::Command::new("perl")
            .args(["-e", script, &dir.join(SOCKET).to_string_lossy(), &proto::VERSION.to_string(), &key])
            .output();
        drop(hold);
        let Ok(out) = out else {
            eprintln!("sin perl: se salta");
            done(&dir, h);
            return;
        };
        // Solo el `Welcome` (11 bytes, el saludo es para todos): ni la clave ni `List` pasan.
        assert_eq!(String::from_utf8_lossy(&out.stdout), "11", "{}", String::from_utf8_lossy(&out.stderr));
        done(&dir, h);
    }

    /// Un «daemon» en perl que contesta el saludo con la versión `version` y se queda esperando.
    fn fake_daemon(dir: &Path, version: u16) -> Option<std::process::Child> {
        prepare_dir(dir).unwrap();
        let script = r#"use IO::Socket::UNIX; $| = 1;
my $l = IO::Socket::UNIX->new(Local => $ARGV[0], Listen => 5) or die "bind";
print "ok\n";
while (my $c = $l->accept) { sysread($c, my $b, 7); syswrite($c, pack("VCvV", 7, 64, $ARGV[1], $$)); }"#;
        let mut child = std::process::Command::new("perl")
            .args(["-e", script, &dir.join(SOCKET).to_string_lossy(), &version.to_string()])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .ok()?;
        let mut ok = [0u8; 3];
        child.stdout.take().unwrap().read_exact(&mut ok).unwrap();
        Some(child)
    }

    fn assert_dies(child: &mut std::process::Child) {
        let until = Instant::now() + Duration::from_secs(5);
        while child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < until, "el daemon ajeno sigue vivo");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Un daemon de otra versión se reconoce y se cierra por su pid (el que da el socket, no lo que
    /// diga él), aunque no sea este ejecutable.
    #[test]
    fn incompatible_daemon_is_retired() {
        let dir = tmp_dir("retire");
        let Some(mut child) = fake_daemon(&dir, 999) else {
            eprintln!("sin perl: se salta");
            return;
        };
        assert!(matches!(remote::probe(&dir), Ok(remote::Probe::Incompatible { .. })));
        assert!(matches!(remote::connect(&dir), Err(e) if e.kind() == std::io::ErrorKind::Unsupported));
        let Stranger::Retired(r) = retire_in(&dir, false) else { panic!("no lo retiró") };
        assert!(r.died && r.pid as u32 == child.id(), "{r:?}");
        assert_dies(&mut child);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Con nuestro protocolo pero lanzado por otro binario que existe (acá perl; en la vida real la
    /// app instalada mientras corre un `cargo run`): no se le habla y **no se lo mata** al abrir
    /// (estaría sirviendo a otra ventana abierta); solo `daemon stop` lo cierra.
    #[test]
    fn daemon_from_another_binary_is_left_alone() {
        let dir = tmp_dir("other");
        let Some(mut child) = fake_daemon(&dir, proto::VERSION) else {
            eprintln!("sin perl: se salta");
            return;
        };
        let probe = remote::probe(&dir).unwrap();
        match &probe {
            remote::Probe::Foreign { exe, .. } => assert!(exe.as_ref().is_some_and(|e| e.to_string_lossy().contains("perl"))),
            _ => panic!("no lo vio como de otro binario"),
        }
        assert!(!probe.retirable());
        assert!(matches!(remote::connect(&dir), Err(e) if e.kind() == std::io::ErrorKind::Unsupported));
        // No es «no hay daemon»: no se lanza otro encima.
        assert!(matches!(remote::request(&dir, &Frame::List), Err(e) if e.kind() != std::io::ErrorKind::NotFound));
        // Al abrir otra app: se lo deja vivo.
        assert!(matches!(retire_in(&dir, false), Stranger::Left { .. }));
        std::thread::sleep(Duration::from_millis(300));
        assert!(child.try_wait().unwrap().is_none(), "el segundo binario mató al daemon del primero");
        // `daemon stop` (a pedido) sí lo cierra.
        let Stranger::Retired(r) = retire_in(&dir, true) else { panic!("stop no lo cerró") };
        assert!(r.died, "{r:?}");
        assert_dies(&mut child);
        assert!(matches!(retire_in(&dir, true), Stranger::None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Cuándo se retira al abrir: otra versión siempre; otro binario solo si ya no existe en disco.
    /// Y nunca un pid que no se pueda señalar (0 es «todo mi grupo»).
    #[test]
    fn retire_policy() {
        use remote::Probe;
        assert!(Probe::Incompatible { pid: 4242, reason: String::new() }.retirable());
        assert!(Probe::Foreign { pid: 4242, exe: Some("/no/existe/nictalope".into()) }.retirable());
        assert!(!Probe::Foreign { pid: 4242, exe: Some(std::env::current_exe().unwrap()) }.retirable());
        assert!(!Probe::Foreign { pid: 4242, exe: None }.retirable());
        assert!(Probe::Foreign { pid: 0, exe: None }.stranger().is_none());
        assert!(Probe::Incompatible { pid: 0, reason: String::new() }.stranger().is_none());
        assert!(Probe::Incompatible { pid: 1, reason: String::new() }.stranger().is_none());
        assert!(Probe::Incompatible { pid: std::process::id() as i32, reason: String::new() }.stranger().is_none());
        assert!(Probe::Incompatible { pid: 4242, reason: String::new() }.stranger().is_some());
    }

    /// `Stop` no vuelve hasta que lo que ignora SIGHUP murió con SIGKILL.
    #[test]
    fn stop_waits_for_the_kill() {
        let dir = tmp_dir("stop");
        let h = start(&dir);
        let mut p = RemotePty::spawn(&dir, spec("trap '' HUP; echo listo; exec sleep 600")).unwrap();
        read_until(&mut p, "listo", 5);
        let pid = p.pid() as i32;
        std::thread::sleep(Duration::from_millis(100));
        let t = Instant::now();
        assert!(matches!(remote::request(&dir, &Frame::Stop), Ok(Frame::Ok)));
        assert!(t.elapsed() >= Duration::from_secs(2), "no esperó la escalada");
        assert_ne!(unsafe { libc::kill(pid, 0) }, 0, "el sleep sigue vivo después de Stop");
        drop(p);
        done(&dir, h);
    }

    /// Lo que el daemon tiene abierto sin CLOEXEC no llega a los procesos de los paneles.
    #[test]
    fn panes_inherit_no_descriptors() {
        let dir = tmp_dir("fds");
        let h = start(&dir);
        // Un descriptor sin CLOEXEC en el proceso del daemon (acá, el de los tests).
        let leaked = unsafe { libc::dup2(1, 213) };
        assert_eq!(leaked, 213);
        let mut p = RemotePty::spawn(&dir, spec("ls /dev/fd; echo FIN")).unwrap();
        let out = read_until(&mut p, "FIN", 5);
        unsafe { libc::close(213) };
        assert!(!out.split_whitespace().any(|w| w == "213"), "{out:?}");
        kill_in(&dir, p.id());
        drop(p);
        done(&dir, h);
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

    /// Con la cola llena el panel espera a la app (como una terminal lenta) y no se pierde nada.
    #[test]
    fn full_queue_waits_instead_of_cutting() {
        let dir = tmp_dir("wait");
        let h = start_with(&dir, 64 << 10, Duration::from_secs(10));
        let mut a = RemotePty::spawn(&dir, spec("head -c 2000000 /dev/zero | tr '\\0' x; echo; echo FIN-A")).unwrap();
        std::thread::sleep(Duration::from_millis(800));
        let seen = read_until(&mut a, "FIN-A", 30);
        assert!(!seen.contains("\x1bc"), "hubo reconexión");
        assert_eq!(seen.matches('x').count(), 2_000_000);
        kill_in(&dir, a.id());
        drop(a);
        done(&dir, h);
    }

    /// Una app que no lee no frena a los demás paneles; si no lee nada por `stall_cut`, el daemon
    /// la suelta sin matar el proceso, ella se reconecta sola (pantalla borrada y repetida) y lo
    /// que se teclea después llega.
    #[test]
    fn slow_client_is_dropped_and_reconnects() {
        let dir = tmp_dir("slow");
        let cuts: Arc<std::sync::atomic::AtomicUsize> = Default::default();
        let h = start_counting(&dir, 256 << 10, Duration::from_millis(300), cuts.clone());
        let mut a = RemotePty::spawn(&dir, spec("head -c 4000000 /dev/zero | tr '\\0' x; echo; echo FIN-A; exec cat")).unwrap();
        let mut b = RemotePty::spawn(&dir, spec("exec cat")).unwrap();
        // `a` no se lee: su cola se llena y, pasado `stall_cut`, el daemon la suelta. Se espera a
        // que lo haga (no un tiempo fijo: en una máquina lenta, o bajo Rosetta, llenar la cola
        // tarda más). Mientras tanto `b` sigue respondiendo.
        let until = Instant::now() + Duration::from_secs(30);
        while cuts.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            assert!(Instant::now() < until, "el daemon nunca soltó a la app que no lee");
            std::thread::sleep(Duration::from_millis(20));
        }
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
