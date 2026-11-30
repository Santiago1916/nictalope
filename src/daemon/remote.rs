//! [`RemotePty`]: un PTY que vive en el daemon, visto desde la app como si fuera local.
//!
//! El `EventLoop` de alacritty necesita algo que se pueda registrar en su `Poller`, leer, escribir
//! y redimensionar. El socket con el daemon lleva marcos, no bytes crudos, así que un hilo («pump»)
//! los desarma: la salida (`Replay` y `Data`) la escribe en un par de sockets locales cuyo otro
//! extremo es lo que lee el `EventLoop`, y `Exit` lo avisa por un segundo par, el equivalente del
//! aviso de SIGCHLD del PTY de alacritty. Lo que el `EventLoop` escribe (`Input`) y los cambios de
//! tamaño (`Resize`) van por una cola a otro hilo que los manda al daemon: así el `EventLoop` nunca
//! se frena escribiendo.
//!
//! **Desconectado no es terminado.** Si el socket se corta sin `Exit` (el daemon soltó a una app
//! que no leía), el pump se reconecta con la clave del panel, borra la pantalla (`ESC c`) y deja
//! que llegue la repetición; el hilo escritor reintenta lo que no pudo mandar por el socket nuevo.
//! Solo si no se puede volver (el daemon ya no está, o no tiene el panel) se avisa en el panel y
//! se da por terminado.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{OnResize, WindowSize};
use alacritty_terminal::tty::{ChildEvent, EventedPty, EventedReadWrite};
use polling::{Event, PollMode, Poller};

use super::peer;
use super::proto::{self, Frame, Size, SpawnSpec};

/// Las claves con que el `EventLoop` de alacritty 0.26 distingue los eventos del PTY (en Unix son
/// `PTY_READ_WRITE_TOKEN = 0` y `PTY_CHILD_EVENT_TOKEN = 1`, privadas del crate).
const READ_WRITE_TOKEN: usize = 0;
const CHILD_EVENT_TOKEN: usize = 1;
/// Intentos de reconexión cuando el daemon corta sin `Exit`.
const RECONNECT_TRIES: u32 = 10;
/// Lo que el escritor espera a que vuelva la conexión antes de soltar lo que tenía para mandar.
const RESEND_WAIT: Duration = Duration::from_secs(10);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// El socket vigente con el daemon (cambia al reconectar).
#[derive(Default)]
struct Link {
    generation: u64,
    sock: Option<UnixStream>,
}

#[derive(Default)]
struct Shared {
    /// Cómo terminó: `Some(None)` si no se supo (se perdió el daemon).
    exit: Mutex<Option<Option<i32>>>,
    /// Bytes de salida que el pump pasó al `EventLoop` y los que este ya leyó.
    written: AtomicUsize,
    consumed: AtomicUsize,
    fg: Arc<AtomicU32>,
    link: Mutex<Link>,
    changed: Condvar,
    /// Se soltó el `RemotePty` (se cerró el panel o la ventana).
    closed: AtomicBool,
    /// Último tamaño (para reconectar con el de ahora).
    size: Mutex<Size>,
}

impl Shared {
    fn set_link(&self, sock: Option<UnixStream>) {
        let mut l = lock(&self.link);
        if let Some(old) = l.sock.take() {
            let _ = old.shutdown(std::net::Shutdown::Both);
        }
        l.sock = sock;
        l.generation += 1;
        self.changed.notify_all();
    }
}

pub struct RemotePty {
    id: u64,
    pid: u32,
    key: String,
    out: Option<Sender<Frame>>,
    data: UnixStream,
    sig: UnixStream,
    shared: Arc<Shared>,
}

