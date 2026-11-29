//! El daemon (`nictalope daemon run`): dueño de los PTY, un hilo por panel y dos por conexión.
//!
//! - Cada panel tiene su lector bloqueante sobre el maestro del PTY: lo que llega se guarda en su
//!   [`Ring`] y, si hay una app conectada, se encola para ella. Encolar no bloquea: cada app tiene
//!   su hilo escritor, así una app lenta nunca frena al proceso ni a los demás paneles. Si la cola
//!   pasa de `queue_limit`, a esa app se la desconecta (el proceso sigue; la app se reconecta y
//!   recibe la pantalla de nuevo).
//! - Los procesos se lanzan acá mismo (`openpty` + `setsid` + `TIOCSCTTY`), no con el `Pty` de
//!   alacritty: así el daemon es el único que cosecha a cada hijo y nunca manda una señal a un pid
//!   ya cosechado (que podría ser de otro proceso).
//! - Un hilo de mantenimiento, cada [`TICK`]: ve qué procesos terminaron, avisa el grupo en primer
//!   plano cuando cambia, olvida los paneles terminados que nadie reclamó y apaga el daemon cuando
//!   no queda nada.
//! - Solo atiende al mismo usuario corriendo este mismo ejecutable, con la clave del daemon (ver
//!   `peer.rs`).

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
    /// Bytes encolados para una app que no lee; pasado esto se la desconecta.
    pub queue_limit: usize,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Una app conectada a un panel: su cola y el socket (para cortarla).
struct Client {
    conn: u64,
    tx: Sender<Vec<u8>>,
    queued: Arc<AtomicUsize>,
    stream: UnixStream,
}

impl Client {
    fn new(conn: u64, stream: &UnixStream) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let queued = Arc::new(AtomicUsize::new(0));
        let mut out = stream.try_clone()?;
        let q = queued.clone();
        std::thread::Builder::new().name("nictalope-daemon-out".into()).spawn(move || {
            for bytes in rx {
                q.fetch_sub(bytes.len(), Ordering::SeqCst);
                if out.write_all(&bytes).is_err() {
                    break;
                }
            }
            let _ = out.shutdown(std::net::Shutdown::Both);
        })?;
        Ok(Self { conn, tx, queued, stream: stream.try_clone()? })
    }

    /// Encola sin bloquear. `false` si la app no da abasto (o se fue).
    fn push(&self, bytes: Vec<u8>, limit: Option<usize>) -> bool {
        let n = bytes.len();
        if limit.is_some_and(|l| self.queued.load(Ordering::SeqCst) + n > l) {
            return false;
        }
        self.queued.fetch_add(n, Ordering::SeqCst);
        self.tx.send(bytes).is_ok()
    }

    fn cut(&self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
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
    /// Manda un marco a la app conectada (salida en vivo: con tope de cola).
    fn send(&mut self, f: &Frame, limit: usize) {
        if let Some(c) = &self.client
            && !c.push(f.encode(), Some(limit))
        {
            c.cut();
            self.client = None;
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

    /// Como la app sin daemon: SIGHUP al shell y a lo que esté en primer plano; SIGKILL si a los
    /// 2 s sigue. Solo mientras no se cosechó (después el pid puede ser de otro).
    fn kill(self: &Arc<Self>) {
        if let Some(c) = self.state().client.take() {
            c.cut();
        }
        let fg = self.foreground() as i32;
        let signal = |sig: i32| {
            let c = lock(&self.child);
            if c.status.is_none() {
                unsafe { libc::kill(self.pid as i32, sig) };
                if fg > 0 && fg != self.pid as i32 {
                    unsafe { libc::kill(-fg, sig) };
                }
            }
        };
        if self.reap().is_some() {
            return;
        }
        signal(libc::SIGHUP);
        let s = self.clone();
        std::thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(2);
            while s.reap().is_none() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(20));
            }
            if s.reap().is_none() {
                let c = lock(&s.child);
                if c.status.is_none() {
                    unsafe { libc::kill(s.pid as i32, libc::SIGKILL) };
                    if fg > 0 && fg != s.pid as i32 {
                        unsafe { libc::kill(-fg, libc::SIGKILL) };
                    }
                }
                drop(c);
                while s.reap().is_none() {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        });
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
            check(s, shared.opts.queue_limit);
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
fn check(s: &Session, limit: usize) {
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
        && (s.reader_done.load(Ordering::SeqCst) || at.elapsed() > EXIT_GRACE)
    {
        st.exit = Some(status);
        st.send(&Frame::Exit { status }, usize::MAX);
    }
    if st.exit.is_none() && fg != st.fg {
        st.fg = fg;
        st.send(&Frame::Foreground { pgid: fg }, limit);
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

fn spawn_session(shared: &Arc<Shared>, spec: SpawnSpec) -> io::Result<Arc<Session>> {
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
    });
    let s = session.clone();
    let limit = shared.opts.queue_limit;
    std::thread::Builder::new().name("nictalope-daemon-pty".into()).spawn(move || {
        let mut buf = vec![0u8; proto::CHUNK];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let mut st = s.state();
                    st.ring.push(&buf[..n]);
                    st.send(&Frame::Data(buf[..n].to_vec()), limit);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                // EIO: se cerró el lado del proceso.
                Err(_) => break,
            }
        }
        s.reader_done.store(true, Ordering::SeqCst);
    })?;
    shared.sessions().insert(id, session.clone());
    Ok(session)
}

/// Atiende una conexión: quién es, saludo, clave, un pedido y, si es un panel, su tráfico.
fn serve(shared: &Arc<Shared>, mut stream: UnixStream) -> io::Result<()> {
    // Es un canal que da un shell: solo el mismo usuario con este mismo ejecutable.
    peer::check(&stream, &shared.exe)?;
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
            for s in all {
                s.kill();
            }
            shared.stop.store(true, Ordering::SeqCst);
            proto::write_frame(&mut stream, &Frame::Ok)
        }
        Frame::Spawn(spec) => {
            let size = spec.size;
            match spawn_session(shared, spec) {
                Ok(s) => stream_session(shared, &s, stream, size, false),
                Err(e) => proto::write_frame(&mut stream, &Frame::Error(e.to_string())),
            }
        }
        Frame::Attach { id, key, size } => match shared.get(id).filter(|s| peer::same_key(&key, &s.key)) {
            Some(s) => stream_session(shared, &s, stream, size, true),
            None => proto::write_frame(&mut stream, &Frame::Error("no existe".into())),
        },
        _ => Ok(()),
    }
}

/// La conexión pasa a ser el canal del panel hasta que alguna punta cierre.
fn stream_session(shared: &Arc<Shared>, s: &Arc<Session>, mut stream: UnixStream, size: Size, replay: bool) -> io::Result<()> {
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
        client.push(Frame::Ready { id: s.id, pid: s.pid, key: s.key.clone() }.encode(), None);
        if replay {
            for chunk in st.ring.snapshot().chunks(proto::CHUNK) {
                client.push(Frame::Replay(chunk.to_vec()).encode(), None);
            }
        }
        client.push(Frame::ReplayEnd.encode(), None);
        if st.fg != 0 {
            client.push(Frame::Foreground { pgid: st.fg }.encode(), None);
        }
        if let Some(status) = st.exit {
            client.push(Frame::Exit { status }.encode(), None);
        }
        st.client = Some(client);
    }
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
