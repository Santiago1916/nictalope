//! [`RemotePty`]: un PTY que vive en el daemon, visto desde la app como si fuera local.
//!
//! El `EventLoop` de alacritty necesita algo que se pueda registrar en su `Poller`, leer, escribir
//! y redimensionar. El socket con el daemon lleva marcos, no bytes crudos, así que un hilo («pump»)
//! los desarma: la salida (`Replay` y `Data`) la escribe en un par de sockets locales cuyo otro
//! extremo es lo que lee el `EventLoop`, y `Exit` (o que el daemon se caiga) lo avisa por un
//! segundo par, el equivalente del aviso de SIGCHLD del PTY de alacritty. Lo que el `EventLoop`
//! escribe (`Input`) y los cambios de tamaño (`Resize`) van por una cola a otro hilo que los manda
//! al daemon: así el `EventLoop` nunca se frena escribiendo (si se frenara, dejaría de leer la
//! salida y, con un pegado largo a un proceso que no lee su entrada, se trabarían las dos puntas).

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{OnResize, WindowSize};
use alacritty_terminal::tty::{ChildEvent, EventedPty, EventedReadWrite};
use polling::{Event, PollMode, Poller};

use super::proto::{self, Frame, Size, SpawnSpec};

/// Las claves con que el `EventLoop` de alacritty 0.26 distingue los eventos del PTY (en Unix son
/// `PTY_READ_WRITE_TOKEN = 0` y `PTY_CHILD_EVENT_TOKEN = 1`, privadas del crate).
const READ_WRITE_TOKEN: usize = 0;
const CHILD_EVENT_TOKEN: usize = 1;

#[derive(Default)]
struct Shared {
    /// Cómo terminó: `Some(None)` si se cortó el daemon sin decirlo.
    exit: Mutex<Option<Option<i32>>>,
    /// Bytes de salida que el pump pasó al `EventLoop` y los que este ya leyó.
    written: AtomicUsize,
    consumed: AtomicUsize,
    fg: Arc<AtomicU32>,
}

pub struct RemotePty {
    id: u64,
    pid: u32,
    sock: UnixStream,
    /// Cola de lo que va al daemon (la vacía el hilo escritor).
    out: Option<Sender<Frame>>,
    data: UnixStream,
    sig: UnixStream,
    shared: Arc<Shared>,
}

/// Conecta y saluda. Comprueba que del otro lado esté el mismo usuario.
pub fn connect(dir: &Path) -> io::Result<UnixStream> {
    let sock = UnixStream::connect(dir.join(super::SOCKET))?;
    let me = unsafe { libc::getuid() };
    if super::server::peer_uid(&sock)? != me {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "el daemon es de otro usuario"));
    }
    sock.set_read_timeout(Some(Duration::from_secs(5)))?;
    sock.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut s = &sock;
    proto::write_frame(&mut s, &Frame::Hello { version: proto::VERSION })?;
    match proto::read_frame(&mut s)? {
        Some(Frame::Welcome { version, .. }) if version == proto::VERSION => Ok(sock),
        // Un daemon vivo que habla otra versión: no tiene sentido lanzar otro (no tendría el candado).
        Some(Frame::Error(e)) => Err(io::Error::new(io::ErrorKind::Unsupported, e)),
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, "respuesta inesperada del daemon")),
    }
}

/// Un pedido que se contesta con un solo marco.
pub fn request(dir: &Path, req: &Frame) -> io::Result<Frame> {
    let sock = connect(dir)?;
    let mut s = &sock;
    proto::write_frame(&mut s, req)?;
    proto::read_frame(&mut s)?.ok_or_else(|| io::ErrorKind::UnexpectedEof.into())
}

impl RemotePty {
    /// Abre un proceso nuevo en el daemon.
    pub fn spawn(dir: &Path, spec: SpawnSpec) -> io::Result<Self> {
        Self::open(dir, &Frame::Spawn(spec))
    }

    /// Se reconecta a un panel que ya vivía en el daemon (llega primero su pantalla reciente).
    pub fn attach(dir: &Path, id: u64, size: Size) -> io::Result<Self> {
        Self::open(dir, &Frame::Attach { id, size })
    }

