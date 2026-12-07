//! El daemon (`nictalope daemon run`): dueño de los PTY, un hilo por panel y dos por conexión.
//!
//! - Cada panel tiene su lector bloqueante sobre el maestro del PTY: lo que llega se guarda en su
//!   [`Ring`] y, si hay una app conectada, se encola para ella. Cada app tiene su hilo escritor, y
//!   nada se escribe con el candado del panel tomado: una app lenta no frena a los demás paneles.
//!   Si la cola de una app pasa de `queue_limit`, el lector de **ese** panel deja de leer (el
//!   proceso se frena, como con una terminal lenta) hasta que la app se ponga al día; solo si no
//!   lee nada por `stall_cut` se la desconecta (el proceso sigue; la app se reconecta y recibe la
//!   pantalla de nuevo).
//! - El lector de un panel nuevo no empieza hasta que la app que lo abrió quedó registrada: así
//!   todo lo que escribe el proceso le llega como salida nueva. Si lo leyera antes, iría solo al
//!   [`Ring`], y abrir un panel no repite nada (la repetición, además, descarta las consultas que
//!   el shell manda al arrancar y espera que se contesten).
//! - Los procesos se lanzan acá mismo (`openpty` + `setsid` + `TIOCSCTTY`), no con el `Pty` de
//!   alacritty: así el daemon es el único que cosecha a cada hijo y nunca manda una señal a un pid
//!   ya cosechado (que podría ser de otro proceso).
//! - Un hilo de mantenimiento, cada [`TICK`]: ve qué procesos terminaron, avisa el grupo en primer
//!   plano cuando cambia, olvida los paneles terminados que nadie reclamó y apaga el daemon cuando
//!   no queda nada.
//! - Al saludo (`Hello`, congelado entre versiones) contesta a cualquier proceso del mismo
//!   usuario, para que otro nictalope lo reconozca y lo pueda retirar; para todo lo demás pide
//!   este mismo ejecutable y la clave del daemon (ver `peer.rs` y «Seguridad» en daemon.rs, que
//!   explica por qué eso no es una barrera contra procesos del mismo usuario).
//! - Los hijos no heredan nada: antes del `exec` se marcan con CLOEXEC todos los descriptores
//!   desde el 3 (en macOS `accept` y `UnixStream::pair` no son atómicos con CLOEXEC).

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::peer;
use super::proto::{self, Frame, SessionInfo, Size, SpawnSpec};
use super::ring::Ring;

/// Cada cuánto se revisan procesos terminados, primer plano y si el daemon sobra.
const TICK: Duration = Duration::from_millis(200);
/// Un panel terminado que nadie volvió a abrir se olvida después de esto.
const EXITED_KEEP: Duration = Duration::from_secs(3600);
/// Margen para que la última salida llegue antes que el aviso de que el proceso terminó.
const EXIT_GRACE: Duration = Duration::from_millis(500);

pub struct Options {
    /// Carpeta del socket, la clave y el candado (ver `super::dir`).
    pub dir: PathBuf,
    /// Bytes de salida que se guardan por panel.
    pub buffer: usize,
    /// Sin paneles ni conexiones por este tiempo, el daemon termina.
    pub linger: Duration,
    /// Bytes encolados para una app; pasado esto el lector del panel espera a que lea.
    pub queue_limit: usize,
    /// Una app que no lee nada en este tiempo (con la cola llena) se desconecta.
    pub stall_cut: Duration,
    /// Cuántas apps se desconectaron por no leer (para observarlo en los tests sin depender de
    /// cuánto tarda la máquina en llenar la cola).
    pub stall_cuts: Arc<AtomicUsize>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Una app conectada a un panel: su cola y el socket (para cortarla).
struct Client {
    conn: u64,
    tx: Sender<Vec<u8>>,
    queued: Arc<AtomicUsize>,
    /// El hilo escritor terminó (la app se fue): la cola ya no baja.
    dead: Arc<AtomicBool>,
    stream: UnixStream,
}

impl Client {
    fn new(conn: u64, stream: &UnixStream) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let queued = Arc::new(AtomicUsize::new(0));
        let dead = Arc::new(AtomicBool::new(false));
        let mut out = stream.try_clone()?;
        let (q, d) = (queued.clone(), dead.clone());
        std::thread::Builder::new().name("nictalope-daemon-out".into()).spawn(move || {
            for bytes in rx {
                q.fetch_sub(bytes.len(), Ordering::SeqCst);
                if out.write_all(&bytes).is_err() {
                    break;
                }
            }
            d.store(true, Ordering::SeqCst);
            let _ = out.shutdown(std::net::Shutdown::Write);
        })?;
        Ok(Self { conn, tx, queued, dead, stream: stream.try_clone()? })
    }

