//! Panes that outlive their window. Each window has a small process beside it, `s-term hold`, which owns a second handle on
//! every pane's terminal (the PTY's master). While the window is there it does nothing at all: the window reads and writes the
//! terminals itself, as fast as without it. When the window goes without ending them (closed with "Keep them running", killed,
//! crashed, restarted for a new build), the terminals stay open, so the programs in them never notice; the holder reads on,
//! and waits at a socket for the next window, which takes them all over and gives them to a holder of its own.
//!
//! What a pane has printed is in its [`Ring`]: the last few megabytes, as the program wrote them, in memory that the window
//! and the holder share. The window puts there what it reads (a copy in memory, nothing more), so not even a killed window
//! loses any of it, and a new one prints it again into its own terminal: the same text, colours, modes and command marks.
//!
//! The holder never writes to a terminal. Of what they print it reads only the reports (OSC 7501, 133) that say an agent
//! waits, or a program ended: the desktop hears of it, since no window can tell. It ends when its last program does.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

// ------------------------------------------------------------------------------------------ the ring

const MAGIC: u64 = 0x5354_4852_494e_4731; // "STHRING1"
/// How much of what a pane printed is kept.
const CAP: usize = 4 << 20;
/// The sizes the pane had and the time, each at its place in the output.
const EVENTS: usize = 16384;
const EVENT: usize = 24;
const EVENTS_AT: usize = 4096;
const DATA_AT: usize = EVENTS_AT + EVENTS * EVENT;
const TOTAL: usize = DATA_AT + CAP;
/// The time is noted at most so often, between two pieces of output.
const TIME_EVERY_MS: u64 = 250;
/// The private modes that are put back when the ring no longer has where they were set (1049, the other screen, is one).
const MODES: [u16; 14] = [1049, 1, 6, 7, 25, 1000, 1002, 1003, 1004, 1005, 1006, 1007, 2004, 47];

const SIZE: u32 = 1;
const TIME: u32 = 2;

/// The end of what a pane printed, in memory shared between processes. One process writes at a time.
pub struct Ring {
    fd: OwnedFd,
    map: *mut u8,
}

// The memory is this process's as long as the value is, and `&mut` guards the writes here.
unsafe impl Send for Ring {}

/// One step of printing it all again.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Bytes(Vec<u8>),
    /// The pane had this many columns and rows from here.
    Size(u16, u16),
    /// What follows was printed then (unix milliseconds).
    At(u64),
}

