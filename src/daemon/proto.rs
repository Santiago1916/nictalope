//! Protocolo entre la app y el daemon: marcos `[largo u32 LE][tipo u8][datos]`, donde `largo`
//! cuenta el tipo y los datos. Los números van en little endian; lo que tiene estructura variable
//! (el pedido de abrir un panel, la lista de paneles) va en JSON.
//!
//! Cada conexión empieza con `Hello` (la versión del cliente) y el daemon contesta `Welcome` con la
//! suya; si no coinciden, contesta `Error` y cierra. **`Hello`, `Welcome` y `Error` no cambian
//! nunca** (tipo y forma): así una app nueva siempre reconoce a un daemon viejo y lo puede cerrar
//! (ver `retire_incompatible` en daemon.rs). Después va `Auth` con la clave del daemon y **un**
//! pedido: `List`, `Kill` y `Stop` se contestan y la conexión termina; `Spawn` y `Attach` (este
//! con la clave del panel que dio `Ready`) la vuelven el canal de ese panel (`Ready`, la
//! repetición de la pantalla, `ReplayEnd` y después `Data`/`Input`/`Resize` hasta que una de las
//! dos puntas cierre o llegue `Exit`).

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Sube cuando cambia algo del protocolo que una punta vieja no entendería.
pub const VERSION: u16 = 2;
/// Marco más grande que se acepta (los datos se mandan en pedazos de [`CHUNK`]).
pub const MAX_FRAME: usize = 1 << 20;
/// Tamaño de los pedazos de salida y de la repetición.
pub const CHUNK: usize = 64 * 1024;

/// Columnas, filas y tamaño de la celda en píxeles (para `TIOCSWINSZ`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
    pub cell_w: u16,
    pub cell_h: u16,
}

/// Lo que hace falta para abrir el proceso de un panel (lo mismo que `tty::Options`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpawnSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    /// Entorno completo de la app más el del panel: el daemon puede haber nacido de otra ejecución.
    pub env: HashMap<String, String>,
    pub size: Size,
    /// Va en `ALACRITTY_WINDOW_ID` (como sin daemon).
    pub window_id: u64,
    /// Para `nictalope daemon list`: el comando o el shell.
    pub label: String,
}

/// Un panel vivo en el daemon.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: u64,
    pub pid: u32,
    pub label: String,
    /// Hay una app conectada a él.
    pub attached: bool,
    /// Su proceso ya terminó (se guarda para mostrar la última pantalla).
    pub exited: bool,
    /// Segundos Unix al abrirlo.
    pub created: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Frame {
    // ---- de la app al daemon
    Hello {
        version: u16,
    },
    Spawn(SpawnSpec),
    /// Clave del daemon (archivo `key` de su carpeta); va justo después de `Hello`.
    Auth {
        key: String,
    },
    Attach {
        id: u64,
        /// Clave del panel (la que dio `Ready` al abrirlo; se guarda en state.json).
        key: String,
        size: Size,
    },
    Input(Vec<u8>),
    Resize(Size),
    List,
    Kill {
        id: u64,
    },
    /// Cierra todos los paneles y termina el daemon.
    Stop,
    // ---- del daemon a la app
    Welcome {
        version: u16,
        pid: u32,
    },
    Ready {
        id: u64,
        pid: u32,
        key: String,
    },
    Data(Vec<u8>),
    Replay(Vec<u8>),
    ReplayEnd,
    /// Terminó el proceso; el estado crudo de `waitpid` si se conoce.
    Exit {
        status: Option<i32>,
    },
    /// Grupo de procesos en primer plano (`tcgetpgrp`), cuando cambia.
    Foreground {
        pgid: u32,
    },
    Sessions(Vec<SessionInfo>),
    Ok,
    Error(String),
}