    /// Encola sin bloquear.
    fn push(&self, bytes: Vec<u8>) {
        self.queued.fetch_add(bytes.len(), Ordering::SeqCst);
        let _ = self.tx.send(bytes);
    }

    /// ¿Entra `n` sin pasar el tope?
    fn fits(&self, n: usize, limit: usize) -> bool {
        self.queued.load(Ordering::SeqCst) + n <= limit
    }

    /// Corta solo la escritura: la app ve el fin y se reconecta, y lo que ya tecleó (en camino
    /// hacia acá) se sigue leyendo.
    fn cut(&self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Write);
    }
}

struct SessState {
    ring: Ring,
    client: Option<Client>,
    /// `Some` cuando el proceso terminó y ya se avisó (estado crudo de `waitpid`, si se supo).
    exit: Option<Option<i32>>,
    /// Cuándo se vio terminar el proceso (antes de avisarlo).
    exited_at: Option<(Instant, Option<i32>)>,
    fg: u32,
    detached_at: Instant,
}

impl SessState {
    /// Manda un marco chico (primer plano, fin) a la app conectada.
    fn send(&mut self, f: &Frame) {
        if let Some(c) = &self.client {
            c.push(f.encode());
        }
    }

    fn send_raw(&mut self, bytes: Vec<u8>) {
        if let Some(c) = &self.client {
            c.push(bytes);
        }
    }

    fn drop_client(&mut self) {
        if let Some(c) = self.client.take() {
            c.cut();
            self.detached_at = Instant::now();
        }
    }
}

/// El proceso de un panel y, cuando terminó, cómo.
struct ChildState {
    child: Child,
    status: Option<ExitStatus>,
}

struct Session {
    id: u64,
    pid: u32,
    /// Clave del panel: sin ella no se reconecta (va en state.json, no en el entorno).
    key: String,
    label: String,
    created: u64,
    /// Maestro del PTY en modo bloqueante: escribir, `TIOCSWINSZ` y `tcgetpgrp`.
    master: File,
    child: Mutex<ChildState>,
    state: Mutex<SessState>,
    reader_done: AtomicBool,
    /// El lector espera a que la app lea (el fin del proceso no se avisa antes que esa salida).
    stalled: AtomicBool,
}