/// The start of a CSI ? sequence that is being read, kept in the ring since the next piece may be read by another process.
#[derive(Clone, Copy, Default)]
struct Csi {
    /// 0 outside, 1 after ESC, 2 after ESC [, 3 in the numbers after ESC [ ?
    st: u8,
    len: u8,
    buf: [u8; 30],
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

impl Ring {
    pub fn new() -> io::Result<Self> {
        let fd = unsafe { libc::memfd_create(c"s-term-pane".as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        if unsafe { libc::ftruncate(fd.as_raw_fd(), TOTAL as libc::off_t) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let ring = Self::mapped(fd)?;
        ring.word(0).store(MAGIC, Ordering::Release);
        Ok(ring)
    }

    /// The ring another process made.
    pub fn from_fd(fd: OwnedFd) -> io::Result<Self> {
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if st.st_size as usize != TOTAL {
            return Err(io::Error::other("a ring of another version"));
        }
        let ring = Self::mapped(fd)?;
        if ring.word(0).load(Ordering::Acquire) != MAGIC {
            return Err(io::Error::other("not a ring"));
        }
        Ok(ring)
    }

    fn mapped(fd: OwnedFd) -> io::Result<Self> {
        let map = unsafe { libc::mmap(std::ptr::null_mut(), TOTAL, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd.as_raw_fd(), 0) };
        if map == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { fd, map: map.cast() })
    }

    pub fn fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    /// The header's words: 0 what it is, 1 the bytes ever written, 2 the events ever noted, 3 the last time noted, 4 the size
    /// noted last (columns in the high half; 0 in a ring of a build that didn't write it).
    fn word(&self, i: usize) -> &AtomicU64 {
        debug_assert!(i < 5);
        unsafe { &*self.map.add(i * 8).cast::<AtomicU64>() }
    }

    fn csi(&self) -> *mut Csi {
        unsafe { self.map.add(64).cast() }
    }

    /// Each mode of `MODES`: 0 never seen, 1 set, 2 reset.
    fn modes(&self) -> *mut [u8; MODES.len()] {
        unsafe { self.map.add(128).cast() }
    }

    fn written(&self) -> u64 {
        self.word(1).load(Ordering::Acquire)
    }

    fn note(&mut self, at: u64, kind: u32, a: u32, b: u64) {
        let n = self.word(2).load(Ordering::Acquire);
        unsafe {
            let p = self.map.add(EVENTS_AT + (n as usize % EVENTS) * EVENT);
            p.cast::<u64>().write(at);
            p.add(8).cast::<u32>().write(kind);
            p.add(12).cast::<u32>().write(a);
            p.add(16).cast::<u64>().write(b);
        }
        self.word(2).store(n + 1, Ordering::Release);
    }

    /// The pane has this size for what is printed next.
    pub fn resized(&mut self, cols: usize, rows: usize) {
        self.note(self.written(), SIZE, cols as u32, rows as u64);
        self.word(4).store((cols as u64) << 32 | rows as u64 & 0xffff_ffff, Ordering::Release);
    }

    /// Keeps what the program printed.
    pub fn append(&mut self, bytes: &[u8]) {
        self.append_at(bytes, now_ms());
    }

    fn append_at(&mut self, bytes: &[u8], now: u64) {
        if bytes.is_empty() {
            return;
        }
        let at = self.written();
        // A command's marks get their own time, so that it still lasted what it did.
        if now >= self.word(3).load(Ordering::Relaxed) + TIME_EVERY_MS || bytes.windows(6).any(|w| w == b"\x1b]133;") {
            self.note(at, TIME, 0, now);
            self.word(3).store(now, Ordering::Relaxed);
        }
        self.follow_modes(bytes);
        // Of a piece longer than the ring only the end is kept.
        let skip = bytes.len().saturating_sub(CAP);
        let (kept, from) = (&bytes[skip..], (at as usize + skip) % CAP);
        let first = kept.len().min(CAP - from);
        unsafe {
            std::ptr::copy_nonoverlapping(kept.as_ptr(), self.map.add(DATA_AT + from), first);
            std::ptr::copy_nonoverlapping(kept.as_ptr().add(first), self.map.add(DATA_AT), kept.len() - first);
        }
        self.word(1).store(at + bytes.len() as u64, Ordering::Release);
    }

    /// Notes the private modes the program sets and resets (CSI ? … h and l).
    fn follow_modes(&mut self, bytes: &[u8]) {
        let mut c = unsafe { self.csi().read() };
        let mut i = 0;
        while i < bytes.len() {
            if c.st == 0 {
                match bytes[i..].iter().position(|&b| b == 0x1b) {
                    Some(n) => i += n + 1,
                    None => break,
                }
                c.st = 1;
                continue;
            }
            let b = bytes[i];
            i += 1;
            c.st = match (c.st, b) {
                (_, 0x1b) => 1,
                (1, b'[') => 2,
                (2, b'?') => {
                    c.len = 0;
                    3
                }
                (3, b'0'..=b'9' | b';') if (c.len as usize) < c.buf.len() => {
                    c.buf[c.len as usize] = b;
                    c.len += 1;
                    3
                }
                (3, b'h' | b'l') => {
                    for n in c.buf[..c.len as usize].split(|&b| b == b';').filter_map(|n| std::str::from_utf8(n).ok()?.parse::<u16>().ok()) {
                        if let Some(m) = MODES.iter().position(|&m| m == n) {
                            unsafe { (*self.modes())[m] = if b == b'h' { 1 } else { 2 } };
                        }
                    }
                    0
                }
                _ => 0,
            };
        }
        unsafe { self.csi().write(c) };
    }

    fn event(&self, n: u64) -> (u64, u32, u32, u64) {
        unsafe {
            let p = self.map.add(EVENTS_AT + (n as usize % EVENTS) * EVENT);
            (p.cast::<u64>().read(), p.add(8).cast::<u32>().read(), p.add(12).cast::<u32>().read(), p.add(16).cast::<u64>().read())
        }
    }

    /// Whether the start of what was printed is gone.
    pub fn cut(&self) -> bool {
        self.written() > CAP as u64
    }

    /// All that is kept, to be printed again in order, and what is left at the end of a sequence that isn't whole yet (its
    /// rest is still to be read).
    pub fn replay(&self) -> (Vec<Part>, Vec<u8>) {
        let end = self.written();
        let mut start = end.saturating_sub(CAP as u64);
        let mut data = vec![0u8; (end - start) as usize];
        let from = start as usize % CAP;
        let first = data.len().min(CAP - from);
        unsafe {
            std::ptr::copy_nonoverlapping(self.map.add(DATA_AT + from), data.as_mut_ptr(), first);
            std::ptr::copy_nonoverlapping(self.map.add(DATA_AT), data.as_mut_ptr().add(first), data.len() - first);
        }
        let cut = start > 0;
        if cut {
            // From the start of a line: before it may be the rest of a sequence. With none near (a picture's bytes have none,
            // and full-screen programs print few) from the next sequence.
            let line = |d: &[u8]| d.iter().position(|&b| b == b'\n').map(|n| n + 1);
            let next = || data.iter().position(|&b| b == 0x1b).map(|n| if data.get(n + 1) == Some(&b'\\') { n + 2 } else { n });
            let n = line(&data[..data.len().min(1 << 20)]).or_else(next).or_else(|| line(&data)).unwrap_or(0);
            data.drain(..n);
            start += n as u64;
        }
        let tail = data.split_off(unfinished(&data));
        let mut parts = Vec::new();
        let noted = self.word(2).load(Ordering::Acquire);
        let events: Vec<_> = (noted.saturating_sub(EVENTS as u64)..noted).map(|n| self.event(n)).collect();
        // (Hours of output bring so many times that the size, noted once, isn't among the events any more.)
        let size = self.word(4).load(Ordering::Acquire);
        if size != 0 && !events.iter().any(|e| e.1 == SIZE) {
            parts.push(Part::Size((size >> 32) as u16, size as u16));
        }
        // The size and the time it began with.
        for kind in [SIZE, TIME] {
            let before = events.iter().rev().find(|e| e.1 == kind && e.0 <= start);
            // (What came before the first event kept: that one says it best.)
            if let Some(&(_, _, a, b)) = before.or_else(|| events.iter().find(|e| e.1 == kind)) {
                parts.push(if kind == SIZE { Part::Size(a as u16, b as u16) } else { Part::At(b) });
            }
        }
        let modes = unsafe { *self.modes() };
        let has = |s: &[u8]| data.windows(s.len()).any(|w| w == s);
        if cut && modes[0] == 1 && !has(b"\x1b[?1049h") {
            parts.push(Part::Bytes(b"\x1b[?1049h".to_vec()));
        }
        let mut done = 0;
        for &(at, kind, a, b) in events.iter().filter(|e| e.0 > start) {
            let to = ((at - start) as usize).min(data.len());
            if to > done {
                parts.push(Part::Bytes(data[done..to].to_vec()));
                done = to;
            }
            parts.push(if kind == SIZE { Part::Size(a as u16, b as u16) } else { Part::At(b) });
        }
        if done < data.len() {
            parts.push(Part::Bytes(data[done..].to_vec()));
        }
        if cut {
            let set: String = (1..MODES.len()).filter(|&m| modes[m] != 0).map(|m| format!("\x1b[?{}{}", MODES[m], if modes[m] == 1 { 'h' } else { 'l' })).collect();
            parts.push(Part::Bytes(set.into_bytes()));
        }
        (parts, tail)
    }
}

impl Drop for Ring {
    fn drop(&mut self) {
        unsafe { libc::munmap(self.map.cast(), TOTAL) };
    }
}

/// Where a sequence or a character that isn't whole yet begins at the end of `data` (its length when all is whole).
fn unfinished(data: &[u8]) -> usize {
    if let Some(esc) = data.iter().rposition(|&b| b == 0x1b) {
        let rest = &data[esc + 1..];
        let whole = match rest.first() {
            None => false,
            Some(b'[') => rest[1..].iter().any(|b| (0x40..=0x7e).contains(b)),
            Some(b']') => rest.contains(&0x07),
            Some(b'P' | b'_' | b'^' | b'X') => false,
            Some(b'(' | b')' | b'*' | b'+' | b'#') => rest.len() > 1,
            _ => true,
        };
        if !whole {
            return esc;
        }
    }
    // A character cut in two: one to three bytes of it.
    let from = data.len().saturating_sub(4);
    match (from..data.len()).find(|&i| data[i] >= 0xc0) {
        Some(i) if std::str::from_utf8(&data[i..]).is_err_and(|e| e.valid_up_to() == 0 && e.error_len().is_none()) => i,
        _ => data.len(),
    }
}

// ------------------------------------------------------------------------------------------ messages

/// What goes between a window and a holder, one per packet; `Pane`, `Add` come with the terminal and the ring.
#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "kebab-case")]
enum Msg {
    /// A pane was opened.
    Add(PaneInfo),
    /// The pane whose shell is this one closed.
    Remove(u32),
    /// The window's tabs, as the next window is to have them.
    State(String),
    /// The window closes and all in it ends.
    End,
    /// To the next window: a pane it takes over, then, once all were sent, the window they were in and its tabs.
    Pane(PaneInfo),
    Window { pid: u32, state: String },
    /// It has them: this holder is done.
    Taken,
}

/// What is known of a pane besides its terminal.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct PaneInfo {
    /// Its shell.
    pub shell: u32,
    /// `S_TERM_PANE` and `S_TERM_EXIT_FILE`, as its programs have them.
    pub place: String,
    pub exit_file: Option<PathBuf>,
}

/// The most file handles one packet brings.
const FDS: usize = 4;
const PACKET: usize = 1 << 18;

fn send(sock: RawFd, msg: &Msg, fds: &[RawFd]) -> io::Result<()> {
    let body = serde_json::to_vec(msg).map_err(io::Error::other)?;
    let mut iov = libc::iovec { iov_base: body.as_ptr() as *mut _, iov_len: body.len() };
    let mut space = [0u64; 8];
    let mut m: libc::msghdr = unsafe { std::mem::zeroed() };
    (m.msg_iov, m.msg_iovlen) = (&mut iov, 1);
    if !fds.is_empty() {
        let len = std::mem::size_of_val(fds);
        unsafe {
            m.msg_control = space.as_mut_ptr().cast();
            m.msg_controllen = libc::CMSG_SPACE(len as u32) as _;
            let c = libc::CMSG_FIRSTHDR(&m);
            ((*c).cmsg_level, (*c).cmsg_type, (*c).cmsg_len) = (libc::SOL_SOCKET, libc::SCM_RIGHTS, libc::CMSG_LEN(len as u32) as _);
            std::ptr::copy_nonoverlapping(fds.as_ptr(), libc::CMSG_DATA(c).cast(), fds.len());
        }
    }
    loop {
        if unsafe { libc::sendmsg(sock, &m, libc::MSG_NOSIGNAL) } >= 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// The next packet; None when the other side is gone (or it says nothing for `wait`).
fn receive(sock: RawFd, wait: Option<Duration>) -> Option<(Msg, Vec<OwnedFd>)> {
    if let Some(d) = wait {
        let mut p = [libc::pollfd { fd: sock, events: libc::POLLIN, revents: 0 }];
        if unsafe { libc::poll(p.as_mut_ptr(), 1, d.as_millis() as i32) } <= 0 {
            return None;
        }
    }
    let mut body = vec![0u8; PACKET];
    let mut iov = libc::iovec { iov_base: body.as_mut_ptr().cast(), iov_len: body.len() };
    let mut space = [0u64; 16];
    let mut m: libc::msghdr = unsafe { std::mem::zeroed() };
    (m.msg_iov, m.msg_iovlen) = (&mut iov, 1);
    (m.msg_control, m.msg_controllen) = (space.as_mut_ptr().cast(), std::mem::size_of_val(&space) as _);
    let n = loop {
        let n = unsafe { libc::recvmsg(sock, &mut m, libc::MSG_CMSG_CLOEXEC) };
        if n >= 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            break n;
        }
    };
    let mut fds = Vec::new();
    if n > 0 {
        unsafe {
            let mut c = libc::CMSG_FIRSTHDR(&m);
            while !c.is_null() {
                if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                    let count = ((*c).cmsg_len as usize - libc::CMSG_LEN(0) as usize) / std::mem::size_of::<RawFd>();
                    let data = libc::CMSG_DATA(c).cast::<RawFd>();
                    fds.extend((0..count.min(FDS)).map(|i| OwnedFd::from_raw_fd(data.add(i).read_unaligned())));
                }
                c = libc::CMSG_NXTHDR(&m, c);
            }
        }
    }
    if n <= 0 {
        return None;
    }
    Some((serde_json::from_slice(&body[..n as usize]).ok()?, fds))
}

fn packet_socket() -> io::Result<OwnedFd> {
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 { Err(io::Error::last_os_error()) } else { Ok(unsafe { OwnedFd::from_raw_fd(fd) }) }
}

fn address(path: &std::path::Path) -> io::Result<(libc::sockaddr_un, libc::socklen_t)> {
    use std::os::unix::ffi::OsStrExt;
    let mut a: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    a.sun_family = libc::AF_UNIX as _;
    let b = path.as_os_str().as_bytes();
    if b.len() >= a.sun_path.len() {
        return Err(io::Error::other("the socket's path is too long"));
    }
    for (to, from) in a.sun_path.iter_mut().zip(b) {
        *to = *from as _;
    }
    Ok((a, std::mem::size_of::<libc::sockaddr_un>() as _))
}

/// Where the holders with no window wait, each at a socket named by the window it had.
fn dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).map(PathBuf::from)?;
    Some(base.join("s-term/held"))
}

