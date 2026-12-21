//! The sandbox on Linux, with bubblewrap.

use super::{Doors, Plan, PORT};
use crate::client::{Error, Result};
use socket2::{Domain, Socket, Type};
use std::{ffi::CStr, io::{self, ErrorKind, Seek, Write}, net::SocketAddr, os::{fd::{AsRawFd, FromRawFd, OwnedFd, RawFd}, unix::process::CommandExt}, process::Stdio};
use tokio::{io::{AsyncReadExt, AsyncWriteExt, Interest}, net::{TcpListener, TcpSocket, UnixStream}, process::{Child, ChildStderr, ChildStdin, ChildStdout, Command}};

/// A program in the sandbox. It ends when this is dropped, with everything it has started.
pub struct Caged { child: Child, stdin: Option<ChildStdin>, stdout: ChildStdout, stderr: Option<ChildStderr>, /// The beginning of what it said about problems.
    complaints: Vec<u8>, doors: Option<UnixStream> }

pub fn start(p: &Plan) -> Result<Caged> {
    let mut c = Command::new("bwrap");
    // `--clearenv` is only for the program. Bwrap itself is in there too, and everybody in there can read what it was started with.
    c.env_clear().env("PATH", "/usr/local/bin:/usr/bin:/bin");
    c.args(["--unshare-user", "--unshare-all", "--disable-userns", "--die-with-parent", "--new-session", "--cap-drop", "ALL", "--clearenv", "--uid", "1000", "--gid", "1000", "--hostname", "sandbox"]);
    c.args(["--ro-bind", "/usr", "/usr"]);
    // On most systems these are only links into /usr.
    for d in ["/bin", "/sbin", "/lib", "/lib32", "/lib64"] {
        match std::fs::read_link(d) { Ok(to) => { c.arg("--symlink").arg(to).arg(d); } Err(_) => { c.args(["--ro-bind-try", d, d]); } }
    }
    for f in ["/etc/ld.so.cache", "/etc/alternatives", "/etc/localtime"] { c.args(["--ro-bind-try", f, f]); }
    c.args(["--proc", "/proc", "--dev", "/dev", "--size", &(p.tmp_mb << 20).to_string(), "--tmpfs", "/tmp"]);
    for (from, to) in p.files { c.args(["--ro-bind", from, to]); }
    if let Some((from, to)) = p.folder { c.args(["--bind", from, to]); }
    // Both are open until the program has started, and then only there.
    let mut texts = Vec::new();
    for (at, t) in p.texts { let f = memory_file(t.as_bytes())?; c.args(["--ro-bind-data", &f.as_raw_fd().to_string(), at]); texts.push(f) }
    // Only a program in there can open the ends of its network. So this app goes in first, hands them out to itself
    // and then becomes the other program.
    // Limits for the number of its processes also only work in there, where the sandbox counts them by itself.
    let (mut doors, mut theirs) = (None, None);
    if p.calls.is_some() {
        let (a, b) = std::os::unix::net::UnixStream::pair().map_err(failed)?;
        a.set_nonblocking(true).map_err(failed)?;
        (doors, theirs) = (Some(UnixStream::from_std(a).map_err(failed)?), Some(b));
    }
    let helped = p.calls.is_some() || p.tasks.is_some();
    if helped { c.arg("--ro-bind").arg(myself()?).arg(INSIDE); }
    let rules = memory_file(&rules(p.alone))?;
    c.args(["--seccomp", &rules.as_raw_fd().to_string()]);
    c.args(["--remount-ro", "/dev", "--remount-ro", "/", "--chdir", "/tmp", "--setenv", "HOME", "/tmp", "--setenv", "PATH", "/usr/bin:/bin", "--setenv", "LANG", "C.UTF-8"]);
    for (k, v) in p.env { c.args(["--setenv", k, v]); }
    c.arg("--");
    if helped { c.args([INSIDE, "--inside", &p.tasks.unwrap_or(0).to_string(), &theirs.as_ref().map_or(0, AsRawFd::as_raw_fd).to_string(), &p.calls.unwrap_or(0).to_string()]); }
    c.args(p.run);
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let (memory, most) = (p.memory_mb.map(|m| m << 20), p.most);
    // Everything is opened close-on-exec, and only this child keeps what it needs across exec. So a program that
    // another start runs at the same moment can never get these, should starts ever happen on more than one thread.
    let mut keep = [-1; 8];
    for (k, fd) in keep.iter_mut().zip(texts.iter().map(AsRawFd::as_raw_fd).chain([rules.as_raw_fd()]).chain(theirs.as_ref().map(AsRawFd::as_raw_fd))) { *k = fd }
    if texts.len() + 1 + usize::from(theirs.is_some()) > keep.len() { return Err(failed("too many files for the sandbox")) }
    // SAFETY: after the fork, this only makes system calls, and allocates nothing.
    unsafe { c.pre_exec(move || {
        for fd in keep.into_iter().filter(|&fd| fd >= 0) { if libc::fcntl(fd, libc::F_SETFD, 0) < 0 { return Err(io::Error::last_os_error()) } }
        modest(memory, most);
        Ok(())
    }); }
    let mut child = c.spawn().map_err(|e| if e.kind() == ErrorKind::NotFound { Error { code: "sandbox_missing", detail: "bwrap was not found".into() } } else { failed(e) })?;
    drop((texts, rules, theirs));
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    Ok(Caged { child, stdin, stdout: stdout.ok_or_else(|| failed("no output"))?, stderr, complaints: Vec::new(), doors })
}