impl Session {
    fn state(&self) -> MutexGuard<'_, SessState> {
        lock(&self.state)
    }

    fn resize(&self, s: Size) {
        if s.cols == 0 || s.rows == 0 {
            return;
        }
        let win = libc::winsize {
            ws_row: s.rows,
            ws_col: s.cols,
            ws_xpixel: s.cols.saturating_mul(s.cell_w),
            ws_ypixel: s.rows.saturating_mul(s.cell_h),
        };
        // Un error acá (el proceso ya cerró su lado) no puede tumbar el daemon.
        unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &win as *const _) };
    }

    fn foreground(&self) -> u32 {
        let pgid = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        if pgid > 0 { pgid as u32 } else { 0 }
    }

    fn info(&self) -> SessionInfo {
        let st = self.state();
        SessionInfo {
            id: self.id,
            pid: self.pid,
            label: self.label.clone(),
            attached: st.client.is_some(),
            exited: st.exit.is_some() || st.exited_at.is_some(),
            created: self.created,
        }
    }

    /// ¿Terminó? Lo cosecha una sola vez, siempre acá.
    fn reap(&self) -> Option<ExitStatus> {
        let mut c = lock(&self.child);
        if c.status.is_none()
            && let Ok(Some(s)) = c.child.try_wait()
        {
            c.status = Some(s);
        }
        c.status
    }

    /// Manda `sig` al shell y a lo que esté en primer plano **ahora** (se relee cada vez), solo
    /// mientras no se cosechó: después el pid puede ser de otro proceso.
    fn signal(&self, sig: i32) {
        let fg = self.foreground() as i32;
        let c = lock(&self.child);
        if c.status.is_none() {
            unsafe { libc::kill(self.pid as i32, sig) };
            // Al grupo entero (si es el del shell, también le llega a lo que este lanzó).
            if fg > 0 {
                unsafe { libc::kill(-fg, sig) };
            }
        }
    }

    /// Como la app sin daemon: SIGHUP; SIGKILL si a los 2 s sigue. Devuelve el hilo que espera
    /// la escalada (`Stop` lo espera antes de terminar el daemon).
    fn kill(self: &Arc<Self>) -> Option<std::thread::JoinHandle<()>> {
        self.state().drop_client();
        if self.reap().is_some() {
            return None;
        }
        self.signal(libc::SIGHUP);
        let s = self.clone();
        Some(std::thread::spawn(move || {
            let wait = |secs: u64| {
                let until = Instant::now() + Duration::from_secs(secs);
                while s.reap().is_none() && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(20));
                }
            };
            wait(2);
            if s.reap().is_none() {
                s.signal(libc::SIGKILL);
                wait(5);
            }
        }))
    }
}

struct Shared {
    opts: Options,
    key: String,
    exe: PathBuf,
    sessions: Mutex<HashMap<u64, Arc<Session>>>,
    conns: AtomicUsize,
    next_conn: AtomicU64,
    last_busy: Mutex<Instant>,
    stop: AtomicBool,
}

impl Shared {
    fn sessions(&self) -> MutexGuard<'_, HashMap<u64, Arc<Session>>> {
        lock(&self.sessions)
    }

    fn touch(&self) {
        *lock(&self.last_busy) = Instant::now();
    }

    fn get(&self, id: u64) -> Option<Arc<Session>> {
        self.sessions().get(&id).cloned()
    }

    fn remove(&self, id: u64) -> Option<Arc<Session>> {
        self.sessions().remove(&id)
    }
}

/// Id que no se repite entre ejecuciones del daemon. Cabe en un número de JSON sin perder precisión.
fn new_id() -> u64 {
    (uuid::Uuid::new_v4().as_u64_pair().0 & ((1 << 53) - 1)).max(1)
}

/// Corre el daemon hasta que sobre (o hasta `Stop`). Si ya hay otro con el candado, vuelve enseguida.
pub fn run(opts: Options) -> io::Result<()> {
    let dir = super::prepare_dir(&opts.dir)?;
    let Some(_lock) = super::try_lock(&dir.join(super::LOCK))? else {
        return Ok(());
    };
    let key = peer::new_key();
    peer::write_key(&dir.join(super::KEY), &key)?;
    let sock = dir.join(super::SOCKET);
    let _ = std::fs::remove_file(&sock);
    let listener = UnixListener::bind(&sock)?;
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600))?;
    }
    // Sin terminal de control no llega SIGHUP, pero por las dudas (p. ej. `daemon run` a mano).
    unsafe { libc::signal(libc::SIGHUP, libc::SIG_IGN) };
    let shared = Arc::new(Shared {
        opts,
        key,
        exe: peer::own_exe()?,
        sessions: Mutex::default(),
        conns: AtomicUsize::new(0),
        next_conn: AtomicU64::new(1),
        last_busy: Mutex::new(Instant::now()),
        stop: AtomicBool::new(false),
    });
    {
        let shared = shared.clone();
        let sock = sock.clone();
        std::thread::Builder::new().name("nictalope-daemon-tick".into()).spawn(move || maintenance(&shared, &sock))?;
    }
    for conn in listener.incoming() {
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        let stream = match conn {
            Ok(s) => s,
            Err(_) => {
                // Sin descriptores libres (EMFILE) o algo pasajero: no girar al 100 %.
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
        };
        let shared = shared.clone();
        shared.conns.fetch_add(1, Ordering::SeqCst);
        shared.touch();
        let _ = std::thread::Builder::new().name("nictalope-daemon-conn".into()).spawn(move || {
            // Que la otra punta se vaya a la mitad (un sondeo, una app que se cierra) no es noticia.
            if let Err(e) = serve(&shared, stream)
                && !matches!(e.kind(), io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset | io::ErrorKind::UnexpectedEof)
            {
                eprintln!("nictalope daemon: conexión: {e}");
            }
            shared.conns.fetch_sub(1, Ordering::SeqCst);
            shared.touch();
        });
    }
    let _ = std::fs::remove_file(&sock);
    let _ = std::fs::remove_file(dir.join(super::KEY));
    Ok(())
}