// ------------------------------------------------------------------------------------------ the window's side

/// The window's end of the line to a holder. The holder reads the panes by itself once it closes, so in a window that is
/// falling, whose own threads read them to the last, it stays open until the process is gone: two must never read one.
struct Line(OwnedFd);

impl AsRawFd for Line {
    fn as_raw_fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let _ = unsafe { libc::fcntl(self.0.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 3) };
        }
    }
}

/// This window's holder.
pub struct Holder {
    sock: Line,
    state: String,
}

/// A pane that was taken over.
pub struct Held {
    pub info: PaneInfo,
    pub master: OwnedFd,
    pub ring: Ring,
}

/// A window that is gone, and its panes.
pub struct Window {
    pub pid: u32,
    /// Its tabs, as `Holder::state` last said (empty when it never did).
    pub state: String,
    pub panes: Vec<Held>,
    sock: Line,
}

impl Holder {
    /// Starts this window's holder: S-term's own program again (`/proc/self/exe` is it, also after a rebuild).
    pub fn start() -> io::Result<Self> {
        use std::os::unix::process::CommandExt;
        let mut pair = [0; 2];
        if unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0, pair.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let (mine, its) = unsafe { (OwnedFd::from_raw_fd(pair[0]), OwnedFd::from_raw_fd(pair[1])) };
        let mut cmd = std::process::Command::new("/proc/self/exe");
        cmd.arg("hold").arg(std::process::id().to_string()).current_dir("/").stdin(its).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        // A session of its own: what ends the window's (Ctrl+C where it was started, a hangup) doesn't reach it.
        unsafe {
            cmd.pre_exec(|| if libc::setsid() < 0 { Err(io::Error::last_os_error()) } else { Ok(()) });
        }
        let mut child = cmd.spawn()?;
        std::thread::Builder::new().name("s-term-holder".into()).spawn(move || child.wait())?;
        Ok(Self { sock: Line(mine), state: String::new() })
    }