const HELLO: u8 = 1;
const SPAWN: u8 = 2;
const ATTACH: u8 = 3;
const INPUT: u8 = 4;
const RESIZE: u8 = 5;
const LIST: u8 = 6;
const KILL: u8 = 7;
const STOP: u8 = 8;
const AUTH: u8 = 9;
const WELCOME: u8 = 64;
const READY: u8 = 65;
const DATA: u8 = 66;
const REPLAY: u8 = 67;
const REPLAY_END: u8 = 68;
const EXIT: u8 = 69;
const FOREGROUND: u8 = 70;
const SESSIONS: u8 = 71;
const OK: u8 = 72;
const ERROR: u8 = 73;

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

fn json<T: serde::de::DeserializeOwned>(b: &[u8]) -> io::Result<T> {
    serde_json::from_slice(b).map_err(|e| bad(&e.to_string()))
}

fn size_bytes(s: &Size, out: &mut Vec<u8>) {
    for v in [s.cols, s.rows, s.cell_w, s.cell_h] {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

/// Lector de los datos de un marco que falla (en vez de entrar en pánico) si faltan bytes.
struct Cursor<'a>(&'a [u8]);

impl Cursor<'_> {
    fn take<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        if self.0.len() < N {
            return Err(bad("marco corto"));
        }
        let (a, rest) = self.0.split_at(N);
        self.0 = rest;
        Ok(a.try_into().expect("largo exacto"))
    }
    fn u16(&mut self) -> io::Result<u16> {
        self.take::<2>().map(u16::from_le_bytes)
    }
    fn u32(&mut self) -> io::Result<u32> {
        self.take::<4>().map(u32::from_le_bytes)
    }
    fn u64(&mut self) -> io::Result<u64> {
        self.take::<8>().map(u64::from_le_bytes)
    }
    fn size(&mut self) -> io::Result<Size> {
        Ok(Size { cols: self.u16()?, rows: self.u16()?, cell_w: self.u16()?, cell_h: self.u16()? })
    }
    fn rest(&mut self) -> String {
        let s = String::from_utf8_lossy(self.0).into_owned();
        self.0 = &[];
        s
    }
    fn end(&self) -> io::Result<()> {
        if self.0.is_empty() { Ok(()) } else { Err(bad("sobran bytes en el marco")) }
    }
}

impl Frame {
    /// El marco entero, listo para un solo `write_all` (así dos marcos nunca se mezclan).
    pub fn encode(&self) -> Vec<u8> {
        let mut body = Vec::new();
        let tag = match self {
            Frame::Hello { version } => {
                body.extend_from_slice(&version.to_le_bytes());
                HELLO
            }
            Frame::Spawn(spec) => {
                body = serde_json::to_vec(spec).unwrap_or_default();
                SPAWN
            }
            Frame::Auth { key } => {
                body.extend_from_slice(key.as_bytes());
                AUTH
            }
            Frame::Attach { id, key, size } => {
                body.extend_from_slice(&id.to_le_bytes());
                size_bytes(size, &mut body);
                body.extend_from_slice(key.as_bytes());
                ATTACH
            }
            Frame::Input(b) => {
                body.extend_from_slice(b);
                INPUT
            }
            Frame::Resize(size) => {
                size_bytes(size, &mut body);
                RESIZE
            }
            Frame::List => LIST,
            Frame::Kill { id } => {
                body.extend_from_slice(&id.to_le_bytes());
                KILL
            }
            Frame::Stop => STOP,
            Frame::Welcome { version, pid } => {
                body.extend_from_slice(&version.to_le_bytes());
                body.extend_from_slice(&pid.to_le_bytes());
                WELCOME
            }
            Frame::Ready { id, pid, key } => {
                body.extend_from_slice(&id.to_le_bytes());
                body.extend_from_slice(&pid.to_le_bytes());
                body.extend_from_slice(key.as_bytes());
                READY
            }
            Frame::Data(b) => {
                body.extend_from_slice(b);
                DATA
            }
            Frame::Replay(b) => {
                body.extend_from_slice(b);
                REPLAY
            }
            Frame::ReplayEnd => REPLAY_END,
            Frame::Exit { status } => {
                match status {
                    Some(s) => {
                        body.push(1);
                        body.extend_from_slice(&s.to_le_bytes());
                    }
                    None => body.push(0),
                }
                EXIT
            }
            Frame::Foreground { pgid } => {
                body.extend_from_slice(&pgid.to_le_bytes());
                FOREGROUND
            }
            Frame::Sessions(list) => {
                body = serde_json::to_vec(list).unwrap_or_default();
                SESSIONS
            }
            Frame::Ok => OK,
            Frame::Error(msg) => {
                body.extend_from_slice(msg.as_bytes());
                ERROR
            }
        };
        let mut out = Vec::with_capacity(5 + body.len());
        out.extend_from_slice(&((body.len() + 1) as u32).to_le_bytes());
        out.push(tag);
        out.extend_from_slice(&body);
        out
    }