fn maintenance(shared: &Arc<Shared>, sock: &std::path::Path) {
    loop {
        std::thread::sleep(TICK);
        let list: Vec<Arc<Session>> = shared.sessions().values().cloned().collect();
        for s in &list {
            check(s);
        }
        // Terminados que nadie volvió a abrir.
        for s in &list {
            let st = s.state();
            if st.exit.is_some() && st.client.is_none() && st.detached_at.elapsed() > EXITED_KEEP {
                drop(st);
                shared.remove(s.id);
            }
        }
        if !list.is_empty() {
            shared.touch();
        }
        let idle = shared.sessions().is_empty()
            && shared.conns.load(Ordering::SeqCst) == 0
            && lock(&shared.last_busy).elapsed() > shared.opts.linger;
        if idle || shared.stop.load(Ordering::SeqCst) {
            shared.stop.store(true, Ordering::SeqCst);
            // Despierta al `accept` para que vea que hay que terminar.
            let _ = UnixStream::connect(sock);
            return;
        }
    }
}

/// Fin del proceso y primer plano de un panel.
fn check(s: &Session) {
    let status = s.reap();
    let fg = s.foreground();
    let mut st = s.state();
    if let Some(status) = status
        && st.exited_at.is_none()
    {
        st.exited_at = Some((Instant::now(), Some(status.into_raw())));
    }
    if st.exit.is_none()
        && let Some((at, status)) = st.exited_at
        && !s.stalled.load(Ordering::SeqCst)
        && (s.reader_done.load(Ordering::SeqCst) || at.elapsed() > EXIT_GRACE)
    {
        st.exit = Some(status);
        st.send(&Frame::Exit { status });
    }
    if st.exit.is_none() && fg != st.fg {
        st.fg = fg;
        st.send(&Frame::Foreground { pgid: fg });
    }
}

/// Un solo lanzamiento a la vez: en macOS el CLOEXEC del PTY se pone después de abrirlo, y otro
/// hijo lanzado en ese momento heredaría el maestro de este panel.
static SPAWN: Mutex<()> = Mutex::new(());

