//! `posix_spawn` for `cy exec`: the child may start suspended, gets exactly the environment it
//! is given, and inherits only stdin, stdout, stderr and an optional fd 3
//! (`POSIX_SPAWN_CLOEXEC_DEFAULT`). Every signal starts with its default action and none is
//! blocked.
//!
//! `std::process` and tokio cannot start a process suspended, which is why this exists.

use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

unsafe extern "C" {
    fn posix_spawn_file_actions_addinherit_np(
        actions: *mut libc::posix_spawn_file_actions_t,
        fd: libc::c_int,
    ) -> libc::c_int;
}

/// Where the child's stdin comes from.
pub enum Stdin {
    /// cylinder's own stdin.
    Inherit,
    /// The read end of a pipe.
    Pipe(OwnedFd),
}

/// What to start.
pub struct Spec<'a> {
    /// The executable (an absolute path; no `PATH` search).
    pub program: &'a Path,
    /// The whole argv, `argv[0]` included.
    pub argv: &'a [String],
    /// The whole environment.
    pub env: &'a [(String, String)],
    /// The child's stdin.
    pub stdin: Stdin,
    /// The child's fd 3, if any.
    pub fd3: Option<OwnedFd>,
    /// Start the child suspended (resume it with [`Child::resume`]).
    pub suspended: bool,
}

/// How a child ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// It exited with this status.
    Code(i32),
    /// A signal killed it.
    Signal(i32),
}

/// A started child. Dropping it without [`Child::wait`] kills and reaps it.
#[derive(Debug)]
pub struct Child {
    pid: libc::pid_t,
    reaped: bool,
}

fn last_error(what: &str) -> io::Error {
    let e = io::Error::last_os_error();
    io::Error::new(e.kind(), format!("{what}: {e}"))
}

/// A pipe whose two ends are close-on-exec: `(read, write)`.
///
/// # Errors
///
/// `pipe(2)` fails.
pub fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as libc::c_int; 2];
    // SAFETY: `fds` has room for the two descriptors.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(last_error("pipe"));
    }
    // SAFETY: pipe(2) returned two new descriptors this function now owns.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    for fd in [&read, &write] {
        // SAFETY: `fd` is open.
        if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
            return Err(last_error("fcntl"));
        }
    }
    Ok((read, write))
}

/// Sets `O_NONBLOCK` on `fd`.
///
/// # Errors
///
/// `fcntl(2)` fails.
pub fn set_nonblocking(fd: &OwnedFd) -> io::Result<()> {
    // SAFETY: `fd` is open.
    let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
    if flags < 0 {
        return Err(last_error("fcntl"));
    }
    // SAFETY: as above.
    let rc = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) };
    if rc < 0 {
        return Err(last_error("fcntl"));
    }
    Ok(())
}

/// A close-on-exec duplicate numbered 10 or above, so a `dup2` onto 0 or 3 never targets the
/// descriptor itself.
fn high(fd: &OwnedFd) -> io::Result<OwnedFd> {
    // SAFETY: `fd` is open; F_DUPFD_CLOEXEC returns a new descriptor.
    let raw = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 10) };
    if raw < 0 {
        return Err(last_error("fcntl"));
    }
    // SAFETY: `raw` is a new descriptor this function owns.
    Ok(unsafe { OwnedFd::from_raw_fd(raw) })
}

fn cstring(bytes: &[u8]) -> io::Result<CString> {
    CString::new(bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL byte"))
}

struct Actions(libc::posix_spawn_file_actions_t);

impl Drop for Actions {
    fn drop(&mut self) {
        // SAFETY: initialized in `spawn`.
        unsafe { libc::posix_spawn_file_actions_destroy(&raw mut self.0) };
    }
}

struct Attrs(libc::posix_spawnattr_t);

impl Drop for Attrs {
    fn drop(&mut self) {
        // SAFETY: initialized in `spawn`.
        unsafe { libc::posix_spawnattr_destroy(&raw mut self.0) };
    }
}

fn check(what: &str, rc: libc::c_int) -> io::Result<()> {
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::new(
            io::Error::from_raw_os_error(rc).kind(),
            format!("{what}: {}", io::Error::from_raw_os_error(rc)),
        ))
    }
}