    fn decode(tag: u8, body: &[u8]) -> io::Result<Frame> {
        let mut c = Cursor(body);
        let f = match tag {
            HELLO => Frame::Hello { version: c.u16()? },
            SPAWN => return Ok(Frame::Spawn(json(body)?)),
            AUTH => return Ok(Frame::Auth { key: String::from_utf8_lossy(body).into_owned() }),
            ATTACH => {
                let (id, size) = (c.u64()?, c.size()?);
                return Ok(Frame::Attach { id, size, key: c.rest() });
            }
            INPUT => return Ok(Frame::Input(body.to_vec())),
            RESIZE => Frame::Resize(c.size()?),
            LIST => Frame::List,
            KILL => Frame::Kill { id: c.u64()? },
            STOP => Frame::Stop,
            WELCOME => Frame::Welcome { version: c.u16()?, pid: c.u32()? },
            READY => {
                let (id, pid) = (c.u64()?, c.u32()?);
                return Ok(Frame::Ready { id, pid, key: c.rest() });
            }
            DATA => return Ok(Frame::Data(body.to_vec())),
            REPLAY => return Ok(Frame::Replay(body.to_vec())),
            REPLAY_END => Frame::ReplayEnd,
            EXIT => match c.take::<1>()?[0] {
                0 => Frame::Exit { status: None },
                _ => Frame::Exit { status: Some(c.u32()? as i32) },
            },
            FOREGROUND => Frame::Foreground { pgid: c.u32()? },
            SESSIONS => return Ok(Frame::Sessions(json(body)?)),
            OK => Frame::Ok,
            ERROR => return Ok(Frame::Error(String::from_utf8_lossy(body).into_owned())),
            _ => return Err(bad("tipo de marco desconocido")),
        };
        c.end()?;
        Ok(f)
    }
}

/// Escribe un marco de una vez.
pub fn write_frame(w: &mut impl Write, f: &Frame) -> io::Result<()> {
    w.write_all(&f.encode())?;
    w.flush()
}