/// Lanza el proceso de un panel en un PTY nuevo (lo que hace `tty::new` de alacritty, con el
/// entorno exacto de la app).
fn spawn_child(spec: &SpawnSpec) -> io::Result<(Child, File)> {
    let _one = lock(&SPAWN);
    let ws = rustix_openpty::rustix::termios::Winsize {
        ws_row: spec.size.rows.max(1),
        ws_col: spec.size.cols.max(2),
        ws_xpixel: spec.size.cols.saturating_mul(spec.size.cell_w),
        ws_ypixel: spec.size.rows.saturating_mul(spec.size.cell_h),
    };
    let pty = rustix_openpty::openpty(None, Some(&ws))?;
    let (master, slave) = (File::from(pty.controller), File::from(pty.user));
    // UTF-8 en la disciplina de línea (el borrado de una tilde borra el carácter entero).
    unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(master.as_raw_fd(), &mut t) == 0 {
            t.c_iflag |= libc::IUTF8;
            libc::tcsetattr(master.as_raw_fd(), libc::TCSANOW, &t);
        }
    }
    let mut cmd = Command::new(&spec.program);
    let id = spec.window_id.to_string();
    // El entorno es exactamente el de la app (más el del panel): nada heredado del daemon.
    cmd.args(&spec.args)
        .env_clear()
        .envs(&spec.env)
        .env("ALACRITTY_WINDOW_ID", &id)
        .env("WINDOWID", &id)
        .env_remove("XDG_ACTIVATION_TOKEN")
        .env_remove("DESKTOP_STARTUP_ID")
        .stdin(slave.try_clone()?)
        .stdout(slave.try_clone()?)
        .stderr(slave);
    let max_fd = super::max_fd();
    let cwd = spec.cwd.as_ref().and_then(|p| {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::CString::new(p.as_os_str().as_bytes()).ok()
    });
    unsafe {
        cmd.pre_exec(move || {
            // Sesión propia con el PTY como terminal de control (la entrada ya es el esclavo).
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            if libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            // Una carpeta que ya no existe no impide abrir el shell.
            if let Some(cwd) = &cwd {
                libc::chdir(cwd.as_ptr());
            }
            // Nada de lo que tenga abierto el daemon (sockets de otras apps, maestros de otros
            // paneles) llega al proceso.
            super::cloexec_from(3, max_fd);
            // El daemon ignora SIGHUP: el hijo vuelve a lo normal.
            for sig in [libc::SIGCHLD, libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM, libc::SIGALRM, libc::SIGPIPE] {
                libc::signal(sig, libc::SIG_DFL);
            }
            Ok(())
        });
    }
    let child = cmd.spawn().map_err(|e| io::Error::new(e.kind(), format!("no se pudo abrir {}: {e}", spec.program)))?;
    Ok((child, master))
}

/// Abre el panel. Su lector espera hasta que se suelte el `Sender` devuelto (ver `stream_session`).
fn spawn_session(shared: &Arc<Shared>, spec: SpawnSpec) -> io::Result<(Arc<Session>, Sender<()>)> {
    let id = new_id();
    let (child, master) = spawn_child(&spec)?;
    let pid = child.id();
    let mut reader = master.try_clone()?;
    let session = Arc::new(Session {
        id,
        pid,
        key: peer::new_key(),
        label: spec.label,
        created: crate::record::unix_now(),
        master,
        child: Mutex::new(ChildState { child, status: None }),
        state: Mutex::new(SessState {
            ring: Ring::new(shared.opts.buffer),
            client: None,
            exit: None,
            exited_at: None,
            fg: 0,
            detached_at: Instant::now(),
        }),
        reader_done: AtomicBool::new(false),
        stalled: AtomicBool::new(false),
    });
    let s = session.clone();
    let (limit, stall_cut, cuts) = (shared.opts.queue_limit, shared.opts.stall_cut, shared.opts.stall_cuts.clone());
    let (go, wait) = mpsc::channel::<()>();
    std::thread::Builder::new().name("nictalope-daemon-pty".into()).spawn(move || {
        // Vuelve cuando se suelta `go`: la app ya está registrada (o no se pudo registrar).
        let _ = wait.recv();
        let mut buf = vec![0u8; proto::CHUNK];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => forward(&s, &buf[..n], limit, stall_cut, &cuts),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                // EIO: se cerró el lado del proceso.
                Err(_) => break,
            }
        }
        s.reader_done.store(true, Ordering::SeqCst);
    })?;
    shared.sessions().insert(id, session.clone());
    Ok((session, go))
}

/// Guarda la salida y se la pasa a la app conectada. Con su cola llena espera (sin el candado y
/// sin leer más del PTY) a que la app lea; si en `stall_cut` no lee nada, se la desconecta.
fn forward(s: &Session, bytes: &[u8], limit: usize, stall_cut: Duration, cuts: &AtomicUsize) {
    let frame = Frame::Data(bytes.to_vec()).encode();
    let (conn, queued, dead) = {
        let mut st = s.state();
        st.ring.push(bytes);
        let Some(c) = &st.client else { return };
        if c.fits(frame.len(), limit) {
            c.push(frame);
            return;
        }
        (c.conn, c.queued.clone(), c.dead.clone())
    };
    s.stalled.store(true, Ordering::SeqCst);
    let mut last = queued.load(Ordering::SeqCst);
    let mut progress = Instant::now();
    let ok = loop {
        std::thread::sleep(Duration::from_millis(5));
        // La app se fue (o la reemplazó otra): no hay a quién esperar.
        if dead.load(Ordering::SeqCst) || !s.state().client.as_ref().is_some_and(|c| c.conn == conn) {
            break false;
        }
        let q = queued.load(Ordering::SeqCst);
        if q < last {
            last = q;
            progress = Instant::now();
        }
        if q + frame.len() <= limit {
            break true;
        }
        if progress.elapsed() > stall_cut {
            break false;
        }
    };
    let mut st = s.state();
    // Si mientras tanto se conectó otra app, ya recibió esto en la repetición.
    if st.client.as_ref().is_some_and(|c| c.conn == conn) {
        if ok {
            st.send_raw(frame);
        } else {
            st.drop_client();
            cuts.fetch_add(1, Ordering::SeqCst);
        }
    }
    s.stalled.store(false, Ordering::SeqCst);
}