/// Lo que se sabe de un daemon al saludarlo.
pub enum Probe {
    /// No hay daemon escuchando.
    Missing,
    /// Este mismo nictalope, con el mismo protocolo: el socket queda listo para `Auth` y un pedido.
    Ready(UnixStream),
    /// Un nictalope de otra versión (su pid, para cerrarlo con SIGTERM).
    Incompatible { pid: i32, reason: String },
    /// Un daemon con nuestro protocolo lanzado por **otro** binario (otra ruta: la app instalada
    /// contra un worktree, un zip en otra carpeta), o uno cuyo ejecutable no se pudo ver. No se
    /// le habla, pero se lo puede retirar.
    Foreign { pid: i32, exe: Option<PathBuf> },
}

impl Probe {
    /// Pid de un daemon que no es para nosotros (otra versión u otro binario). Nunca un pid que no
    /// se pueda señalar (0, 1, el propio).
    pub fn stranger(&self) -> Option<(i32, String)> {
        let found = match self {
            Probe::Incompatible { pid, reason } => Some((*pid, reason.clone())),
            Probe::Foreign { pid, exe } => Some((
                *pid,
                match exe {
                    Some(e) => format!("otro binario: {}", e.display()),
                    None => "un binario que no se pudo ver".into(),
                },
            )),
            _ => None,
        };
        found.filter(|(pid, _)| peer::signalable(*pid))
    }

    /// ¿Se lo puede cerrar al abrir la app sin romperle nada a nadie? Uno de otra versión, sí (sus
    /// paneles no se pueden reconectar). Uno de otro binario solo si su ejecutable ya no existe (se
    /// actualizó o se borró): si existe, puede estar sirviendo a otra ventana abierta (la app
    /// instalada mientras corre un `cargo run`), y cerrarlo le mataría los agentes.
    pub fn retirable(&self) -> bool {
        match self {
            Probe::Incompatible { .. } => true,
            Probe::Foreign { exe: Some(e), .. } => !e.exists(),
            _ => false,
        }
    }
}

/// Saluda al daemon. Reconocerlo pide poco (mismo usuario, saludo congelado, socket en la carpeta
/// 0700); confiar en él para el tráfico pide además que corra este mismo ejecutable.
pub fn probe(dir: &Path) -> io::Result<Probe> {
    let sock = match UnixStream::connect(dir.join(super::SOCKET)) {
        Ok(s) => s,
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => return Ok(Probe::Missing),
        Err(e) => return Err(e),
    };
    let pid = peer::same_user(&sock)?;
    sock.set_read_timeout(Some(Duration::from_secs(5)))?;
    sock.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut s = &sock;
    proto::write_frame(&mut s, &Frame::Hello { version: proto::VERSION })?;
    match proto::read_frame(&mut s) {
        Ok(Some(Frame::Welcome { version, .. })) if version == proto::VERSION => {}
        Ok(Some(Frame::Welcome { version, .. })) => {
            return Ok(Probe::Incompatible { pid, reason: format!("protocolo {version}") });
        }
        Ok(Some(Frame::Error(e))) => return Ok(Probe::Incompatible { pid, reason: e }),
        Ok(_) => return Err(io::Error::new(io::ErrorKind::InvalidData, "respuesta inesperada del daemon")),
        Err(e) => return Err(e),
    }
    // Un ejecutable que no se puede ver (proc_pidpath falla) no es «no hay daemon»: es uno ajeno.
    Ok(match peer::runs(pid, &peer::own_exe()?) {
        Ok((true, _)) => Probe::Ready(sock),
        Ok((false, exe)) => Probe::Foreign { pid, exe: Some(exe) },
        Err(_) => Probe::Foreign { pid, exe: None },
    })
}

/// Conecta, saluda y se identifica con la clave del daemon.
pub fn connect(dir: &Path) -> io::Result<UnixStream> {
    let probe = probe(dir)?;
    if let Some((_, reason)) = probe.stranger() {
        return Err(io::Error::new(io::ErrorKind::Unsupported, format!("hay un daemon que no es de este nictalope ({reason})")));
    }
    match probe {
        Probe::Ready(sock) => {
            let key = peer::read_key(&dir.join(super::KEY))?;
            let mut s = &sock;
            proto::write_frame(&mut s, &Frame::Auth { key })?;
            Ok(sock)
        }
        _ => Err(io::Error::new(io::ErrorKind::NotFound, "el daemon no está corriendo")),
    }
}