    pub fn add(&self, info: &PaneInfo, master: RawFd, ring: RawFd) -> bool {
        send(self.sock.as_raw_fd(), &Msg::Add(info.clone()), &[master, ring]).is_ok()
    }

    pub fn remove(&self, shell: u32) {
        let _ = send(self.sock.as_raw_fd(), &Msg::Remove(shell), &[]);
    }

    /// The window's tabs, for the window after it. Sent when they changed. False when the holder is gone.
    pub fn state(&mut self, state: String) -> bool {
        if state == self.state {
            return self.alive();
        }
        let ok = send(self.sock.as_raw_fd(), &Msg::State(state.clone()), &[]).is_ok();
        self.state = state;
        ok
    }

    /// Everything in the window ends with it.
    pub fn end(&self) {
        let _ = send(self.sock.as_raw_fd(), &Msg::End, &[]);
    }

    /// Whether the holder is there.
    pub fn alive(&self) -> bool {
        let mut p = [libc::pollfd { fd: self.sock.as_raw_fd(), events: 0, revents: 0 }];
        unsafe { libc::poll(p.as_mut_ptr(), 1, 0) >= 0 && p[0].revents & (libc::POLLHUP | libc::POLLERR) == 0 }
    }
}

impl Window {
    /// The panes are another holder's now: the one that had them ends.
    pub fn taken(self) {
        let _ = send(self.sock.as_raw_fd(), &Msg::Taken, &[]);
    }
}

