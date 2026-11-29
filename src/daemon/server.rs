//! El daemon (`nictalope daemon run`): dueño de los PTY, un hilo por panel y uno por conexión.
//!
//! - Cada panel tiene su lector bloqueante sobre el maestro del PTY: lo que llega se guarda en su
//!   [`Ring`] y, si hay una app conectada, se le reenvía en el acto (con el candado del panel
//!   tomado, así la repetición al reconectar y la salida nueva nunca se mezclan).
//! - Un hilo de mantenimiento, cada [`TICK`]: ve qué procesos terminaron (`next_child_event` del
//!   `Pty` de alacritty, que se entera por SIGCHLD), avisa el grupo en primer plano cuando cambia,
//!   olvida los paneles terminados que nadie reclamó y apaga el daemon cuando no queda nada.
//! - Solo atiende conexiones del mismo usuario (uid del par del socket).

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use alacritty_terminal::event::WindowSize;
use alacritty_terminal::tty::{self, ChildEvent, EventedPty, Shell};

use super::proto::{self, Frame, SessionInfo, Size, SpawnSpec};
use super::ring::Ring;

/// Cada cuánto se revisan procesos terminados, primer plano y si el daemon sobra.
const TICK: Duration = Duration::from_millis(200);
/// Un panel terminado que nadie volvió a abrir se olvida después de esto.
const EXITED_KEEP: Duration = Duration::from_secs(3600);
/// Una app que no lee su socket por este tiempo se desconecta (el proceso no se frena por ella).
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// Margen para que la última salida llegue antes que el aviso de que el proceso terminó.
const EXIT_GRACE: Duration = Duration::from_millis(500);

pub struct Options {
    /// Carpeta del socket y el candado (ver `super::dir`).
    pub dir: PathBuf,
    /// Bytes de salida que se guardan por panel.
    pub buffer: usize,
    /// Sin paneles ni conexiones por este tiempo, el daemon termina.
    pub linger: Duration,
}

struct Client {
    conn: u64,
    stream: UnixStream,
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
    /// Manda un marco a la app conectada; si no lo recibe, se la desconecta.
    fn send(&mut self, f: &Frame) {
        if let Some(c) = &mut self.client
            && proto::write_frame(&mut c.stream, f).is_err()
        {
            let _ = c.stream.shutdown(std::net::Shutdown::Both);
            self.client = None;
            self.detached_at = Instant::now();
        }
    }
}

struct Session {
    id: u64,
    pid: u32,
    label: String,
    created: u64,
    /// Maestro del PTY en modo bloqueante: escribir, `TIOCSWINSZ` y `tcgetpgrp`.
    master: File,
    /// Dueño del proceso hijo (al soltarlo, alacritty le manda SIGHUP y lo espera).
    pty: Mutex<Option<tty::Pty>>,
    state: Mutex<SessState>,
    reader_done: AtomicBool,
}

impl Session {
    fn state(&self) -> MutexGuard<'_, SessState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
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
        // Sin `die!` como el `on_resize` de alacritty: un error acá no puede tumbar el daemon.
        unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &win as *const _) };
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

    /// Cierra el proceso como lo hace la app sin daemon (SIGHUP) y, si a los 2 s sigue, SIGKILL.
    fn kill(&self) {
        let pty = self.pty.lock().unwrap_or_else(|e| e.into_inner()).take();
        {
            let mut st = self.state();
            if let Some(c) = st.client.take() {
                let _ = c.stream.shutdown(std::net::Shutdown::Both);
            }
        }
        let Some(pty) = pty else { return };
        let pid = self.pid as i32;
        let done = Arc::new(AtomicBool::new(false));
        let d = done.clone();
        // Soltar el Pty espera al hijo: en otro hilo, para no frenar a nadie.
        std::thread::spawn(move || {
            drop(pty);
            d.store(true, Ordering::SeqCst);
        });
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            // Mientras el Pty no lo esperó, el pid sigue siendo de este hijo (no se reutiliza).
            if !done.load(Ordering::SeqCst) {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        });
    }
}

struct Shared {
    opts: Options,
    sessions: Mutex<HashMap<u64, Arc<Session>>>,
    conns: AtomicUsize,
    next_conn: AtomicU64,
    last_busy: Mutex<Instant>,
    stop: AtomicBool,
}

impl Shared {
    fn sessions(&self) -> MutexGuard<'_, HashMap<u64, Arc<Session>>> {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn touch(&self) {
        *self.last_busy.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }

    fn get(&self, id: u64) -> Option<Arc<Session>> {
        self.sessions().get(&id).cloned()
    }

    fn remove(&self, id: u64) -> Option<Arc<Session>> {
        self.sessions().remove(&id)
    }
}

/// Id que no se repite entre ejecuciones del daemon (si se reiniciara, un id viejo guardado en el
/// estado no puede caer en un panel ajeno). Cabe en un número de JSON sin perder precisión.
fn new_id() -> u64 {
    (uuid::Uuid::new_v4().as_u64_pair().0 & ((1 << 53) - 1)).max(1)
}

/// uid del proceso del otro lado del socket.
pub fn peer_uid(s: &UnixStream) -> io::Result<u32> {
    let fd = s.as_raw_fd();
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let r = unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_PEERCRED, &mut cred as *mut _ as *mut _, &mut len) };
        if r != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(cred.uid)
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let (mut uid, mut gid) = (0, 0);
        if unsafe { libc::getpeereid(fd, &mut uid, &mut gid) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(uid)
    }
}