/// Starts `spec`.
///
/// # Errors
///
/// A path, argument or variable holds a NUL byte, or `posix_spawn` fails (for example the
/// program does not exist).
pub fn spawn(spec: Spec<'_>) -> io::Result<Child> {
    let program = cstring(spec.program.as_os_str().as_bytes())?;
    let argv: Vec<CString> = spec
        .argv
        .iter()
        .map(|a| cstring(a.as_bytes()))
        .collect::<io::Result<_>>()?;
    let env: Vec<CString> = spec
        .env
        .iter()
        .map(|(k, v)| cstring(format!("{k}={v}").as_bytes()))
        .collect::<io::Result<_>>()?;
    let mut argv_ptrs: Vec<*mut libc::c_char> =
        argv.iter().map(|a| a.as_ptr().cast_mut()).collect();
    argv_ptrs.push(std::ptr::null_mut());
    let mut env_ptrs: Vec<*mut libc::c_char> = env.iter().map(|a| a.as_ptr().cast_mut()).collect();
    env_ptrs.push(std::ptr::null_mut());

    let stdin = match &spec.stdin {
        Stdin::Inherit => None,
        Stdin::Pipe(fd) => Some(high(fd)?),
    };
    let fd3 = spec.fd3.as_ref().map(high).transpose()?;

    // SAFETY: zeroed storage is what posix_spawn_file_actions_init expects to initialize.
    let mut actions = Actions(unsafe { std::mem::zeroed() });
    // SAFETY: `actions.0` is valid storage.
    check("posix_spawn_file_actions_init", unsafe {
        libc::posix_spawn_file_actions_init(&raw mut actions.0)
    })?;
    // SAFETY: zeroed storage is what posix_spawnattr_init expects to initialize.
    let mut attrs = Attrs(unsafe { std::mem::zeroed() });
    // SAFETY: `attrs.0` is valid storage.
    check("posix_spawnattr_init", unsafe {
        libc::posix_spawnattr_init(&raw mut attrs.0)
    })?;

    // SAFETY: `actions` is initialized; the descriptors stay open until posix_spawn returns.
    unsafe {
        match &stdin {
            None => check(
                "inherit stdin",
                posix_spawn_file_actions_addinherit_np(&raw mut actions.0, 0),
            )?,
            Some(fd) => check(
                "stdin",
                libc::posix_spawn_file_actions_adddup2(&raw mut actions.0, fd.as_raw_fd(), 0),
            )?,
        }
        for fd in [1, 2] {
            check(
                "inherit stdout/stderr",
                posix_spawn_file_actions_addinherit_np(&raw mut actions.0, fd),
            )?;
        }
        if let Some(fd) = &fd3 {
            check(
                "fd 3",
                libc::posix_spawn_file_actions_adddup2(&raw mut actions.0, fd.as_raw_fd(), 3),
            )?;
        }
    }

    let mut flags = libc::POSIX_SPAWN_CLOEXEC_DEFAULT
        | libc::POSIX_SPAWN_SETSIGDEF
        | libc::POSIX_SPAWN_SETSIGMASK;
    if spec.suspended {
        flags |= libc::POSIX_SPAWN_START_SUSPENDED;
    }
    // SAFETY: `attrs` is initialized; the signal sets are plain storage filled by sigfillset and
    // sigemptyset.
    unsafe {
        let mut all: libc::sigset_t = std::mem::zeroed();
        let mut none: libc::sigset_t = std::mem::zeroed();
        libc::sigfillset(&raw mut all);
        libc::sigemptyset(&raw mut none);
        check(
            "posix_spawnattr_setsigdefault",
            libc::posix_spawnattr_setsigdefault(&raw mut attrs.0, &raw const all),
        )?;
        check(
            "posix_spawnattr_setsigmask",
            libc::posix_spawnattr_setsigmask(&raw mut attrs.0, &raw const none),
        )?;
        check(
            "posix_spawnattr_setflags",
            libc::posix_spawnattr_setflags(
                &raw mut attrs.0,
                libc::c_short::try_from(flags).unwrap_or_default(),
            ),
        )?;
    }

    let mut pid: libc::pid_t = 0;
    // SAFETY: every pointer is valid and NUL-terminated for the duration of the call.
    let rc = unsafe {
        libc::posix_spawn(
            &raw mut pid,
            program.as_ptr(),
            &raw const actions.0,
            &raw const attrs.0,
            argv_ptrs.as_ptr(),
            env_ptrs.as_ptr(),
        )
    };
    check(&format!("cannot start {}", spec.program.display()), rc)?;
    // The child has its copies; closing ours lets it see EOF once the writer closes.
    drop(spec.stdin);
    drop(spec.fd3);
    Ok(Child { pid, reaped: false })
}