/// The windows that are gone and whose panes run on. `after` is a window that is about to go, waited for a moment.
pub fn windows(after: Option<u32>) -> Vec<Window> {
    let Some(dir) = dir() else { return Vec::new() };
    if let Some(pid) = after {
        // (A window that saves on a busy disk can take its time to go.)
        let (since, there) = (Instant::now(), std::path::PathBuf::from(format!("/proc/{pid}")));
        let mut last = since;
        while !dir.join(format!("{pid}.sock")).exists() && since.elapsed() < Duration::from_secs(30) && last.elapsed() < Duration::from_secs(5) {
            if there.exists() {
                last = Instant::now();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "sock")).collect();
    paths.sort_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    if !paths.is_empty() && !may_take(&dir) {
        LEFT_ALONE.store(true, Ordering::Relaxed);
        return Vec::new();
    }
    let found: Vec<Window> = paths.iter().filter_map(|p| take(p)).collect();
    if found.is_empty() && !paths.is_empty() {
        stood();
    }
    forget_gone(&dir);
    found
}

/// Set when this window left the panes there were where they are (`may_take`).
pub static LEFT_ALONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Output that brings a window down is printed again in the next one. So each window that is to take panes over says so
/// first, in a file that goes once it has stood for a while (`stood`): after two that fell, the next leaves them alone, and
/// S-term still opens. The one after that tries again.
fn may_take(dir: &std::path::Path) -> bool {
    let file = dir.join("taking");
    let fell = std::fs::read_to_string(&file).ok().and_then(|n| n.trim().parse::<u32>().ok()).unwrap_or(0);
    if fell >= 2 {
        let _ = std::fs::remove_file(&file);
        return false;
    }
    let _ = std::fs::write(&file, (fell + 1).to_string());
    true
}

/// This window has been there for a while, or was closed as windows are: what it took over does it no harm.
pub fn stood() {
    if let Some(d) = dir() {
        let _ = std::fs::remove_file(d.join("taking"));
    }
}

/// Whether the panes of the window `pid` run on with nobody but its holder.
pub fn held(pid: u32) -> bool {
    dir().is_some_and(|d| d.join(format!("{pid}.sock")).exists())
}

/// Names (`moved`) of panes whose window is gone, with nobody holding them. (A pane that is taken over is named again.)
fn forget_gone(dir: &std::path::Path) {
    for p in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "pane")) {
        let window = std::fs::read_to_string(&p).ok().and_then(|s| s.split_once(':').and_then(|(w, _)| w.parse::<u32>().ok()));
        if window.is_none_or(|w| !std::path::Path::new(&format!("/proc/{w}")).exists() && !dir.join(format!("{w}.sock")).exists()) {
            let _ = std::fs::remove_file(&p);
        }
    }
}

fn take(path: &std::path::Path) -> Option<Window> {
    let sock = packet_socket().ok()?;
    let (addr, len) = address(path).ok()?;
    if unsafe { libc::connect(sock.as_raw_fd(), std::ptr::from_ref(&addr).cast(), len) } != 0 {
        // Its holder was killed.
        if io::Error::last_os_error().raw_os_error() == Some(libc::ECONNREFUSED) {
            let _ = std::fs::remove_file(path);
        }
        return None;
    }
    let mut panes = Vec::new();
    loop {
        match receive(sock.as_raw_fd(), Some(Duration::from_secs(3)))? {
            (Msg::Pane(info), fds) => {
                let mut fds = fds.into_iter();
                if let (Some(master), Some(Ok(ring))) = (fds.next(), fds.next().map(Ring::from_fd)) {
                    panes.push(Held { info, master, ring });
                }
            }
            (Msg::Window { pid, state }, _) => return Some(Window { pid, state, panes, sock: Line(sock) }),
            _ => return None,
        }
    }
}

static AFTER: std::sync::OnceLock<u32> = std::sync::OnceLock::new();

/// Read first thing in `main`: the window this one starts for (`STerm::restart`). The variable goes, or each shell would
/// have it.
pub fn note_after() {
    if let Some(pid) = std::env::var("S_TERM_AFTER").ok().and_then(|p| p.parse().ok()) {
        let _ = AFTER.set(pid);
    }
    std::env::remove_var("S_TERM_AFTER");
}

pub fn after() -> Option<u32> {
    AFTER.get().copied()
}

/// Where a pane is that its programs know by the name `place` (`S_TERM_PANE`, "window:pane"), as `moved` said last.
pub fn moved_to(place: &str) -> Option<String> {
    let file = dir()?.join(format!("{}.pane", place.replace(':', "-")));
    std::fs::read_to_string(file).ok().filter(|_| place.bytes().all(|b| b.is_ascii_digit() || b == b':'))
}

/// The pane its programs know as `place` is this window's pane `id`.
pub fn moved(place: &str, id: crate::pane::PaneId) {
    use std::os::unix::fs::DirBuilderExt;
    let Some(dir) = dir().filter(|_| !place.is_empty() && place.bytes().all(|b| b.is_ascii_digit() || b == b':')) else { return };
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir);
    let _ = std::fs::write(dir.join(format!("{}.pane", place.replace(':', "-"))), format!("{}:{id}", std::process::id()));
}

// ------------------------------------------------------------------------------------------ the holder's side

struct Kept {
    info: PaneInfo,
    master: OwnedFd,
    ring: Ring,
    /// Readable once its shell has ended.
    ended: OwnedFd,
    /// Nobody writes to its terminal any more.
    dry: bool,
    watch: Watch,
}

/// The most notices for one pane while nobody opens a window.
const NOTICES: u32 = 4;

/// What a pane with no window has to say.
#[derive(Default)]
struct Watch {
    scanner: crate::status::Scanner,
    found: Vec<(usize, crate::status::Found)>,
    records: crate::status::Records,
    /// The report last told, and how many notices went out.
    told: u64,
    sent: u32,
    /// What ran in front when the window went, until it ends.
    runs: Option<String>,
}

impl Watch {
    fn begin(shell: u32) -> Self {
        let argv = crate::pane::foreground_pgid_of(shell).map(crate::history::cmdline).unwrap_or_default();
        Self { runs: (!argv.is_empty()).then(|| crate::pane::title_from(crate::history::command_line(&argv))), ..Default::default() }
    }

