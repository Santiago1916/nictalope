//! Peer identity verification over the Unix socket and daemon keys (see "Security" in daemon.rs).
//!
//! - [`same_user`]: the peer belongs to the same user (sufficient for the handshake and for
//!   recognizing and retiring a daemon from another version or binary).
//! - [`check`]: additionally verifies it runs this exact executable (macOS: `LOCAL_PEERPID` +
//!   `proc_pidpath`; Linux: `SO_PEERCRED` + `/proc/<pid>/exe`), used for real traffic.
//! - The daemon key lives in `<dir>/key` (0600, no symlink following) and is never placed in pane
//!   environments; each pane's key is returned in `Ready` and stored in `state.json`.
//!
//! None of this is a security boundary against a same-user process (see "Security" in daemon.rs):
//! it only raises the bar against mistakes and misbehaving processes.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

/// Returns the uid and pid of the peer process.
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

/// Executable path of a process.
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

/// Comparable path: symlinks resolved and without the " (deleted)" suffix Linux appends when the
/// binary was replaced in place (an in-place update still counts as "the same nictalope").
fn normal(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    let p = match s.strip_suffix(" (deleted)") {
        Some(rest) => PathBuf::from(rest),
        None => p.clone(),
    };
    std::fs::canonicalize(&p).unwrap_or(p)
}

/// Current executable path, normalized for comparison against the peer.
pub fn own_exe() -> io::Result<PathBuf> {
    std::env::current_exe().map(normal)
}

/// A pid that is safe to signal: neither 0 (`SO_PEERCRED` returns 0 if the peer is in another
/// pid namespace, and `kill(0, ...)` signals our entire process group), nor 1, nor negative,
/// nor our own pid.
pub fn signalable(pid: i32) -> bool {
    pid > 1 && pid as u32 != std::process::id()
}

/// Verifies the peer belongs to the same user (with a valid signalable pid). Returns its pid.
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

/// Checks whether `pid` is running `exe`. Returns `Err` if it could not be determined (distinct
/// from a definite "no").
pub fn runs(pid: i32, exe: &Path) -> io::Result<(bool, PathBuf)> {
    let theirs = normal(exe_of(pid)?);
    Ok((theirs == exe, theirs))
}

/// Verifies the peer belongs to the same user and runs this exact executable. Returns its pid.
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

/// Generates a new 256-bit hex key from the system CSPRNG.
pub fn new_key() -> String {
    format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
}

/// Constant-time key comparison (does not short-circuit on the first differing byte).
pub fn same_key(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && !a.is_empty() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Opens (or creates) a file in the daemon directory with mode 0600 without following symlinks.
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

/// Writes the daemon key (replacing any previous file).
pub fn write_key(path: &Path, key: &str) -> io::Result<()> {
    let _ = std::fs::remove_file(path);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(path)?;
    f.write_all(key.as_bytes())
}

/// Reads the daemon key: must be a regular file owned by the current user, mode 0600, not a symlink.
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
        // With a different expected executable, verification fails.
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
        // Symlinks are not followed.
        let link = dir.join("link");
        std::os::unix::fs::symlink(&p, &link).unwrap();
        assert!(read_key(&link).is_err());
        assert!(open_private(&link, true).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
