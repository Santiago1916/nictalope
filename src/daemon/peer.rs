//! Quién está del otro lado del socket, y las claves del daemon (ver «Seguridad» en daemon.rs).
//!
//! - [`same_user`]: el par es del mismo usuario (alcanza para el saludo y para reconocer y retirar
//!   un daemon de otra versión o de otro binario).
//! - [`check`]: además corre este mismo ejecutable (macOS: `LOCAL_PEERPID` + `proc_pidpath`;
//!   Linux: `SO_PEERCRED` + `/proc/<pid>/exe`), para el tráfico de verdad.
//! - La clave del daemon vive en `<carpeta>/key` (0600, sin seguir enlaces) y nunca va al entorno
//!   de los paneles; la de cada panel sale en `Ready` y la guarda state.json.
//!
//! Nada de esto es una barrera contra un proceso del mismo usuario (ver «Seguridad» en
//! daemon.rs): solo sube la vara contra errores y procesos torpes.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

/// uid y pid del proceso del otro lado.
pub fn cred(s: &UnixStream) -> io::Result<(u32, i32)> {
    let fd = s.as_raw_fd();
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let r = unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_PEERCRED, &mut cred as *mut _ as *mut _, &mut len) };
        if r != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((cred.uid, cred.pid))
    }
    #[cfg(target_os = "macos")]
    {
        let (mut uid, mut gid) = (0, 0);
        if unsafe { libc::getpeereid(fd, &mut uid, &mut gid) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut pid: libc::pid_t = 0;
        let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
        let r = unsafe { libc::getsockopt(fd, libc::SOL_LOCAL, libc::LOCAL_PEERPID, &mut pid as *mut _ as *mut _, &mut len) };
        if r != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((uid, pid))
    }
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
    {
        let _ = fd;
        Err(io::Error::new(io::ErrorKind::Unsupported, "el daemon solo corre en macOS y Linux"))
    }
}

/// Ejecutable de un proceso.
pub fn exe_of(pid: i32) -> io::Result<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr() as *mut _, buf.len() as u32) };
        if n <= 0 {
            return Err(io::Error::last_os_error());
        }
        buf.truncate(n as usize);
        use std::os::unix::ffi::OsStringExt;
        Ok(PathBuf::from(std::ffi::OsString::from_vec(buf)))
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        std::fs::read_link(format!("/proc/{pid}/exe"))
    }
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
    {
        let _ = pid;
        Err(io::Error::new(io::ErrorKind::Unsupported, "sin forma de ver el ejecutable del par"))
    }
}

/// Ruta comparable: sin enlaces y sin el « (deleted)» que pone Linux si el binario se reemplazó
/// (una actualización en el mismo lugar sigue siendo «el mismo nictalope»).
fn normal(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    let p = match s.strip_suffix(" (deleted)") {
        Some(rest) => PathBuf::from(rest),
        None => p.clone(),
    };
    std::fs::canonicalize(&p).unwrap_or(p)
}

/// Este ejecutable, para compararlo con el del par.
pub fn own_exe() -> io::Result<PathBuf> {
    std::env::current_exe().map(normal)
}

/// Un pid al que se le puede mandar una señal: ni 0 (`SO_PEERCRED` lo da si el par está en otro
/// espacio de pids, y `kill(0, …)` es «a todo mi grupo»), ni 1, ni negativo, ni el propio.
pub fn signalable(pid: i32) -> bool {
    pid > 1 && pid as u32 != std::process::id()
}

/// El par es del mismo usuario (y tiene un pid que se puede señalar). Devuelve su pid.
pub fn same_user(s: &UnixStream) -> io::Result<i32> {
    let (uid, pid) = cred(s)?;
    if uid != unsafe { libc::getuid() } {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "el par es de otro usuario"));
    }
    if pid <= 1 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("pid del par inválido ({pid})")));
    }
    Ok(pid)
}

/// ¿El proceso `pid` corre `exe`? `Err` si no se pudo saber (que no es lo mismo que «no»).
pub fn runs(pid: i32, exe: &Path) -> io::Result<(bool, PathBuf)> {
    let theirs = normal(exe_of(pid)?);
    Ok((theirs == exe, theirs))
}

/// El par es del mismo usuario y corre este mismo ejecutable. Devuelve su pid.
pub fn check(s: &UnixStream, exe: &Path) -> io::Result<i32> {
    let pid = same_user(s)?;
    match runs(pid, exe) {
        Ok((true, _)) => Ok(pid),
        Ok((false, theirs)) => {
            Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("el par no es este nictalope ({})", theirs.display())))
        }
        Err(e) => Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("no se sabe qué corre el par: {e}"))),
    }
}

/// Clave nueva (256 bits del generador del sistema, en hexadecimal).
pub fn new_key() -> String {
    format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
}

/// Comparación que no se corta en el primer byte distinto.
pub fn same_key(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && !a.is_empty() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Abre (o crea) un archivo de la carpeta del daemon sin seguir enlaces, en 0600.
pub fn open_private(path: &Path, append: bool) -> io::Result<File> {
    let mut o = std::fs::OpenOptions::new();
    o.create(true).mode(0o600).custom_flags(libc::O_NOFOLLOW);
    if append {
        o.append(true);
    } else {
        o.write(true).truncate(false);
    }
    o.open(path)
}

/// Escribe la clave del daemon (reemplaza la anterior).
pub fn write_key(path: &Path, key: &str) -> io::Result<()> {
    let _ = std::fs::remove_file(path);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(path)?;
    f.write_all(key.as_bytes())
}

/// Lee la clave del daemon: tiene que ser un archivo tuyo, 0600 y no un enlace.
pub fn read_key(path: &Path) -> io::Result<String> {
    let mut f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path)?;
    let meta = f.metadata()?;
    if !meta.is_file() || meta.uid() != unsafe { libc::getuid() } || meta.mode() & 0o077 != 0 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "la clave del daemon no es privada"));
    }
    let mut s = String::new();
    f.read_to_string(&mut s)?;
    Ok(s.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_signal_ourselves_or_the_group() {
        assert!(!signalable(0));
        assert!(!signalable(1));
        assert!(!signalable(-5));
        assert!(!signalable(std::process::id() as i32));
        assert!(signalable(std::process::id() as i32 + 1));
    }

    #[test]
    fn keys() {
        let a = new_key();
        assert_eq!(a.len(), 64);
        assert_ne!(a, new_key());
        assert!(same_key(&a, &a.clone()));
        assert!(!same_key(&a, &new_key()));
        assert!(!same_key("", ""));
        assert!(!same_key("ab", "abc"));
    }

    #[test]
    fn our_own_process_is_ourselves() {
        let (a, b) = UnixStream::pair().unwrap();
        let exe = own_exe().unwrap();
        assert_eq!(check(&a, &exe).unwrap(), std::process::id() as i32);
        let _ = b;
        // Con otro ejecutable esperado, no pasa.
        assert!(check(&a, Path::new("/bin/sh")).is_err());
    }

    #[test]
    fn key_file_must_be_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("nd-key-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("key");
        write_key(&p, "abc").unwrap();
        assert_eq!(read_key(&p).unwrap(), "abc");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_key(&p).is_err());
        // Un enlace no se sigue.
        let link = dir.join("link");
        std::os::unix::fs::symlink(&p, &link).unwrap();
        assert!(read_key(&link).is_err());
        assert!(open_private(&link, true).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