    fn open(dir: &Path, req: &Frame) -> io::Result<Self> {
        let sock = connect(dir)?;
        let mut s = &sock;
        proto::write_frame(&mut s, req)?;
        let (id, pid) = match proto::read_frame(&mut s)? {
            Some(Frame::Ready { id, pid }) => (id, pid),
            Some(Frame::Error(e)) => return Err(io::Error::other(e)),
            _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "respuesta inesperada del daemon")),
        };
        // Desde acá el socket es del panel: lecturas sin límite de tiempo (puede no haber salida en
        // horas) y escrituras con un margen amplio.
        sock.set_read_timeout(None)?;
        sock.set_write_timeout(Some(Duration::from_secs(30)))?;
        let (data, data_tx) = UnixStream::pair()?;
        let (sig, sig_tx) = UnixStream::pair()?;
        data.set_nonblocking(true)?;
        sig.set_nonblocking(true)?;
        let shared = Arc::new(Shared::default());
        let reader = sock.try_clone()?;
        let sh = shared.clone();
        std::thread::Builder::new().name("nictalope-remote-pty".into()).spawn(move || pump(reader, data_tx, sig_tx, &sh))?;
        let (out, queue) = mpsc::channel::<Frame>();
        let mut writer = sock.try_clone()?;
        std::thread::Builder::new().name("nictalope-remote-pty-out".into()).spawn(move || {
            // Si el daemon no está, se descarta: el pump ya está avisando que terminó.
            for f in queue {
                if proto::write_frame(&mut writer, &f).is_err() {
                    break;
                }
            }
        })?;
        Ok(Self { id, pid, sock, out: Some(out), data, sig, shared })
    }

    /// Id del panel en el daemon (va en el estado guardado).
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    fn send(&self, f: Frame) {
        if let Some(out) = &self.out {
            let _ = out.send(f);
        }
    }

    /// Grupo en primer plano según el daemon (0 = no se sabe).
    pub fn foreground(&self) -> Arc<AtomicU32> {
        self.shared.fg.clone()
    }
}

/// Pasa los marcos del daemon al `EventLoop`.
fn pump(mut sock: UnixStream, mut data: UnixStream, mut sig: UnixStream, sh: &Shared) {
    let status = loop {
        match proto::read_frame(&mut sock) {
            Ok(Some(Frame::Data(b) | Frame::Replay(b))) => {
                sh.written.fetch_add(b.len(), Ordering::SeqCst);
                // Si el `EventLoop` ya no está (se cerró el panel), no hay a quién pasarle nada.
                if data.write_all(&b).is_err() {
                    return;
                }
            }
            Ok(Some(Frame::Foreground { pgid })) => sh.fg.store(pgid, Ordering::Relaxed),
            Ok(Some(Frame::Exit { status })) => break status,
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => break None,
        }
    };
    *sh.exit.lock().unwrap_or_else(|e| e.into_inner()) = Some(status);
    // Que la última salida se lea antes del aviso (el `EventLoop` deja de leer al recibirlo).
    let until = Instant::now() + Duration::from_secs(1);
    while sh.consumed.load(Ordering::SeqCst) < sh.written.load(Ordering::SeqCst) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = sig.write_all(&[1]);
    // `data` se suelta al salir: el `EventLoop` ve el fin de la salida.
}

impl Drop for RemotePty {
    fn drop(&mut self) {
        // Cerrar el socket es desconectarse: el proceso sigue vivo en el daemon. Lo que quedaba en
        // la cola se pierde, igual que lo tecleado en un panel que se cierra.
        self.out = None;
        let _ = self.sock.shutdown(std::net::Shutdown::Both);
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
        let status = (*self.shared.exit.lock().unwrap_or_else(|e| e.into_inner()))?;
        Some(ChildEvent::Exited(status.map(std::process::ExitStatus::from_raw)))
    }
}

impl OnResize for RemotePty {
    fn on_resize(&mut self, ws: WindowSize) {
        let size = Size { cols: ws.num_cols, rows: ws.num_lines, cell_w: ws.cell_width, cell_h: ws.cell_height };
        self.send(Frame::Resize(size));
    }
}