const INSIDE: &str = "/inside";

/// The file of this app. After an update, the new one is in the place of the old one.
#[cfg(not(test))]
fn myself() -> Result<String> {
    let at = std::env::current_exe().map_err(failed)?.to_string_lossy().into_owned();
    Ok(at.strip_suffix(" (deleted)").map_or(at.clone(), str::to_owned))
}

/// Tests are another program, which doesn't know `--inside`. Cargo puts the app one folder above them.
#[cfg(test)]
fn myself() -> Result<String> { let at = std::env::current_exe().map_err(failed)?; Ok(at.ancestors().nth(2).ok_or_else(|| failed("no folder"))?.join("chattower").to_string_lossy().into_owned()) }
#[cfg(test)]
pub fn can_test() -> bool { myself().is_ok_and(|p| std::path::Path::new(&p).exists()) }

/// What this app does when it was started in the sandbox: it limits the processes, opens the network and
/// becomes the program. Only comes back if something went wrong.
pub fn inside(mut args: impl Iterator<Item = String>) -> String {
    let mut number = || args.next().and_then(|a| a.parse::<u16>().ok()).ok_or(ErrorKind::InvalidInput);
    let mut go = || -> io::Result<()> {
        let (tasks, to, calls) = (number()?, number()?, number()?);
        if tasks > 0 {
            let l = libc::rlimit { rlim_cur: tasks.into(), rlim_max: tasks.into() };
            // SAFETY: a plain system call on a value that lives long enough.
            if unsafe { libc::setrlimit(libc::RLIMIT_NPROC, &l) } < 0 { return Err(io::Error::last_os_error()) }
        }
        if to == 0 { return Ok(()) }
        let mut all = Vec::new();
        for _ in 0..=calls {
            let s = Socket::new(Domain::IPV4, Type::STREAM, None)?;
            s.set_nonblocking(true)?;
            // Linux counts these buffers as the app's memory.
            s.set_recv_buffer_size(16 * 1024)?;
            s.set_send_buffer_size(16 * 1024)?;
            all.push(s);
        }
        all[0].bind(&SocketAddr::from(([127, 0, 0, 1], PORT)).into())?;
        all[0].listen(8)?;
        // SAFETY: `start` has opened it for this process, and nobody else uses it.
        let to = unsafe { OwnedFd::from_raw_fd(to.into()) };
        hand_out(to.as_raw_fd(), &all.iter().map(AsRawFd::as_raw_fd).collect::<Vec<_>>())
    };
    let done: io::Result<()> = go().and_then(|()| { let p = args.next().ok_or(ErrorKind::InvalidInput)?; Err(std::process::Command::new(p).args(args).exec()) });
    done.err().map_or(String::new(), |e| e.to_string())
}