    /// Reads what was printed; gives the notice it is worth, if any: its title and words.
    fn read(&mut self, bytes: &[u8]) -> Option<(String, String)> {
        use crate::commands::Mark;
        use crate::status::{Found, State};
        self.scanner.feed(bytes, &mut self.found);
        let mut ended = None;
        for (_, f) in std::mem::take(&mut self.found) {
            match f {
                Found::Report(body) => drop(self.records.apply_at(&body, Instant::now())),
                Found::Mark(Mark::Ended(code), _) => ended = self.runs.take().map(|r| (r, code)),
                Found::Mark(Mark::Prompt { more: false, .. }, _) => drop(self.records.program_ended()),
                _ => {}
            }
        }
        if let Some((program, code)) = ended {
            let how = match code {
                Some(c) if c != 0 => format!("Failed with exit code {c}"),
                _ => "Finished".to_string(),
            };
            return self.notice(program, how);
        }
        let s = self.records.summary().filter(|s| s.seq > self.told && matches!(s.state, State::Blocked | State::Done | State::Error))?;
        self.told = s.seq;
        let Some(crate::pane::Attention::Status { title, msg, .. }) = crate::pane::Attention::from_status(&s, None) else { return None };
        self.notice(title, msg.unwrap_or_default())
    }

    fn notice(&mut self, title: String, words: String) -> Option<(String, String)> {
        self.sent += 1;
        (self.sent <= NOTICES).then_some((title, words))
    }
}

/// Tells the desktop; a click opens S-term, which takes the panes over.
fn tell((title, words): (String, String)) {
    if !crate::config::Config::load_from(&crate::config::Config::path()).desktop_notifications {
        return;
    }
    let words = [words.as_str(), "It ran on without a window. Click to open S-term."].iter().filter(|w| !w.is_empty()).copied().collect::<Vec<_>>().join("\n");
    let _ = std::thread::Builder::new().name("s-term-notify".into()).spawn(move || {
        if let Some((true, token)) = crate::notify::ask(&title, &words) {
            let mut cmd = std::process::Command::new(crate::app::own_program());
            if let Some(t) = token {
                cmd.env("XDG_ACTIVATION_TOKEN", t);
            }
            let _ = cmd.stdin(std::process::Stdio::null()).spawn();
        }
    });
}

/// A handle that is readable once process `pid` has ended.
pub fn pidfd(pid: u32) -> io::Result<OwnedFd> {
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0) };
    if fd < 0 { Err(io::Error::last_os_error()) } else { Ok(unsafe { OwnedFd::from_raw_fd(fd as RawFd) }) }
}

/// `s-term hold <window>`, started by the window with its end of the socket as standard input.
pub fn main(window: u32) {
    unsafe {
        libc::prctl(libc::PR_SET_NAME, c"s-term-hold".as_ptr());
        for s in [libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGPIPE] {
            libc::signal(s, libc::SIG_IGN);
        }
    }
    let (mut panes, mut state) = (Vec::<Kept>::new(), String::new());
    // While the window is there: what it opens and closes.
    while let Some((msg, fds)) = receive(0, None) {
        match msg {
            Msg::Add(info) => {
                let mut fds = fds.into_iter();
                if let (Some(master), Some(Ok(ring)), Ok(ended)) = (fds.next(), fds.next().map(Ring::from_fd), pidfd(info.shell)) {
                    panes.push(Kept { info, master, ring, ended, dry: false, watch: Watch::default() });
                }
            }
            Msg::Remove(shell) => panes.retain(|p| p.info.shell != shell),
            Msg::State(s) => state = s,
            Msg::End => return,
            _ => {}
        }
    }
    // The window is gone. (Its end of the socket may be used no more.)
    let Some(dir) = dir() else { return };
    let path = dir.join(format!("{window}.sock"));
    let Ok(listener) = listen(&path) else { return };
    alone(&mut panes, &state, window, &listener);
    let _ = std::fs::remove_file(&path);
}

fn listen(path: &std::path::Path) -> io::Result<OwnedFd> {
    use std::os::unix::fs::DirBuilderExt;
    if let Some(d) = path.parent() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d)?;
    }
    let _ = std::fs::remove_file(path);
    // Under another name until it listens: who sees the name can connect.
    let tmp = path.with_extension("new");
    let _ = std::fs::remove_file(&tmp);
    let sock = packet_socket()?;
    let (addr, len) = address(&tmp)?;
    unsafe {
        if libc::bind(sock.as_raw_fd(), std::ptr::from_ref(&addr).cast(), len) != 0 || libc::chmod(addr.sun_path.as_ptr(), 0o600) != 0 || libc::listen(sock.as_raw_fd(), 4) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    std::fs::rename(&tmp, path)?;
    Ok(sock)
}

/// Reads the terminals of a window that is gone, until another takes them or all in them has ended.
fn alone(panes: &mut Vec<Kept>, state: &str, window: u32, listener: &OwnedFd) {
    let mut buf = vec![0u8; 1 << 16];
    panes.iter_mut().for_each(|p| p.watch = Watch::begin(p.info.shell));
    while !panes.is_empty() {
        let want = |fd: RawFd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let mut fds = vec![want(listener.as_raw_fd())];
        for p in panes.iter() {
            // (poll leaves out what is negative.)
            fds.push(want(if p.dry { -1 } else { p.master.as_raw_fd() }));
            fds.push(want(p.ended.as_raw_fd()));
        }
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, -1) } < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return;
        }
        let mut over = Vec::new();
        for (p, f) in panes.iter_mut().zip(fds[1..].chunks(2)) {
            let mut quiet = f[0].revents == 0;
            if !quiet {
                let n = unsafe { libc::read(p.master.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
                if n > 0 {
                    p.ring.append(&buf[..n as usize]);
                    if let Some(n) = p.watch.read(&buf[..n as usize]) {
                        tell(n);
                    }
                } else {
                    let e = io::Error::last_os_error().kind();
                    quiet = true;
                    p.dry = n == 0 || !matches!(e, io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted);
                }
            }
            // Its shell ended, and all it printed was read: a pane closes then.
            if quiet && f[1].revents != 0 {
                over.push(p.info.shell);
            }
        }
        panes.retain(|p| !over.contains(&p.info.shell));
        if fds[0].revents != 0 && !panes.is_empty() {
            let c = unsafe { libc::accept4(listener.as_raw_fd(), std::ptr::null_mut(), std::ptr::null_mut(), libc::SOCK_CLOEXEC) };
            if c >= 0 {
                let c = unsafe { OwnedFd::from_raw_fd(c) };
                if same_user(c.as_raw_fd()) && hand_over(panes, state, window, c.as_raw_fd()) {
                    return;
                }
            }
        }
    }
}