/// Un pedido que se contesta con un solo marco.
pub fn request(dir: &Path, req: &Frame) -> io::Result<Frame> {
    let sock = connect(dir)?;
    let mut s = &sock;
    proto::write_frame(&mut s, req)?;
    proto::read_frame(&mut s)?.ok_or_else(|| io::ErrorKind::UnexpectedEof.into())
}

/// Abre el canal de un panel: `Spawn` o `Attach`, hasta `Ready`.
fn open_channel(dir: &Path, req: &Frame) -> io::Result<(UnixStream, u64, u32, String)> {
    let sock = connect(dir)?;
    let mut s = &sock;
    proto::write_frame(&mut s, req)?;
    let (id, pid, key) = match proto::read_frame(&mut s)? {
        Some(Frame::Ready { id, pid, key }) => (id, pid, key),
        Some(Frame::Error(e)) => return Err(io::Error::other(e)),
        _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "respuesta inesperada del daemon")),
    };
    // Desde acá el socket es del panel: sin límites de tiempo (puede no haber salida en horas, y
    // la escritura tiene su propio hilo).
    sock.set_read_timeout(None)?;
    sock.set_write_timeout(None)?;
    Ok((sock, id, pid, key))
}

impl RemotePty {
    /// Abre un proceso nuevo en el daemon.
    pub fn spawn(dir: &Path, spec: SpawnSpec) -> io::Result<Self> {
        let size = spec.size;
        Self::open(dir, &Frame::Spawn(spec), size)
    }

    /// Se reconecta a un panel que ya vivía en el daemon (llega primero su pantalla reciente).
    pub fn attach(dir: &Path, id: u64, key: &str, size: Size) -> io::Result<Self> {
        Self::open(dir, &Frame::Attach { id, key: key.to_string(), size }, size)
    }

    fn open(dir: &Path, req: &Frame, size: Size) -> io::Result<Self> {
        let (sock, id, pid, key) = open_channel(dir, req)?;
        let (data, data_tx) = UnixStream::pair()?;
        let (sig, sig_tx) = UnixStream::pair()?;
        data.set_nonblocking(true)?;
        sig.set_nonblocking(true)?;
        let shared = Arc::new(Shared::default());
        *lock(&shared.size) = size;
        shared.set_link(Some(sock.try_clone()?));
        let ctx = PumpCtx { dir: dir.to_path_buf(), id, key: key.clone(), shared: shared.clone() };
        std::thread::Builder::new().name("nictalope-remote-pty".into()).spawn(move || pump(ctx, sock, data_tx, sig_tx))?;
        let (out, queue) = mpsc::channel::<Frame>();
        let sh = shared.clone();
        std::thread::Builder::new().name("nictalope-remote-pty-out".into()).spawn(move || writer(queue, &sh))?;
        Ok(Self { id, pid, key, out: Some(out), data, sig, shared })
    }

    /// Id del panel en el daemon (va en el estado guardado).
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Clave del panel (va en el estado guardado; sin ella no se puede reconectar).
    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Grupo en primer plano según el daemon (0 = no se sabe).
    pub fn foreground(&self) -> Arc<AtomicU32> {
        self.shared.fg.clone()
    }

    fn send(&self, f: Frame) {
        if let Some(out) = &self.out {
            let _ = out.send(f);
        }
    }
}