/// Room for the descriptors that come with a message: up to 12.
type Extra = [u64; 8];

fn message(io: &mut libc::iovec, extra: &mut Extra, len: usize) -> libc::msghdr {
    // SAFETY: all zeros is an empty message.
    let mut m: libc::msghdr = unsafe { std::mem::zeroed() };
    (m.msg_iov, m.msg_iovlen, m.msg_control, m.msg_controllen) = (io, 1, extra.as_mut_ptr().cast(), len as _);
    m
}

fn hand_out(to: RawFd, all: &[RawFd]) -> io::Result<()> {
    let (mut byte, mut extra, size) = (0u8, Extra::default(), std::mem::size_of_val(all));
    if size > 48 { return Err(ErrorKind::InvalidInput.into()) }
    let mut io = libc::iovec { iov_base: (&raw mut byte).cast(), iov_len: 1 };
    // SAFETY: `extra` is large enough for the header and `size` bytes, and everything lives until the call is over.
    unsafe {
        let m = message(&mut io, &mut extra, libc::CMSG_SPACE(size as u32) as usize);
        let h = libc::CMSG_FIRSTHDR(&m);
        ((*h).cmsg_level, (*h).cmsg_type, (*h).cmsg_len) = (libc::SOL_SOCKET, libc::SCM_RIGHTS, libc::CMSG_LEN(size as u32) as _);
        std::ptr::copy_nonoverlapping(all.as_ptr().cast::<u8>(), libc::CMSG_DATA(h), size);
        if libc::sendmsg(to, &m, 0) < 0 { return Err(io::Error::last_os_error()) }
    }
    Ok(())
}

/// What `hand_out` has sent. Nothing if the other side ended without it.
fn take_in(from: RawFd) -> io::Result<Vec<OwnedFd>> {
    let (mut byte, mut extra, mut all) = (0u8, Extra::default(), Vec::new());
    let mut io = libc::iovec { iov_base: (&raw mut byte).cast(), iov_len: 1 };
    // SAFETY: Linux says how much it has written, and every descriptor in there is new and belongs to nobody else.
    unsafe {
        let mut m = message(&mut io, &mut extra, std::mem::size_of::<Extra>());
        if libc::recvmsg(from, &mut m, libc::MSG_CMSG_CLOEXEC) < 0 { return Err(io::Error::last_os_error()) }
        let h = libc::CMSG_FIRSTHDR(&m);
        if !h.is_null() && ((*h).cmsg_level, (*h).cmsg_type) == (libc::SOL_SOCKET, libc::SCM_RIGHTS) {
            let n = ((*h).cmsg_len as usize - libc::CMSG_LEN(0) as usize) / std::mem::size_of::<RawFd>();
            for i in 0..n { all.push(OwnedFd::from_raw_fd(std::ptr::read_unaligned(libc::CMSG_DATA(h).cast::<RawFd>().add(i)))) }
        }
    }
    Ok(all)
}

fn failed(e: impl ToString) -> Error { Error { code: "sandbox_failed", detail: e.to_string() } }

/// Whether what bwrap said means that the sandbox itself failed, and why.
fn judge(said: String) -> Option<Error> {
    if !said.lines().any(|l| l.starts_with("bwrap: ")) { return None }
    // A seccomp filter answers ENOSYS to system calls that bwrap needs. systemd's RestrictSUIDSGID=, which
    // DynamicUser= always turns on, does that to openat2, and bwrap 0.13 has no way around it.
    let code = if said.contains("Function not implemented") { "sandbox_blocked" } else { "sandbox_failed" };
    Some(Error { code, detail: said })
}