fn same_user(sock: RawFd) -> bool {
    let mut c = libc::ucred { pid: 0, uid: u32::MAX, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    unsafe { libc::getsockopt(sock, libc::SOL_SOCKET, libc::SO_PEERCRED, std::ptr::from_mut(&mut c).cast(), &mut len) == 0 && c.uid == libc::getuid() }
}

/// Gives the panes to the window at `sock`; true once it has them. Nothing is read from them meanwhile.
fn hand_over(panes: &[Kept], state: &str, window: u32, sock: RawFd) -> bool {
    panes.iter().all(|p| send(sock, &Msg::Pane(p.info.clone()), &[p.master.as_raw_fd(), p.ring.fd()]).is_ok())
        && send(sock, &Msg::Window { pid: window, state: state.to_string() }, &[]).is_ok()
        // (However long it takes: that window reads the terminals from here on, and two must never read one. If it goes, its
        // end of the socket does too.)
        && matches!(receive(sock, None), Some((Msg::Taken, _)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All a ring has to print, with the sizes and without the times.
    fn text(r: &Ring) -> String {
        let (parts, tail) = r.replay();
        let mut s = String::new();
        for p in parts {
            match p {
                Part::Bytes(b) => s += &String::from_utf8_lossy(&b),
                Part::Size(c, r) => s += &format!("<{c}x{r}>"),
                Part::At(_) => {}
            }
        }
        s + "|" + &String::from_utf8_lossy(&tail).replace('\x1b', "^")
    }

    #[test]
    fn a_ring_gives_back_what_was_printed_with_the_sizes_in_place() {
        let mut r = Ring::new().unwrap();
        r.resized(80, 24);
        r.append(b"one\r\n");
        r.resized(100, 30);
        r.append(b"two\r\n");
        assert_eq!(text(&r), "<80x24>one\r\n<100x30>two\r\n|");
        // Another process has the same memory.
        let other = Ring::from_fd(r.fd.try_clone().unwrap()).unwrap();
        r.append(b"three");
        assert_eq!(text(&other), "<80x24>one\r\n<100x30>two\r\nthree|");
    }

    #[test]
    fn the_size_outlives_hours_of_output() {
        let mut r = Ring::new().unwrap();
        r.resized(150, 45);
        for i in 0..EVENTS as u64 + 10 {
            r.append_at(b".", 1000 + i * TIME_EVERY_MS);
        }
        assert!(matches!(r.replay().0.first(), Some(Part::Size(150, 45))));
    }

    #[test]
    fn the_holder_waits_until_a_falling_window_is_gone() {
        let hung_up = |fall: bool| {
            let mut pair = [0; 2];
            assert_eq!(unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0, pair.as_mut_ptr()) }, 0);
            let (mine, _theirs) = unsafe { (Line(OwnedFd::from_raw_fd(pair[0])), OwnedFd::from_raw_fd(pair[1])) };
            let _ = std::thread::spawn(move || {
                let _mine = mine;
                if fall {
                    std::panic::resume_unwind(Box::new(()));
                }
            }).join();
            let mut p = [libc::pollfd { fd: pair[1], events: 0, revents: 0 }];
            unsafe { libc::poll(p.as_mut_ptr(), 1, 0) };
            p[0].revents & libc::POLLHUP != 0
        };
        assert!(hung_up(false) && !hung_up(true));
    }

    #[test]
    fn panes_that_bring_windows_down_are_left_alone_once() {
        let dir = std::env::temp_dir().join(format!("s-term-taking-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!([may_take(&dir), may_take(&dir), may_take(&dir), may_take(&dir)], [true, true, false, true]);
        // (`stood`, for this folder.)
        std::fs::remove_file(dir.join("taking")).unwrap();
        assert!(may_take(&dir) && may_take(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn times_are_kept_so_a_command_lasted_what_it_did() {
        let mut r = Ring::new().unwrap();
        r.append_at(b"\x1b]133;C\x07", 1000);
        r.append_at(b"out", 1100);
        r.append_at(b"\x1b]133;D;0\x07", 61_010);
        let at: Vec<u64> = r.replay().0.into_iter().filter_map(|p| if let Part::At(t) = p { Some(t) } else { None }).collect();
        assert_eq!(at, [1000, 61_010]);
    }

    #[test]
    fn a_long_output_begins_at_a_line_and_keeps_its_modes() {
        let mut r = Ring::new().unwrap();
        r.resized(80, 24);
        // (The mode's sequence comes in two pieces.)
        r.append(b"\x1b[?1049h\x1b[?10");
        r.append(b"06;2004h\x1b[?25l");
        let line = format!("{}\r\n", "x".repeat(98));
        for _ in 0..(CAP / 100 + 1000) {
            r.append(line.as_bytes());
        }
        assert!(r.cut());
        let s = text(&r);
        assert!(s.starts_with("<80x24>\x1b[?1049hxxx"), "{:?}", &s[..40]);
        assert!(s.ends_with("x\r\n\x1b[?25l\x1b[?1006h\x1b[?2004h|"), "{:?}", &s[s.len() - 60..]);
        assert!(s.len() > CAP - 200 && s.len() < CAP + 200);
    }

    #[test]
    fn a_piece_longer_than_the_ring_leaves_its_end() {
        let mut r = Ring::new().unwrap();
        let mut big = vec![b'a'; CAP + 10];
        big.extend(b"\nend");
        r.append(&big);
        assert_eq!(text(&r), "end|");
        r.append(b"ing");
        assert_eq!(text(&r), "ending|");
        // A picture cut in its middle isn't printed as text.
        let mut big = vec![b'A'; CAP + 10];
        big.extend(b"\x1b\\seen");
        r.append(&big);
        assert_eq!(text(&r), "seen|");
    }

    #[test]
    fn what_is_cut_in_the_middle_waits_for_its_rest() {
        let end = |s: &[u8]| s.len() - unfinished(s);
        assert_eq!(end(b"plain"), 0);
        assert_eq!(end(b"a\x1b[1;3"), 5);
        assert_eq!(end(b"a\x1b[1;3m"), 0);
        assert_eq!(end(b"a\x1b"), 1);
        assert_eq!(end(b"\x1b]0;title"), 9);
        assert_eq!(end(b"\x1b]0;title\x07"), 0);
        assert_eq!(end(b"\x1b]0;title\x1b\\"), 0);
        assert_eq!(end("né".as_bytes()), 0);
        assert_eq!(end(&"né".as_bytes()[..2]), 1);
        assert_eq!(end(&"n🦂".as_bytes()[..4]), 3);
    }

    #[test]
    fn a_packet_brings_its_handles() {
        let mut pair = [0; 2];
        assert_eq!(unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET, 0, pair.as_mut_ptr()) }, 0);
        let (a, b) = unsafe { (OwnedFd::from_raw_fd(pair[0]), OwnedFd::from_raw_fd(pair[1])) };
        let mut ring = Ring::new().unwrap();
        ring.append(b"hello");
        let info = PaneInfo { shell: 7, place: "1:2".into(), exit_file: None };
        send(a.as_raw_fd(), &Msg::Pane(info.clone()), &[ring.fd(), ring.fd()]).unwrap();
        let Some((Msg::Pane(got), fds)) = receive(b.as_raw_fd(), Some(Duration::from_secs(2))) else { panic!() };
        assert_eq!((got, fds.len()), (info, 2));
        let mut fds = fds.into_iter();
        assert_eq!(text(&Ring::from_fd(fds.next().unwrap()).unwrap()), "hello|");
        drop(a);
        assert!(receive(b.as_raw_fd(), Some(Duration::from_secs(2))).is_none());
    }

    #[test]
    fn names_of_panes_that_are_gone_go_too() {
        let dir = std::env::temp_dir().join(format!("s-term-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let me = std::process::id();
        for (name, at) in [("1-1", format!("{me}:3")), ("1-2", "999999999:3".into()), ("1-3", "999999998:3".into())] {
            std::fs::write(dir.join(format!("{name}.pane")), at).unwrap();
        }
        std::fs::write(dir.join("999999998.sock"), "").unwrap();
        super::forget_gone(&dir);
        let left = |n: &str| dir.join(format!("{n}.pane")).exists();
        assert_eq!((left("1-1"), left("1-2"), left("1-3")), (true, false, true));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_agent_that_waits_without_a_window_is_heard() {
        let mut w = Watch { runs: Some("python train.py".into()), ..Default::default() };
        assert_eq!(w.read(b"epoch 1\r\n\x1b]7501;state=working:app=claude-code\x1b\\"), None);
        // (In two pieces.)
        assert_eq!(w.read(b"\x1b]7501;state=blocked:kind=permission:app=claude"), None);
        assert_eq!(w.read(b"-code:msg=UnVuIGl0Pw==\x1b\\"), Some(("Claude Code asks for permission".into(), "Run it?".into())));
        assert_eq!(w.read(b"more"), None, "once");
        assert_eq!(w.read(b"\x1b]133;D;3\x07"), Some(("python train.py".into(), "Failed with exit code 3".into())));
        assert_eq!(w.read(b"\x1b]133;D;0\x07"), None, "nothing was running");
    }

    /// A program goes on, and is read, while no window has its terminal; the next one gets all it printed.
    #[test]
    fn a_program_runs_on_without_a_window() {
        use alacritty_terminal::tty;
        let opts = tty::Options { shell: Some(tty::Shell::new("/bin/sh".into(), vec!["-c".into(), "for i in 1 2 3 4 5 6; do echo n$i; sleep 0.1; done; sleep 30".into()])), ..Default::default() };
        let size = alacritty_terminal::event::WindowSize { num_lines: 24, num_cols: 80, cell_width: 8, cell_height: 16 };
        let pty = tty::new(&opts, size, 0).unwrap();
        let shell = pty.child().id();
        let kept = Kept { info: PaneInfo { shell, ..Default::default() }, master: pty.file().try_clone().unwrap().into(), ring: Ring::new().unwrap(), ended: pidfd(shell).unwrap(), dry: false, watch: Watch::default() };
        let path = std::env::temp_dir().join(format!("s-term-hold-test-{}", std::process::id())).join("9.sock");
        let listener = listen(&path).unwrap();
        let there = std::thread::spawn(move || alone(&mut vec![kept], "tabs", 9, &listener));
        std::thread::sleep(Duration::from_millis(1200));
        let w = take(&path).unwrap();
        assert_eq!((w.pid, w.state.as_str(), w.panes.len(), w.panes[0].info.shell), (9, "tabs", 1, shell));
        assert!(text(&w.panes[0].ring).contains("n1\r\nn2\r\nn3\r\nn4\r\nn5\r\nn6"));
        assert!(std::path::Path::new(&format!("/proc/{shell}")).exists());
        w.taken();
        there.join().unwrap();
        drop(pty);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