/// Manda al daemon lo que encola el `EventLoop`; si el socket se cae, espera el siguiente.
fn writer(queue: Receiver<Frame>, sh: &Shared) {
    let mut cur: Option<(u64, UnixStream)> = None;
    for f in queue {
        let bytes = f.encode();
        let deadline = Instant::now() + RESEND_WAIT;
        loop {
            if sh.closed.load(Ordering::SeqCst) {
                return;
            }
            let fresh = {
                let l = lock(&sh.link);
                match (&cur, &l.sock) {
                    (Some((g, _)), _) if *g == l.generation => None,
                    (_, Some(s)) => Some((l.generation, s.try_clone().ok())),
                    (_, None) => Some((l.generation, None)),
                }
            };
            if let Some((g, s)) = fresh {
                cur = s.map(|s| (g, s));
            }
            if let Some((g, s)) = cur.as_mut() {
                if s.write_all(&bytes).is_ok() {
                    break;
                }
                // Se cortó: espera a que el pump traiga otro socket (o a que se cierre todo).
                let seen = *g;
                cur = None;
                let l = lock(&sh.link);
                let wait = deadline.saturating_duration_since(Instant::now());
                let _ = sh.changed.wait_timeout_while(l, wait, |l| l.generation == seen && !sh.closed.load(Ordering::SeqCst));
            } else {
                let l = lock(&sh.link);
                if l.sock.is_none() && lock(&sh.exit).is_some() {
                    // El panel terminó: no hay a quién mandarle nada.
                    return;
                }
                let seen = l.generation;
                let wait = deadline.saturating_duration_since(Instant::now());
                let _ = sh.changed.wait_timeout_while(l, wait, |l| l.generation == seen && !sh.closed.load(Ordering::SeqCst));
            }
            if Instant::now() >= deadline {
                eprintln!("nictalope: se perdió lo tecleado en un panel del daemon (no volvió la conexión)");
                break;
            }
        }
    }
}

struct PumpCtx {
    dir: PathBuf,
    id: u64,
    key: String,
    shared: Arc<Shared>,
}

enum Ended {
    Exit(Option<i32>),
    /// El socket se cortó sin `Exit`.
    Lost,
    /// El `EventLoop` ya no lee (se cerró el panel).
    Gone,
}

/// Lee marcos hasta el fin del proceso o de la conexión.
fn drain(sock: &mut UnixStream, data: &mut UnixStream, sh: &Shared) -> Ended {
    loop {
        match proto::read_frame(sock) {
            Ok(Some(Frame::Data(b) | Frame::Replay(b))) => {
                sh.written.fetch_add(b.len(), Ordering::SeqCst);
                if data.write_all(&b).is_err() {
                    return Ended::Gone;
                }
            }
            Ok(Some(Frame::Foreground { pgid })) => sh.fg.store(pgid, Ordering::Relaxed),
            Ok(Some(Frame::Exit { status })) => return Ended::Exit(status),
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => return Ended::Lost,
        }
    }
}

/// Pasa los marcos del daemon al `EventLoop`, reconectando si el daemon corta sin `Exit`.
fn pump(ctx: PumpCtx, mut sock: UnixStream, mut data: UnixStream, mut sig: UnixStream) {
    let sh = &ctx.shared;
    let status = loop {
        match drain(&mut sock, &mut data, sh) {
            Ended::Exit(status) => break status,
            Ended::Gone => return,
            Ended::Lost if sh.closed.load(Ordering::SeqCst) => return,
            Ended::Lost => match reconnect(&ctx) {
                Ok(new) => {
                    // La repetición vuelve a dibujar todo: sin esto quedaría duplicado.
                    let reset = b"\x1bc";
                    sh.written.fetch_add(reset.len(), Ordering::SeqCst);
                    if data.write_all(reset).is_err() {
                        return;
                    }
                    let Ok(link) = new.try_clone() else { break None };
                    sh.set_link(Some(link));
                    sock = new;
                }
                Err(e) => {
                    let note = format!("\r\n\x1b[2m[nictalope: se perdió la conexión con el daemon: {e}]\x1b[0m\r\n");
                    sh.written.fetch_add(note.len(), Ordering::SeqCst);
                    let _ = data.write_all(note.as_bytes());
                    break None;
                }
            },
        }
    };
    *lock(&sh.exit) = Some(status);
    sh.set_link(None);
    // Que la última salida se lea antes del aviso (el `EventLoop` deja de leer al recibirlo).
    let until = Instant::now() + Duration::from_secs(1);
    while sh.consumed.load(Ordering::SeqCst) < sh.written.load(Ordering::SeqCst) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = sig.write_all(&[1]);
    // `data` se suelta al salir: el `EventLoop` ve el fin de la salida.
}