/// When memory or processor time runs out, the sandbox has to suffer, and not the app or the rest of the computer.
fn modest(memory: Option<u64>, most: Option<(u64, u64)>) {
    const SCORE: &CStr = c"/proc/self/oom_score_adj";
    let set = |what, n, most| { let l = libc::rlimit { rlim_cur: n, rlim_max: most }; unsafe { libc::setrlimit(what, &l) } };
    // SAFETY: plain system calls on values that live long enough.
    unsafe {
        let f = libc::open(SCORE.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
        if f >= 0 { libc::write(f, c"1000".as_ptr().cast(), 4); libc::close(f); }
        libc::nice(10);
    }
    set(libc::RLIMIT_CORE, 0, 0);
    if let Some(m) = memory { set(libc::RLIMIT_AS, m, m); }
    // A moment later than the warning, the end comes without one.
    if let Some((bytes, seconds)) = most { set(libc::RLIMIT_FSIZE, bytes, bytes); set(libc::RLIMIT_CPU, seconds, seconds + 2); }
}

/// A file that only exists in memory, closed on exec: `start` hands it to its own child only.
fn memory_file(b: &[u8]) -> Result<std::fs::File> {
    // SAFETY: the name is a valid C string, and nobody else owns the new descriptor.
    let mut f = unsafe {
        let fd = libc::memfd_create(c"sandbox".as_ptr(), libc::MFD_CLOEXEC);
        if fd < 0 { return Err(failed(std::io::Error::last_os_error())) }
        std::fs::File::from_raw_fd(fd)
    };
    f.write_all(b).and_then(|()| f.rewind()).map_err(failed)?;
    Ok(f)
}

/// Parts of Linux that no program needs for what we let it do, and where most ways out of a sandbox were found.
const REFUSED: &[libc::c_long] = &[
    libc::SYS_ptrace, libc::SYS_process_vm_readv, libc::SYS_process_vm_writev, libc::SYS_keyctl, libc::SYS_add_key, libc::SYS_request_key, libc::SYS_bpf,
    libc::SYS_perf_event_open, libc::SYS_userfaultfd, libc::SYS_io_uring_setup, libc::SYS_io_uring_enter, libc::SYS_io_uring_register, libc::SYS_mount,
    libc::SYS_umount2, libc::SYS_pivot_root, libc::SYS_chroot, libc::SYS_move_mount, libc::SYS_open_tree, libc::SYS_fsopen, libc::SYS_fsconfig, libc::SYS_fsmount,
    libc::SYS_fspick, libc::SYS_mount_setattr, libc::SYS_unshare, libc::SYS_setns, libc::SYS_open_by_handle_at, libc::SYS_name_to_handle_at, libc::SYS_kexec_load,
    libc::SYS_init_module, libc::SYS_finit_module, libc::SYS_delete_module, libc::SYS_swapon, libc::SYS_swapoff, libc::SYS_reboot, libc::SYS_acct, libc::SYS_syslog, libc::SYS_quotactl,
];
#[cfg(target_arch = "x86_64")]
const ARCH: u32 = 0xc000_003e;
#[cfg(target_arch = "aarch64")]
const ARCH: u32 = 0xc000_00b7;

/// The same for the kernel: a small program that it runs before every system call. With `single`, the
/// program can have threads but no other processes, and no memory that its limit doesn't count.
fn rules(single: bool) -> Vec<u8> {
    const LOAD: u16 = 0x20;
    const EQUAL: u16 = 0x15;
    const AT_LEAST: u16 = 0x35;
    const ANY_BIT: u16 = 0x45;
    const RETURN: u16 = 0x06;
    const ALLOW: u32 = 0x7fff_0000;
    const KILL: u32 = 0x8000_0000;
    const ERROR: u32 = 0x0005_0000;
    const REFUSE: u32 = ERROR | libc::EPERM as u32;
    // Code, how many steps to skip if it is true and if it isn't, and a number.
    let mut all: Vec<(u16, u8, u8, u32)> = vec![(LOAD, 0, 0, 4), (EQUAL, 1, 0, ARCH), (RETURN, 0, 0, KILL), (LOAD, 0, 0, 0)];
    // The numbers from here on are another way to call the same things.
    all.extend([(AT_LEAST, 0, 1, 0x4000_0000), (RETURN, 0, 0, REFUSE)]);
    for n in REFUSED { all.extend([(EQUAL, 0, 1, *n as u32), (RETURN, 0, 0, REFUSE)]) }
    if single {
        for n in [libc::SYS_memfd_create, libc::SYS_memfd_secret, libc::SYS_shmget, libc::SYS_msgget] { all.extend([(EQUAL, 0, 1, n as u32), (RETURN, 0, 0, REFUSE)]) }
        #[cfg(target_arch = "x86_64")]
        for n in [libc::SYS_fork, libc::SYS_vfork] { all.extend([(EQUAL, 0, 1, n as u32), (RETURN, 0, 0, REFUSE)]) }
        // Its wishes are out of sight here. Programs then use the older `clone`.
        all.extend([(EQUAL, 0, 1, libc::SYS_clone3 as u32), (RETURN, 0, 0, ERROR | libc::ENOSYS as u32)]);
        all.extend([(EQUAL, 0, 4, libc::SYS_clone as u32), (LOAD, 0, 0, 16), (ANY_BIT, 1, 0, libc::CLONE_THREAD as u32), (RETURN, 0, 0, REFUSE), (RETURN, 0, 0, ALLOW)]);
    }
    // Of sockets, only local ones, IPv4 and IPv6, which lead nowhere without a network.
    all.extend([(EQUAL, 1, 0, libc::SYS_socket as u32), (RETURN, 0, 0, ALLOW), (LOAD, 0, 0, 16)]);
    for kind in [libc::AF_UNIX, libc::AF_INET, libc::AF_INET6] { all.extend([(EQUAL, 0, 1, kind as u32), (RETURN, 0, 0, ALLOW)]) }
    all.push((RETURN, 0, 0, REFUSE));
    all.into_iter().flat_map(|(code, yes, no, k)| { let (c, k) = (code.to_ne_bytes(), k.to_ne_bytes()); [c[0], c[1], yes, no, k[0], k[1], k[2], k[3]] }).collect()
}

impl Caged {
    /// Waits for the ends of its network. `None` if it has ended before.
    pub async fn doors(&mut self) -> Option<Doors> {
        let s = self.doors.take()?;
        let mut all = loop {
            s.readable().await.ok()?;
            match s.try_io(Interest::READABLE, || take_in(s.as_raw_fd())) { Err(e) if e.kind() == ErrorKind::WouldBlock => {} r => break r.ok()?.into_iter() }
        };
        let listener = TcpListener::from_std(all.next()?.into()).ok()?;
        Some((listener, all.map(|s| TcpSocket::from_std_stream(s.into())).collect()))
    }

    pub async fn write(&mut self, b: &[u8]) -> std::io::Result<()> { match &mut self.stdin { Some(i) => i.write_all(b).await, None => Ok(()) } }
    /// Says that nothing else comes.
    pub fn close(&mut self) { self.stdin = None }

    /// Adds more of its output to `out`; `false` at the end. Nothing is lost when this is dropped while it waits.
    pub async fn read(&mut self, out: &mut Vec<u8>) -> std::io::Result<bool> {
        let (mut b, mut e) = ([0; 4096], [0; 512]);
        loop {
            let n = tokio::select! {
                biased;
                n = async { match &mut self.stderr { Some(s) => s.read(&mut e).await, None => std::future::pending().await } } => Err(n.unwrap_or(0)),
                n = self.stdout.read(&mut b) => Ok(n?),
            };
            match n {
                Ok(n) => { out.extend_from_slice(&b[..n]); return Ok(n > 0) }
                Err(0) => self.stderr = None,
                Err(n) => { let room = 2048usize.saturating_sub(self.complaints.len()); self.complaints.extend_from_slice(&e[..n.min(room)]) }
            }
        }
    }

    /// What went wrong, if the sandbox itself did. Call it when there is no more output.
    pub async fn problem(&mut self) -> Option<Error> {
        if let Some(s) = &mut self.stderr { let _ = s.take(2048).read_to_end(&mut self.complaints).await; }
        judge(self.complaints())
    }
    pub fn complaints(&self) -> String { String::from_utf8_lossy(&self.complaints).trim().into() }

    /// How it ended: 0 is good, and more than 128 is the signal that stopped it.
    pub async fn code(&mut self) -> i32 { self.child.wait().await.ok().and_then(|s| s.code()).unwrap_or(137) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_filtered_system_call_is_told_apart() {
        assert_eq!(super::judge("bwrap: Can't open source /usr: Function not implemented".into()).map(|e| e.code), Some("sandbox_blocked"));
        assert_eq!(super::judge("bwrap: setting up uid map: Permission denied".into()).map(|e| e.code), Some("sandbox_failed"));
        assert!(super::judge("python3: can't open file".into()).is_none());
    }

    use super::*;
    #[test]
    fn sockets_travel() {
        let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        hand_out(a.as_raw_fd(), &[l.as_raw_fd(), b.as_raw_fd()]).unwrap();
        let mut all = take_in(b.as_raw_fd()).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(std::net::TcpListener::from(all.remove(0)).local_addr().unwrap(), l.local_addr().unwrap());
        assert!(hand_out(a.as_raw_fd(), &[0; 13]).is_err());
        drop(a);
        assert!(take_in(b.as_raw_fd()).unwrap().is_empty());
    }
    /// Follows the rules like the kernel does.
    fn judge(call: libc::c_long, arch: u32, arg: i32) -> u32 { judge_as(false, call, arch, arg) }
    fn judge_as(single: bool, call: libc::c_long, arch: u32, arg: i32) -> u32 {
        let (r, mut at, mut a) = (rules(single), 0, 0u32);
        loop {
            let s = &r[at * 8..at * 8 + 8];
            let k = u32::from_ne_bytes(s[4..8].try_into().unwrap());
            at += 1;
            let jump = |yes| if yes { s[2] } else { s[3] } as usize;
            match u16::from_ne_bytes([s[0], s[1]]) { 0x20 => a = match k { 0 => call as u32, 4 => arch, _ => arg as u32 }, 0x15 => at += jump(a == k), 0x35 => at += jump(a >= k), 0x45 => at += jump(a & k != 0), _ => return k }
        }
    }
    #[test]
    fn kernel_rules() {
        for n in REFUSED { assert_eq!(judge(*n, ARCH, 0), 0x0005_0001, "{n}") }
        for n in [libc::SYS_read, libc::SYS_execve, libc::SYS_clone, libc::SYS_exit_group] { assert_eq!(judge(n, ARCH, 0), 0x7fff_0000, "{n}") }
        assert_eq!(judge(libc::SYS_read, 0x4000_0003, 0), 0x8000_0000);
        assert_eq!(judge(0x4000_0000, ARCH, 0), 0x0005_0001);
        for (kind, ok) in [(libc::AF_UNIX, true), (libc::AF_INET, true), (libc::AF_INET6, true), (libc::AF_NETLINK, false), (libc::AF_PACKET, false), (libc::AF_VSOCK, false), (libc::AF_ALG, false)] {
            for single in [false, true] { assert_eq!(judge_as(single, libc::SYS_socket, ARCH, kind) == 0x7fff_0000, ok, "{kind}") }
        }
        for (call, arg, want) in [(libc::SYS_clone, libc::CLONE_THREAD | libc::CLONE_VM, 0x7fff_0000), (libc::SYS_clone, libc::SIGCHLD, 0x0005_0001), (libc::SYS_clone3, 0, 0x0005_0026), (libc::SYS_memfd_create, 0, 0x0005_0001), (libc::SYS_mmap, 0, 0x7fff_0000), (libc::SYS_ptrace, 0, 0x0005_0001)] {
            assert_eq!(judge_as(true, call, ARCH, arg), want, "{call}");
        }
    }
}
