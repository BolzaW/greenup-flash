#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
#[cfg(unix)]
use std::path::{Path, PathBuf};

/// Paire PTY POSIX adaptée aux outils vérifiant l'exclusivité du port (`/proc/<pid>/fd`).
///
/// Contrairement à un simulateur classique qui garde le descripteur esclave ouvert,
/// `PtyPair` configure le terminal en mode raw puis **ferme immédiatement `slave`**
/// tout en conservant `master` ouvert : le nœud `/dev/pts/N` reste accessible pour
/// `greenup-flash` et `avrdude`, sans apparaître comme détenu par le processus simulateur.
#[cfg(unix)]
pub struct PtyPair {
    pub master: OwnedFd,
    pub slave_path: PathBuf,
    pub symlink_path: Option<PathBuf>,
}

#[cfg(unix)]
impl PtyPair {
    pub fn new(symlink: Option<&Path>) -> std::io::Result<Self> {
        let mut master_fd: libc::c_int = -1;
        let mut slave_fd: libc::c_int = -1;

        let res = unsafe {
            libc::openpty(
                &mut master_fd,
                &mut slave_fd,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };

        if res != 0 {
            return Err(std::io::Error::last_os_error());
        }

        let master = unsafe { OwnedFd::from_raw_fd(master_fd) };
        let slave = unsafe { OwnedFd::from_raw_fd(slave_fd) };

        let slave_path = {
            #[cfg(any(target_os = "linux", target_os = "android"))]
            unsafe {
                let mut buf = [0u8; 256];
                if libc::ptsname_r(
                    master.as_raw_fd(),
                    buf.as_mut_ptr() as *mut libc::c_char,
                    buf.len(),
                ) != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                let cstr = std::ffi::CStr::from_ptr(buf.as_ptr() as *const libc::c_char);
                PathBuf::from(cstr.to_string_lossy().into_owned())
            }
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            unsafe {
                static PTSNAME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
                let _guard = PTSNAME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                let ptr = libc::ptsname(master.as_raw_fd());
                if ptr.is_null() {
                    return Err(std::io::Error::last_os_error());
                }
                let cstr = std::ffi::CStr::from_ptr(ptr);
                PathBuf::from(cstr.to_string_lossy().into_owned())
            }
        };

        // Passage en mode raw (aucun echo, aucune traduction \r/\n) avant fermeture de `slave`
        unsafe {
            let mut termios: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(master.as_raw_fd(), &mut termios) == 0 {
                libc::cfmakeraw(&mut termios);
                libc::tcsetattr(master.as_raw_fd(), libc::TCSANOW, &termios);
            }
            if libc::tcgetattr(slave.as_raw_fd(), &mut termios) == 0 {
                libc::cfmakeraw(&mut termios);
                libc::tcsetattr(slave.as_raw_fd(), libc::TCSANOW, &termios);
            }
        }

        // Fermeture volontaire de `slave` pour ne pas déclencher `ensure_port_not_in_use()`
        drop(slave);

        let mut symlink_path = None;
        if let Some(link) = symlink {
            if link.exists() || fs::symlink_metadata(link).is_ok() {
                let _ = fs::remove_file(link);
            }
            std::os::unix::fs::symlink(&slave_path, link)?;
            symlink_path = Some(link.to_path_buf());
        }

        Ok(Self {
            master,
            slave_path,
            symlink_path,
        })
    }

    pub fn new_anonymous() -> std::io::Result<Self> {
        Self::new(None)
    }

    /// Retourne le chemin public du port (lien symbolique si configuré, sinon `/dev/pts/N`).
    pub fn client_path(&self) -> &Path {
        self.symlink_path.as_deref().unwrap_or(&self.slave_path)
    }

    pub fn try_clone_master(&self) -> std::io::Result<OwnedFd> {
        self.master.try_clone()
    }
}

#[cfg(unix)]
impl Drop for PtyPair {
    fn drop(&mut self) {
        if let Some(ref link) = self.symlink_path
            && (link.exists() || fs::symlink_metadata(link).is_ok())
        {
            let _ = fs::remove_file(link);
        }
    }
}

#[cfg(not(unix))]
pub struct PtyPair;

#[cfg(not(unix))]
impl PtyPair {
    pub fn new(_symlink: Option<&std::path::Path>) -> std::io::Result<Self> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "PTY simulation is only supported on Linux / WSL / Unix systems",
        ))
    }

    pub fn new_anonymous() -> std::io::Result<Self> {
        Self::new(None)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::time::Duration;

    #[test]
    fn pty_allows_reopen_cycles_and_does_not_hold_slave_fd() {
        let pty = PtyPair::new_anonymous().expect("openpty must succeed");
        let path = pty.slave_path.clone();

        // Verifie qu'aucun FD du processus courant ne pointe sur slave_path
        let fds = fs::read_dir("/proc/self/fd").unwrap();
        for fd in fds.flatten() {
            if let Ok(target) = fs::read_link(fd.path()) {
                assert_ne!(target, path, "simulator must not keep slave PTY open");
            }
        }

        let mut master = fs::File::from(pty.try_clone_master().unwrap());

        // Session 1
        let mut s1 = serialport::new(path.to_str().unwrap(), 115_200)
            .timeout(Duration::from_millis(200))
            .open()
            .unwrap();
        s1.write_all(b"ping\r").unwrap();
        s1.flush().unwrap();
        let mut buf = [0u8; 16];
        let n = master.read(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"ping\r");
        drop(s1);

        // Session 2 (simule le relais SerialSession -> avrdude)
        let mut s2 = serialport::new(path.to_str().unwrap(), 115_200)
            .timeout(Duration::from_millis(200))
            .open()
            .unwrap();
        s2.write_all(&[0x1B, 0x01]).unwrap();
        s2.flush().unwrap();
        let n = master.read(&mut buf).unwrap();
        assert_eq!(&buf[..n], &[0x1B, 0x01]);
    }
}
