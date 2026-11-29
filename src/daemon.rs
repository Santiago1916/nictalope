//! Daemon dueño de los PTY (`[daemon] enabled = true`, apagado por defecto; macOS y Linux).
//!
//! Con el daemon, cerrar la ventana no mata los procesos de los paneles: siguen corriendo y, al
//! reabrir nictalope, cada panel vuelve a su lugar del layout con lo último de su pantalla.
//!
//! ## Decisiones
//!
//! - **Mismo binario** (`nictalope daemon run`), lanzado por la app la primera vez que lo necesita
//!   como hijo desacoplado (`setsid`, sin terminal ni entrada/salida heredadas: no recibe el SIGHUP
//!   de la ventana ni de la terminal desde donde se abrió la app). No se instala un LaunchAgent: el
//!   daemon solo tiene sentido mientras viva la sesión del usuario (al cerrarla mueren también los
//!   procesos de los paneles), y así no queda nada instalado fuera de la carpeta de datos.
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
//!   entrada, y cerrarlo es desconectarse. Protocolo versionado en `proto.rs`.
//! - **Seguridad.** Socket Unix (sin TCP) en `<datos>/daemon/sock`, la carpeta en 0700 y el socket
//!   en 0600, y en las dos puntas se verifica el uid del par (`getpeereid` / `SO_PEERCRED`): quien
//!   habla con el daemon tiene un shell.
//! - **Ciclo de vida.** Cerrar un panel desde la app lo mata (SIGHUP, como sin daemon; SIGKILL si a
//!   los 2 s sigue). Cerrar la ventana, o que la app se caiga, solo desconecta. El estado guardado
//!   (`state.json`) recuerda el id de cada panel en el daemon; si al reabrir ya no está, el panel se
//!   restaura como siempre (cwd y `claude --resume`). Los paneles del daemon que ningún estado
//!   reclama al abrir la app (p. ej. con la restauración apagada) se cierran. El daemon termina solo
//!   cuando no le quedan paneles ni conexiones por `linger_secs`.
//! - **Windows queda como hoy**: sin ConPTY desacoplable ni sockets Unix de por medio, `[daemon]` se
//!   ignora y los paneles corren dentro de la app.
//!
//! ## Límites conocidos
//!
//! - Los procesos que ya corrían conservan el entorno con que nacieron: el token de los hooks y de
//!   la API (`NICTALOPE_HOOK_TOKEN`, `NICTALOPE_HOOK_ADDR`) es de la ventana anterior, así que los
//!   avisos exactos de un agente que siguió vivo no llegan a la ventana nueva hasta que se reabra
//!   el agente (el estado por la salida del panel sí funciona).
//! - Si el binario se actualiza, el daemon viejo sigue corriendo; si su protocolo no coincide, la
//!   app abre los paneles nuevos sin daemon (`nictalope daemon stop` lo cierra).

// En Windows el daemon no corre: el protocolo y el búfer se compilan (y se prueban) igual.
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

use std::path::{Path, PathBuf};

use serde::Deserialize;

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

/// Nombre del socket y del candado dentro de la carpeta del daemon.
const SOCKET: &str = "sock";
const LOCK: &str = "lock";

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

/// Carpeta del socket: `<datos>/daemon` (respeta `NICTALOPE_DATA_DIR`).
pub fn dir() -> PathBuf {
    crate::config::data_dir().join("daemon")
}

/// Crea la carpeta en 0700 y comprueba que sea tuya y no un enlace (nadie más puede poner ahí un
/// socket falso ni leer el verdadero).
#[cfg(unix)]
fn prepare_dir(dir: &Path) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    std::fs::create_dir_all(dir)?;
    let meta = std::fs::symlink_metadata(dir)?;
    let me = unsafe { libc::getuid() };
    if !meta.is_dir() || meta.uid() != me {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("{} no es una carpeta tuya", dir.display()),
        ));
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
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(path)?;
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let e = std::io::Error::last_os_error();
        return if e.kind() == std::io::ErrorKind::WouldBlock { Ok(None) } else { Err(e) };
    }
    Ok(Some(f))
}