/// Lee un marco. `Ok(None)` si la otra punta cerró justo entre dos marcos.
pub fn read_frame(r: &mut impl Read) -> io::Result<Option<Frame>> {
    let mut head = [0u8; 4];
    let mut got = 0;
    while got < 4 {
        match r.read(&mut head[got..]) {
            Ok(0) if got == 0 => return Ok(None),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let len = u32::from_le_bytes(head) as usize;
    if len == 0 || len > MAX_FRAME + 1 {
        return Err(bad("largo de marco inválido"));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body)?;
    Frame::decode(body[0], &body[1..]).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Vec<Frame> {
        let size = Size { cols: 120, rows: 40, cell_w: 9, cell_h: 18 };
        let mut env = HashMap::new();
        env.insert("TERM".into(), "xterm-256color".into());
        vec![
            Frame::Hello { version: VERSION },
            Frame::Spawn(SpawnSpec {
                program: "/bin/zsh".into(),
                args: vec!["-l".into()],
                cwd: Some("/tmp".into()),
                env,
                size,
                window_id: 7,
                label: "zsh".into(),
            }),
            Frame::Auth { key: "a1b2".into() },
            Frame::Attach { id: u64::MAX - 3, key: "c3d4".into(), size },
            Frame::Input(b"ls\r".to_vec()),
            Frame::Input(Vec::new()),
            Frame::Resize(size),
            Frame::List,
            Frame::Kill { id: 42 },
            Frame::Stop,
            Frame::Welcome { version: 1, pid: 999 },
            Frame::Ready { id: 1, pid: 2, key: "e5f6".into() },
            Frame::Data(vec![0x1b, b'[', b'm', 0xff, 0]),
            Frame::Replay(b"hola\n".to_vec()),
            Frame::ReplayEnd,
            Frame::Exit { status: Some(256) },
            Frame::Exit { status: Some(-1) },
            Frame::Exit { status: None },
            Frame::Foreground { pgid: 1234 },
            Frame::Sessions(vec![SessionInfo {
                id: 3,
                pid: 4,
                label: "sleep".into(),
                attached: true,
                exited: false,
                created: 5,
            }]),
            Frame::Ok,
            Frame::Error("busy ñ".into()),
        ]
    }

    #[test]
    fn every_frame_roundtrips() {
        let mut buf = Vec::new();
        for f in all() {
            write_frame(&mut buf, &f).unwrap();
        }
        let mut r = &buf[..];
        for f in all() {
            assert_eq!(read_frame(&mut r).unwrap(), Some(f));
        }
        assert_eq!(read_frame(&mut r).unwrap(), None);
    }

    /// Un socket entrega de a pedazos: el lector tiene que juntarlos.
    #[test]
    fn reads_byte_by_byte() {
        struct Drip(Vec<u8>, usize);
        impl Read for Drip {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.1 >= self.0.len() || buf.is_empty() {
                    return Ok(0);
                }
                buf[0] = self.0[self.1];
                self.1 += 1;
                Ok(1)
            }
        }
        let mut bytes = Vec::new();
        for f in all() {
            bytes.extend(f.encode());
        }
        let mut r = Drip(bytes, 0);
        for f in all() {
            assert_eq!(read_frame(&mut r).unwrap(), Some(f));
        }
        assert_eq!(read_frame(&mut r).unwrap(), None);
    }

    /// El saludo no cambia entre versiones: estos bytes los entiende cualquier daemon.
    #[test]
    fn handshake_is_frozen() {
        assert_eq!(Frame::Hello { version: 7 }.encode(), [3, 0, 0, 0, 1, 7, 0]);
        assert_eq!(Frame::Welcome { version: 1, pid: 2 }.encode(), [7, 0, 0, 0, 64, 1, 0, 2, 0, 0, 0]);
        assert_eq!(Frame::Error("x".into()).encode(), [2, 0, 0, 0, 73, b'x']);
    }

    #[test]
    fn rejects_garbage() {
        // Largo absurdo: no se reserva memoria por él.
        let huge = [0xff, 0xff, 0xff, 0x7f, DATA];
        assert!(read_frame(&mut &huge[..]).is_err());
        // Largo cero.
        assert!(read_frame(&mut &[0u8, 0, 0, 0][..]).is_err());
        // Tipo desconocido.
        assert!(read_frame(&mut &[1u8, 0, 0, 0, 200][..]).is_err());
        // Cortado a la mitad: no es un cierre limpio.
        let mut half = Frame::Data(b"abcdef".to_vec()).encode();
        half.truncate(7);
        assert_eq!(read_frame(&mut &half[..]).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        // Campos que faltan o sobran.
        assert!(read_frame(&mut &[3u8, 0, 0, 0, KILL, 1, 2][..]).is_err());
        assert!(read_frame(&mut &[2u8, 0, 0, 0, LIST, 9][..]).is_err());
        // JSON roto.
        assert!(read_frame(&mut &[3u8, 0, 0, 0, SPAWN, b'{', b'x'][..]).is_err());
    }
}