impl Child {
    /// The process id.
    #[must_use]
    pub fn pid(&self) -> i32 {
        self.pid
    }

    fn signal(&self, signal: libc::c_int) -> io::Result<()> {
        // SAFETY: `pid` is our unreaped child, so the id cannot have been reused.
        if unsafe { libc::kill(self.pid, signal) } == 0 {
            Ok(())
        } else {
            Err(last_error("kill"))
        }
    }

    /// Resumes a child started suspended.
    ///
    /// # Errors
    ///
    /// `kill(2)` fails.
    pub fn resume(&self) -> io::Result<()> {
        self.signal(libc::SIGCONT)
    }

    /// Kills the child (`SIGKILL`) and reaps it.
    pub fn kill(mut self) {
        let _ = self.signal(libc::SIGKILL);
        let _ = self.reap();
    }

    fn reap(&mut self) -> io::Result<Exit> {
        let mut status: libc::c_int = 0;
        loop {
            // SAFETY: `pid` is our child; `status` is valid storage.
            let rc = unsafe { libc::waitpid(self.pid, &raw mut status, 0) };
            if rc == self.pid {
                break;
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                self.reaped = true;
                return Err(e);
            }
        }
        self.reaped = true;
        if libc::WIFEXITED(status) {
            Ok(Exit::Code(libc::WEXITSTATUS(status)))
        } else {
            Ok(Exit::Signal(libc::WTERMSIG(status)))
        }
    }

    /// Waits for the child to end.
    ///
    /// # Errors
    ///
    /// `waitpid(2)` fails.
    pub fn wait(mut self) -> io::Result<Exit> {
        self.reap()
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        if !self.reaped {
            let _ = self.signal(libc::SIGKILL);
            let _ = self.reap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[test]
    fn passes_fd3_and_only_the_given_env() {
        let (read, write) = pipe().unwrap();
        let script = "[ \"$(cat <&3)\" = from-the-pipe ] || exit 3; [ -z \"$HOME\" ] || exit 4; \
                      [ \"$ONLY\" = this ] || exit 5; for fd in 4 5 6 7 8 9; do \
                      (: >&$fd) 2>/dev/null && exit 6; done; exit 0";
        let argv = ["/bin/sh".to_owned(), "-c".to_owned(), script.to_owned()];
        let env = [("ONLY".to_owned(), "this".to_owned())];
        let child = spawn(Spec {
            program: Path::new("/bin/sh"),
            argv: &argv,
            env: &env,
            stdin: Stdin::Inherit,
            fd3: Some(read),
            suspended: true,
        })
        .unwrap();
        let mut w = std::fs::File::from(write);
        w.write_all(b"from-the-pipe").unwrap();
        drop(w);
        child.resume().unwrap();
        assert_eq!(child.wait().unwrap(), Exit::Code(0));
    }

    #[test]
    fn kill_reaps() {
        let argv = ["/bin/sleep".to_owned(), "30".to_owned()];
        let child = spawn(Spec {
            program: Path::new("/bin/sleep"),
            argv: &argv,
            env: &[],
            stdin: Stdin::Inherit,
            fd3: None,
            suspended: true,
        })
        .unwrap();
        child.kill();
        assert!(
            spawn(Spec {
                program: Path::new("/nonexistent"),
                argv: &argv,
                env: &[],
                stdin: Stdin::Inherit,
                fd3: None,
                suspended: false,
            })
            .is_err()
        );
    }
}