/// Lanza el daemon si no responde y espera a que atienda (hasta ~3 s).
#[cfg(unix)]
pub fn ensure_running(cfg: &DaemonConfig) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let dir = prepare_dir(&dir())?;
    match remote::connect(&dir) {
        Ok(_) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::Unsupported => return Err(e),
        Err(_) => {}
    }
    // Lo que el daemon tenga para decir (errores de conexión, sobre todo) queda en daemon.log.
    let log = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(dir.join("daemon.log"))
    };
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.args(["daemon", "run", "--buffer-kib", &cfg.buffer_kib.to_string(), "--linger", &cfg.linger_secs.to_string()])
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
            Ok(_) => return Ok(()),
            Err(e) if std::time::Instant::now() > until => return Err(e),
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(30)),
        }
    }
}

/// Abre el proceso de un panel en el daemon (lo lanza si hace falta).
#[cfg(unix)]
pub fn spawn(cfg: &DaemonConfig, spec: SpawnSpec) -> std::io::Result<RemotePty> {
    ensure_running(cfg)?;
    RemotePty::spawn(&dir(), spec)
}

/// Se reconecta a un panel que siguió vivo en el daemon.
#[cfg(unix)]
pub fn attach(id: u64, size: Size) -> std::io::Result<RemotePty> {
    RemotePty::attach(&dir(), id, size)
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

/// Mata el proceso de un panel del daemon.
#[cfg(unix)]
pub fn kill(id: u64) -> bool {
    matches!(remote::request(&dir(), &proto::Frame::Kill { id }), Ok(proto::Frame::Ok))
}

/// Igual, sin frenar a quien lo pide (se usa al cerrar un panel).
#[cfg(unix)]
pub fn kill_in_background(id: u64) {
    let _ = std::thread::Builder::new().name("nictalope-daemon-kill".into()).spawn(move || kill(id));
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
        let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).and_then(|v| v.parse().ok());
        match args.first().map(String::as_str) {
            Some("run") => {
                let cfg = DaemonConfig::default();
                let buffer_kib = flag("--buffer-kib").unwrap_or(cfg.buffer_kib as u64) as u32;
                let opts = server::Options {
                    dir: dir(),
                    buffer: DaemonConfig { buffer_kib, ..cfg.clone() }.buffer_bytes(),
                    linger: std::time::Duration::from_secs(flag("--linger").unwrap_or(cfg.linger_secs)),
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
                let list = list();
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
                Some(id) if kill(id) => 0,
                Some(_) => {
                    eprintln!("nictalope daemon: no se pudo (¿está corriendo?)");
                    1
                }
                None => {
                    eprintln!("uso: nictalope daemon kill <id>");
                    2
                }
            },
            Some("stop") => match remote::request(&dir(), &proto::Frame::Stop) {
                Ok(proto::Frame::Ok) => 0,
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
    use std::io::Read;
    use std::time::{Duration, Instant};

    /// Carpeta corta en /tmp (sun_path es chico y el temp de macOS es largo).
    fn tmp_dir(name: &str) -> PathBuf {
        let d = PathBuf::from(format!("/tmp/nd-{name}-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn start(dir: &Path) -> std::thread::JoinHandle<()> {
        let opts = server::Options { dir: dir.to_path_buf(), buffer: 1 << 20, linger: Duration::from_millis(400) };
        let h = std::thread::spawn(move || server::run(opts).unwrap());
        let until = Instant::now() + Duration::from_secs(5);
        while remote::connect(dir).is_err() {
            assert!(Instant::now() < until, "el daemon no arrancó");
            std::thread::sleep(Duration::from_millis(20));
        }
        h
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

    /// Lee del `RemotePty` (sin bloqueo, como el `EventLoop`) hasta que aparezca `needle`.
    fn read_until(p: &mut RemotePty, needle: &str, secs: u64) -> String {
        let mut out = Vec::new();
        let until = Instant::now() + Duration::from_secs(secs);
        let mut buf = [0u8; 4096];
        while !String::from_utf8_lossy(&out).contains(needle) {
            assert!(Instant::now() < until, "no llegó {needle:?}; llegó {:?}", String::from_utf8_lossy(&out));
            match p.read(&mut buf) {
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(10)),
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

    #[test]
    fn socket_and_folder_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmp_dir("perm");
        let h = start(&dir);
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join(SOCKET)), 0o600);
        // Un segundo daemon sobre la misma carpeta se va solo (el candado es del primero).
        let opts = server::Options { dir: dir.clone(), buffer: 1024, linger: Duration::from_secs(1) };
        server::run(opts).unwrap();
        assert!(remote::connect(&dir).is_ok());
        // Sin paneles ni conexiones, termina solo.
        h.join().unwrap();
        assert!(!dir.join(SOCKET).exists());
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
        h.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ciclo completo con un proceso real: abrir, leer, desconectar (el proceso sigue), reconectar
    /// (llega su pantalla), ver que termina con su código y que el daemon se apaga solo.
    #[test]
    fn spawn_detach_attach_and_exit() {
        let dir = tmp_dir("cycle");
        let h = start(&dir);

        let mut p = RemotePty::spawn(&dir, spec("echo hola; read x; echo \"dijiste $x\"; sleep 1; exit 3")).unwrap();
        let id = p.id();
        assert!(p.pid() > 0);
        read_until(&mut p, "hola", 5);
        // Cerrar la ventana: solo desconecta.
        drop(p);
        std::thread::sleep(Duration::from_millis(100));
        let l = list_in(&dir);
        assert_eq!(l.len(), 1);
        assert!(!l[0].attached && !l[0].exited, "{l:?}");

        // Una segunda ventana no le puede robar el panel a la primera.
        let mut p = RemotePty::attach(&dir, id, Size { cols: 100, rows: 30, cell_w: 8, cell_h: 16 }).unwrap();
        assert!(RemotePty::attach(&dir, id, Size::default()).is_err());
        // La pantalla anterior llega primero.
        read_until(&mut p, "hola", 5);
        use std::io::Write;
        p.write_all(b"nictalope\n").unwrap();
        read_until(&mut p, "dijiste nictalope", 5);
        let status = wait_exit(&mut p, 10).expect("estado de salida");
        assert_eq!(status.code(), Some(3));

        // Un id que no existe no se conecta.
        assert!(RemotePty::attach(&dir, 12345, Size::default()).is_err());
        drop(p);
        // El panel terminado sigue en la lista (para mostrar su pantalla) hasta que se lo mate.
        assert!(list_in(&dir).iter().any(|s| s.id == id && s.exited));
        assert!(matches!(remote::request(&dir, &Frame::Kill { id }), Ok(Frame::Ok)));
        assert!(list_in(&dir).is_empty());
        h.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Pegar mucho en un proceso que no lee su entrada no frena al `EventLoop` (seguiría sin leer la
    /// salida y se trabarían las dos puntas).
    #[test]
    fn big_paste_never_blocks_the_writer() {
        use std::io::Write;
        let dir = tmp_dir("paste");
        let h = start(&dir);
        let mut p = RemotePty::spawn(&dir, spec("echo listo; sleep 2")).unwrap();
        read_until(&mut p, "listo", 5);
        let t = Instant::now();
        p.write_all(&vec![b'x'; 4 << 20]).unwrap();
        assert!(t.elapsed() < Duration::from_secs(1), "la escritura se frenó {:?}", t.elapsed());
        assert!(matches!(remote::request(&dir, &Frame::Kill { id: p.id() }), Ok(Frame::Ok)));
        drop(p);
        h.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// El caso de la épica: `echo hola; sleep 1` termina mientras nadie mira y, al volver, se ve
    /// la salida y el fin. Y matar un panel mata su proceso.
    #[test]
    fn exit_while_detached_and_kill() {
        let dir = tmp_dir("kill");
        let h = start(&dir);
        let p = RemotePty::spawn(&dir, spec("echo hola; sleep 1")).unwrap();
        let id = p.id();
        drop(p);
        std::thread::sleep(Duration::from_millis(1800));
        let mut p = RemotePty::attach(&dir, id, Size { cols: 80, rows: 24, cell_w: 8, cell_h: 16 }).unwrap();
        read_until(&mut p, "hola", 5);
        assert_eq!(wait_exit(&mut p, 5).and_then(|s| s.code()), Some(0));
        drop(p);
        assert!(matches!(remote::request(&dir, &Frame::Kill { id }), Ok(Frame::Ok)));

        let p = RemotePty::spawn(&dir, spec("sleep 600")).unwrap();
        let pid = p.pid() as i32;
        assert_eq!(unsafe { libc::kill(pid, 0) }, 0);
        assert!(matches!(remote::request(&dir, &Frame::Kill { id: p.id() }), Ok(Frame::Ok)));
        let until = Instant::now() + Duration::from_secs(5);
        while unsafe { libc::kill(pid, 0) } == 0 {
            assert!(Instant::now() < until, "sleep 600 sigue vivo");
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(p);
        h.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