fn reconnect(ctx: &PumpCtx) -> io::Result<UnixStream> {
    let mut last = io::Error::other("sin intentos");
    for i in 0..RECONNECT_TRIES {
        if ctx.shared.closed.load(Ordering::SeqCst) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100 * (i as u64 + 1).min(5)));
        let size = *lock(&ctx.shared.size);
        match open_channel(&ctx.dir, &Frame::Attach { id: ctx.id, key: ctx.key.clone(), size }) {
            Ok((sock, ..)) => return Ok(sock),
            // El daemon no está o ya no tiene el panel: no tiene sentido insistir.
            Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::Unsupported) => return Err(e),
            Err(e) if e.to_string() == "no existe" => return Err(e),
            Err(e) => last = e,
        }
    }
    Err(last)
}

impl Drop for RemotePty {
    fn drop(&mut self) {
        // Cerrar el socket es desconectarse: el proceso sigue vivo en el daemon. Lo que quedaba en
        // la cola se pierde, igual que lo tecleado en un panel que se cierra.
        self.shared.closed.store(true, Ordering::SeqCst);
        self.out = None;
        self.shared.set_link(None);
    }
}

impl Read for RemotePty {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.data.read(buf)?;
        self.shared.consumed.fetch_add(n, Ordering::SeqCst);
        Ok(n)
    }
}

impl Write for RemotePty {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // Nunca falla: un error acá cortaría el `EventLoop` sin el aviso de que el proceso terminó.
        for chunk in buf.chunks(proto::CHUNK) {
            self.send(Frame::Input(chunk.to_vec()));
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl EventedReadWrite for RemotePty {
    type Reader = Self;
    type Writer = Self;

    unsafe fn register(&mut self, poller: &Arc<Poller>, mut interest: Event, mode: PollMode) -> io::Result<()> {
        interest.key = READ_WRITE_TOKEN;
        // SAFETY: los dos sockets viven en `self`, que se desregistra antes de soltarse.
        unsafe {
            poller.add_with_mode(&self.data, interest, mode)?;
            poller.add_with_mode(&self.sig, Event::readable(CHILD_EVENT_TOKEN), PollMode::Level)
        }
    }

    fn reregister(&mut self, poller: &Arc<Poller>, mut interest: Event, mode: PollMode) -> io::Result<()> {
        interest.key = READ_WRITE_TOKEN;
        poller.modify_with_mode(&self.data, interest, mode)?;
        poller.modify_with_mode(&self.sig, Event::readable(CHILD_EVENT_TOKEN), PollMode::Level)
    }

    fn deregister(&mut self, poller: &Arc<Poller>) -> io::Result<()> {
        poller.delete(&self.data)?;
        poller.delete(&self.sig)
    }

    fn reader(&mut self) -> &mut Self {
        self
    }

    fn writer(&mut self) -> &mut Self {
        self
    }
}

impl EventedPty for RemotePty {
    fn next_child_event(&mut self) -> Option<ChildEvent> {
        let mut b = [0u8; 1];
        match self.sig.read(&mut b) {
            Ok(1) => {}
            _ => return None,
        }
        let status = (*lock(&self.shared.exit))?;
        Some(ChildEvent::Exited(status.map(std::process::ExitStatus::from_raw)))
    }
}

impl OnResize for RemotePty {
    fn on_resize(&mut self, ws: WindowSize) {
        let size = Size { cols: ws.num_cols, rows: ws.num_lines, cell_w: ws.cell_width, cell_h: ws.cell_height };
        *lock(&self.shared.size) = size;
        self.send(Frame::Resize(size));
    }
}