/// Corre el daemon hasta que sobre (o hasta `Stop`). Si ya hay otro con el candado, vuelve enseguida.
pub fn run(opts: Options) -> io::Result<()> {
    let dir = super::prepare_dir(&opts.dir)?;
    let Some(_lock) = super::try_lock(&dir.join(super::LOCK))? else {
        return Ok(());
    };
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
        let Ok(stream) = conn else { continue };
        let shared = shared.clone();
        shared.conns.fetch_add(1, Ordering::SeqCst);
        shared.touch();
        let _ = std::thread::Builder::new().name("nictalope-daemon-conn".into()).spawn(move || {
            if let Err(e) = serve(&shared, stream) {
                eprintln!("nictalope daemon: conexión: {e}");
            }
            shared.conns.fetch_sub(1, Ordering::SeqCst);
            shared.touch();
        });
    }
    let _ = std::fs::remove_file(&sock);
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
            && shared.last_busy.lock().unwrap_or_else(|e| e.into_inner()).elapsed() > shared.opts.linger;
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
    let event = {
        let mut pty = s.pty.lock().unwrap_or_else(|e| e.into_inner());
        pty.as_mut().and_then(|p| p.next_child_event())
    };
    let mut st = s.state();
    if let Some(ChildEvent::Exited(status)) = event
        && st.exited_at.is_none()
    {
        st.exited_at = Some((Instant::now(), status.map(|s| s.into_raw())));
    }
    if st.exit.is_none()
        && let Some((at, status)) = st.exited_at
        && (s.reader_done.load(Ordering::SeqCst) || at.elapsed() > EXIT_GRACE)
    {
        st.exit = Some(status);
        st.send(&Frame::Exit { status });
    }
    if st.exit.is_none() {
        let pgid = unsafe { libc::tcgetpgrp(s.master.as_raw_fd()) };
        let pgid = if pgid > 0 { pgid as u32 } else { 0 };
        if pgid != st.fg {
            st.fg = pgid;
            st.send(&Frame::Foreground { pgid });
        }
    }
}

fn spawn_session(shared: &Arc<Shared>, spec: SpawnSpec) -> io::Result<Arc<Session>> {
    let id = new_id();
    let opts = tty::Options {
        shell: Some(Shell::new(spec.program.clone(), spec.args.clone())),
        working_directory: spec.cwd.clone(),
        drain_on_exit: false,
        env: spec.env.clone(),
    };
    let ws = WindowSize {
        num_lines: spec.size.rows.max(1),
        num_cols: spec.size.cols.max(2),
        cell_width: spec.size.cell_w,
        cell_height: spec.size.cell_h,
    };
    let pty = tty::new(&opts, ws, spec.window_id)?;
    let pid = pty.child().id();
    let master = pty.file().try_clone()?;
    // alacritty deja el maestro sin bloqueo (para su bucle con polling); acá cada panel tiene su hilo.
    unsafe {
        let fd = master.as_raw_fd();
        libc::fcntl(fd, libc::F_SETFL, libc::fcntl(fd, libc::F_GETFL) & !libc::O_NONBLOCK);
    }
    let mut reader = master.try_clone()?;
    let session = Arc::new(Session {
        id,
        pid,
        label: spec.label,
        created: crate::record::unix_now(),
        master,
        pty: Mutex::new(Some(pty)),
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
    std::thread::Builder::new().name("nictalope-daemon-pty".into()).spawn(move || {
        let mut buf = vec![0u8; proto::CHUNK];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let mut st = s.state();
                    st.ring.push(&buf[..n]);
                    st.send(&Frame::Data(buf[..n].to_vec()));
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

/// Atiende una conexión: saludo, un pedido y, si es un panel, su tráfico.
fn serve(shared: &Arc<Shared>, mut stream: UnixStream) -> io::Result<()> {
    // Es un canal que da un shell: solo para el mismo usuario.
    let me = unsafe { libc::getuid() };
    if peer_uid(&stream)? != me {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "otro usuario"));
    }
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
        Frame::Attach { id, size } => match shared.get(id) {
            Some(s) => stream_session(shared, &s, stream, size, true),
            None => proto::write_frame(&mut stream, &Frame::Error("no existe".into())),
        },
        _ => Ok(()),
    }
}

/// La conexión pasa a ser el canal del panel hasta que alguna punta cierre.
fn stream_session(shared: &Arc<Shared>, s: &Arc<Session>, mut stream: UnixStream, size: Size, replay: bool) -> io::Result<()> {
    let conn = shared.next_conn.fetch_add(1, Ordering::SeqCst);
    {
        let mut st = s.state();
        if st.client.is_some() {
            return proto::write_frame(&mut stream, &Frame::Error("ya hay otra ventana conectada".into()));
        }
        let mut out = Vec::new();
        out.extend(Frame::Ready { id: s.id, pid: s.pid }.encode());
        if replay {
            for chunk in st.ring.snapshot().chunks(proto::CHUNK) {
                out.extend(Frame::Replay(chunk.to_vec()).encode());
            }
        }
        out.extend(Frame::ReplayEnd.encode());
        if st.fg != 0 {
            out.extend(Frame::Foreground { pgid: st.fg }.encode());
        }
        if let Some(status) = st.exit {
            out.extend(Frame::Exit { status }.encode());
        }
        stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
        stream.write_all(&out)?;
        st.client = Some(Client { conn, stream: stream.try_clone()? });
    }
    // Ya no hay apuro: la app puede no teclear nada por horas.
    stream.set_read_timeout(None)?;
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