/// Atiende una conexión: quién es, saludo, clave, un pedido y, si es un panel, su tráfico.
fn serve(shared: &Arc<Shared>, mut stream: UnixStream) -> io::Result<()> {
    // El saludo se contesta a cualquier proceso del mismo usuario (así otro nictalope reconoce a
    // este daemon y lo puede retirar); lo demás, solo a este mismo ejecutable.
    peer::same_user(&stream)?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    match proto::read_frame(&mut stream)? {
        Some(Frame::Hello { version }) if version == proto::VERSION => {}
        Some(Frame::Hello { version }) => {
            let msg = format!("versión del protocolo {version}; este daemon habla la {}", proto::VERSION);
            proto::write_frame(&mut stream, &Frame::Error(msg))?;
            return Ok(());
        }
        _ => return Ok(()),
    }
    proto::write_frame(&mut stream, &Frame::Welcome { version: proto::VERSION, pid: std::process::id() })?;
    peer::check(&stream, &shared.exe)?;
    match proto::read_frame(&mut stream)? {
        Some(Frame::Auth { key }) if peer::same_key(&key, &shared.key) => {}
        _ => {
            proto::write_frame(&mut stream, &Frame::Error("clave del daemon incorrecta".into()))?;
            return Ok(());
        }
    }
    let Some(req) = proto::read_frame(&mut stream)? else { return Ok(()) };
    match req {
        Frame::List => {
            let mut list: Vec<SessionInfo> = shared.sessions().values().map(|s| s.info()).collect();
            list.sort_by_key(|s| (s.created, s.id));
            proto::write_frame(&mut stream, &Frame::Sessions(list))
        }
        Frame::Kill { id } => {
            if let Some(s) = shared.remove(id) {
                s.kill();
            }
            proto::write_frame(&mut stream, &Frame::Ok)
        }
        Frame::Stop => {
            let all: Vec<_> = shared.sessions().drain().map(|(_, s)| s).collect();
            // Se espera la escalada a SIGKILL: el daemon no se va dejando procesos atrás.
            let waits: Vec<_> = all.iter().filter_map(|s| s.kill()).collect();
            for w in waits {
                let _ = w.join();
            }
            shared.stop.store(true, Ordering::SeqCst);
            proto::write_frame(&mut stream, &Frame::Ok)
        }
        Frame::Spawn(spec) => {
            let size = spec.size;
            match spawn_session(shared, spec) {
                Ok((s, go)) => stream_session(shared, &s, stream, size, Some(go)),
                Err(e) => proto::write_frame(&mut stream, &Frame::Error(e.to_string())),
            }
        }
        Frame::Attach { id, key, size } => match shared.get(id).filter(|s| peer::same_key(&key, &s.key)) {
            Some(s) => stream_session(shared, &s, stream, size, None),
            None => proto::write_frame(&mut stream, &Frame::Error("no existe".into())),
        },
        _ => Ok(()),
    }
}

/// La conexión pasa a ser el canal del panel hasta que alguna punta cierre. Con `go` (el panel se
/// acaba de abrir) no hay nada que repetir: se suelta una vez registrada la app, para que el
/// lector del PTY recién ahí empiece. Sin `go` (reconexión), primero llega la pantalla.
fn stream_session(
    shared: &Arc<Shared>,
    s: &Arc<Session>,
    mut stream: UnixStream,
    size: Size,
    go: Option<Sender<()>>,
) -> io::Result<()> {
    let conn = shared.next_conn.fetch_add(1, Ordering::SeqCst);
    // Sin tiempos: la app puede no teclear nada por horas, y la escritura va por su hilo.
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(None)?;
    {
        let mut st = s.state();
        if st.client.is_some() {
            return proto::write_frame(&mut stream, &Frame::Error("ya hay otra ventana conectada".into()));
        }
        let client = Client::new(conn, &stream)?;
        // Todo esto entra a la cola antes que cualquier salida nueva (el candado está tomado).
        client.push(Frame::Ready { id: s.id, pid: s.pid, key: s.key.clone() }.encode());
        if go.is_none() {
            for chunk in st.ring.snapshot().chunks(proto::CHUNK) {
                client.push(Frame::Replay(chunk.to_vec()).encode());
            }
        }
        client.push(Frame::ReplayEnd.encode());
        if st.fg != 0 {
            client.push(Frame::Foreground { pgid: st.fg }.encode());
        }
        if let Some(status) = st.exit {
            client.push(Frame::Exit { status }.encode());
        }
        st.client = Some(client);
    }
    drop(go);
    // El tamaño de la ventana nueva: los programas a pantalla completa se redibujan con él.
    s.resize(size);
    let mut master = &s.master;
    loop {
        match proto::read_frame(&mut stream) {
            Ok(Some(Frame::Input(bytes))) => {
                if master.write_all(&bytes).is_err() {
                    break;
                }
            }
            Ok(Some(Frame::Resize(size))) => s.resize(size),
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => break,
        }
    }
    let mut st = s.state();
    if st.client.as_ref().is_some_and(|c| c.conn == conn) {
        st.client = None;
        st.detached_at = Instant::now();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared() -> Arc<Shared> {
        Arc::new(Shared {
            opts: Options {
                dir: PathBuf::new(),
                buffer: 1 << 16,
                linger: Duration::from_secs(1),
                queue_limit: 1 << 20,
                stall_cut: Duration::from_secs(10),
                stall_cuts: Default::default(),
            },
            key: String::new(),
            exe: PathBuf::new(),
            sessions: Mutex::default(),
            conns: AtomicUsize::new(0),
            next_conn: AtomicU64::new(1),
            last_busy: Mutex::new(Instant::now()),
            stop: AtomicBool::new(false),
        })
    }

    /// Lo que un panel recién abierto escribe antes de que su app quede registrada le llega igual,
    /// como salida nueva (la repetición descarta consultas y campanas). En CI se perdía el `echo`
    /// de un test cuando el lector del PTY lo leía antes de eso.
    #[test]
    fn first_output_reaches_the_app_that_opened_the_pane() {
        let shared = shared();
        let size = Size { cols: 80, rows: 24, cell_w: 8, cell_h: 16 };
        let spec = SpawnSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "echo listo; read x".into()],
            cwd: None,
            env: std::env::vars().collect(),
            size,
            window_id: 1,
            label: String::new(),
        };
        let (s, go) = spawn_session(&shared, spec).unwrap();
        // La carrera, con la ventana bien abierta: el proceso escribe antes del registro.
        std::thread::sleep(Duration::from_millis(300));
        let (ours, mut app) = UnixStream::pair().unwrap();
        let (sh, ss) = (shared.clone(), s.clone());
        std::thread::spawn(move || stream_session(&sh, &ss, ours, size, Some(go)));
        app.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut out = Vec::new();
        while !String::from_utf8_lossy(&out).contains("listo") {
            match proto::read_frame(&mut app) {
                Ok(Some(Frame::Data(b))) => out.extend(b),
                Ok(Some(Frame::Replay(_))) => panic!("llegó como repetición, no como salida"),
                Ok(Some(_)) => {}
                r => panic!("no llegó \"listo\" ({r:?}); llegó {:?}", String::from_utf8_lossy(&out)),
            }
        }
        if let Some(w) = s.kill() {
            w.join().unwrap();
        }
    }
}
