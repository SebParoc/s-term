//! The primary selection: the text last selected in any program, which middle-click and Shift+Insert paste, the
//! habit every Linux terminal keeps (xterm, alacritty, kitty, foot). On Wayland a small client of
//! `zwp_primary_selection_v1` on the window's own connection; on X11 through xclip or xsel. Reading it waits on the
//! program that owns the selection, which can be slow or stuck, so a thread of its own does it and a frame never
//! waits.
//!
//! Not smithay-clipboard, which egui-winit uses for the clipboard: each instance of it also makes a
//! `wl_data_device`, and when a client makes one before its window has the keyboard, Mutter stops telling the
//! client's earlier one what is on the clipboard, for good (`get_data_device` in meta-wayland-data-device.c
//! takes it off the list). A second instance here, made at startup, left egui's deaf: Ctrl+Shift+V pasted
//! nothing. This client makes no `wl_data_device`.

use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use wayland_client::backend::{Backend, WaylandError};
use wayland_client::protocol::{wl_keyboard, wl_pointer, wl_registry, wl_seat};
use wayland_client::{event_created_child, Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::primary_selection::zv1::client::{
    zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1 as Manager,
    zwp_primary_selection_device_v1::{self as device, ZwpPrimarySelectionDeviceV1 as Device},
    zwp_primary_selection_offer_v1::{self as offer, ZwpPrimarySelectionOfferV1 as Offer},
    zwp_primary_selection_source_v1::{self as source, ZwpPrimarySelectionSourceV1 as Source},
};

use crate::pane::PaneId;

/// An answer that comes later than this is dropped: text appearing long after the click would surprise more
/// than nothing at all.
const LATE: Duration = Duration::from_secs(2);

/// A program that asked for the selection and then takes nothing for this long is left.
const STUCK: Duration = Duration::from_secs(5);

/// The text types offered and read, the best first.
const TYPES: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];

enum Req {
    Get(u64),
    Set(String),
}

enum Via {
    Wayland(Wayland),
    X11,
}

pub struct Primary {
    tx: Option<Sender<Req>>,
    rx: Receiver<(u64, String)>,
    /// The latest request: its number, the pane it pastes into, and when it was made.
    asked: Option<(u64, PaneId, Instant)>,
    next: u64,
    /// Stops the Wayland thread before the window's connection goes.
    _pump: Option<Pump>,
}

impl Primary {
    pub fn new(ctx: egui::Context, display: Option<raw_window_handle::RawDisplayHandle>) -> Self {
        use raw_window_handle::RawDisplayHandle as D;
        let (backend, pump) = match display {
            // Safety: the display is the window's own connection, which outlives the app (and so this field,
            // whose drop ends the thread that reads it): the same use egui-winit makes of it for the clipboard.
            Some(D::Wayland(w)) => match unsafe { Wayland::new(w.display.as_ptr().cast()) } {
                Some((wl, pump)) => (Some(Via::Wayland(wl)), Some(pump)),
                None => (None, None),
            },
            Some(D::Xlib(_) | D::Xcb(_)) => (Some(Via::X11), None),
            _ => (None, None),
        };
        let (reply_tx, rx) = channel();
        let tx = backend.map(|backend| {
            let (tx, req_rx) = channel::<Req>();
            let _ = std::thread::Builder::new().name("s-term-primary".into()).spawn(move || {
                for req in req_rx {
                    match req {
                        Req::Get(n) => {
                            let text = get(&backend).unwrap_or_default();
                            if reply_tx.send((n, text)).is_err() {
                                break;
                            }
                            ctx.request_repaint();
                        }
                        Req::Set(text) => set(&backend, text),
                    }
                }
            });
            tx
        });
        Primary { tx, rx, asked: None, next: 0, _pump: pump }
    }

    /// Asks for the selection, to paste into `pane` once it comes (`take`). A newer request replaces an older one.
    pub fn request(&mut self, pane: PaneId) {
        let Some(tx) = &self.tx else { return };
        self.next += 1;
        if tx.send(Req::Get(self.next)).is_ok() {
            self.asked = Some((self.next, pane, Instant::now()));
        }
    }

    /// The text to paste and its pane, once the latest request is answered in time.
    pub fn take(&mut self) -> Option<(PaneId, String)> {
        let mut out = None;
        while let Ok((n, text)) = self.rx.try_recv() {
            if let Some((_, pane, at)) = self.asked.filter(|(asked, ..)| *asked == n) {
                self.asked = None;
                out = (at.elapsed() < LATE && !text.is_empty()).then_some((pane, text));
            }
        }
        out
    }

    /// Makes `text` the primary selection, for a middle-click in any program.
    pub fn set(&self, text: String) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Req::Set(text));
        }
    }
}

fn get(backend: &Via) -> Option<String> {
    match backend {
        Via::Wayland(w) => w.get(),
        Via::X11 => [("xclip", &["-o", "-selection", "primary"][..]), ("xsel", &["--primary", "--output"][..])].into_iter().find_map(|(bin, args)| {
            let out = std::process::Command::new(bin).args(args).stderr(std::process::Stdio::null()).output().ok()?;
            out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
        }),
    }
}

fn set(backend: &Via, text: String) {
    match backend {
        Via::Wayland(w) => w.set(text),
        Via::X11 => {
            use std::process::{Command, Stdio};
            // Each forks to keep serving the selection, so this waits only for the text to be taken in.
            for (bin, args) in [("xclip", &["-selection", "primary", "-i"][..]), ("xsel", &["--primary", "--input"][..])] {
                if let Ok(mut child) = Command::new(bin).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
                    if let Some(mut stdin) = child.stdin.take() {
                        let _ = stdin.write_all(text.as_bytes());
                    }
                    let _ = child.wait();
                    return;
                }
            }
        }
    }
}

// ---------------------------------------------------------------- Wayland

/// What the Wayland thread hears from the compositor, for the thread that answers requests.
#[derive(Default)]
struct Seat {
    manager: Option<Manager>,
    seat: Option<wl_seat::WlSeat>,
    device: Option<Device>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    /// Of the latest key or button: the compositor refuses a selection whose serial is older than the one it replaces.
    serial: u32,
    /// The window has the keyboard. The compositor gives and takes the selection only then.
    focus: bool,
    /// What is selected now, in any program.
    offer: Option<Offer>,
}

/// The Wayland thread's state: `Seat`, shared.
struct Wl(Arc<Mutex<Seat>>);

/// The side that asks: requests can be written from any thread, and their events come to the Wayland thread.
struct Wayland {
    conn: Connection,
    qh: QueueHandle<Wl>,
    seat: Arc<Mutex<Seat>>,
}

/// The Wayland thread, which ends when this is dropped (its end of the pipe closes).
struct Pump {
    wake: Option<OwnedFd>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Pump {
    fn drop(&mut self) {
        self.wake = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Wayland {
    /// Safety: `display` is a live `wl_display` that stays so until the `Pump` is dropped.
    unsafe fn new(display: *mut std::ffi::c_void) -> Option<(Self, Pump)> {
        // Guest mode: the display is never closed from here.
        let conn = Connection::from_backend(Backend::from_foreign_display(display.cast()));
        let mut queue = conn.new_event_queue::<Wl>();
        let qh = queue.handle();
        let _registry = conn.display().get_registry(&qh, ());
        let seat = Arc::new(Mutex::new(Seat::default()));
        let (woken, wake) = pipe()?;
        let mut state = Wl(seat.clone());
        let thread = std::thread::Builder::new().name("s-term-primary-wl".into()).spawn(move || pump(&mut queue, &mut state, woken)).ok()?;
        Some((Wayland { conn, qh, seat }, Pump { wake: Some(wake), thread: Some(thread) }))
    }

    fn get(&self) -> Option<String> {
        let (offer, kind) = {
            let s = self.seat.lock().unwrap();
            let offer = s.offer.clone().filter(|_| s.focus)?;
            let kind = {
                let types = offer.data::<Mutex<Vec<String>>>()?.lock().unwrap();
                *TYPES.iter().find(|k| types.iter().any(|t| t == *k))?
            };
            (offer, kind)
        };
        let (read, write) = pipe()?;
        // (To an offer the compositor has just replaced, this is dropped, and the read below ends at once.)
        offer.receive(kind.to_string(), write.as_fd());
        self.conn.flush().ok()?;
        drop(write);
        let text = String::from_utf8_lossy(&read_all(read, LATE)?).into_owned();
        // text/plain may come with CRLF line ends (RFC 2046).
        Some(if kind.starts_with("text/plain") { text.replace("\r\n", "\n").replace('\r', "\n") } else { text })
    }

    fn set(&self, text: String) {
        let (manager, device, serial) = {
            let s = self.seat.lock().unwrap();
            let (true, Some(m), Some(d)) = (s.focus, &s.manager, &s.device) else { return };
            (m.clone(), d.clone(), s.serial)
        };
        // The source carries its text: it is asked for it for as long as it is the selection.
        let source = manager.create_source(&self.qh, Arc::<[u8]>::from(text.into_bytes()));
        for kind in TYPES {
            source.offer(kind.to_string());
        }
        device.set_selection(Some(&source), serial);
        let _ = self.conn.flush();
    }
}

/// Reads the connection with the window's other threads (each takes part in every read, as libwayland asks) and
/// runs what comes for this queue, until `woken`'s other end closes or the connection fails.
fn pump(queue: &mut EventQueue<Wl>, state: &mut Wl, woken: OwnedFd) {
    let fatal = |e: &WaylandError| !matches!(e, WaylandError::Io(e) if e.kind() == ErrorKind::WouldBlock);
    loop {
        if queue.dispatch_pending(state).is_err() || queue.flush().is_err_and(|e| fatal(&e)) {
            return;
        }
        let Some(guard) = queue.prepare_read() else { continue };
        let mut fds = [libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 }, libc::pollfd { fd: woken.as_raw_fd(), events: libc::POLLIN, revents: 0 }];
        let n = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
        if n < 0 {
            if std::io::Error::last_os_error().kind() == ErrorKind::Interrupted {
                continue;
            }
            return;
        }
        if fds[1].revents != 0 || fds[0].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            return;
        }
        if guard.read().is_err_and(|e| fatal(&e)) {
            return;
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for Wl {
    fn event(state: &mut Self, registry: &wl_registry::WlRegistry, event: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        let wl_registry::Event::Global { name, interface, version } = event else { return };
        let s = &mut *state.0.lock().unwrap();
        match interface.as_str() {
            "wl_seat" if s.seat.is_none() => s.seat = Some(registry.bind(name, version.min(5), qh, ())),
            "zwp_primary_selection_device_manager_v1" if s.manager.is_none() => s.manager = Some(registry.bind(name, 1, qh, ())),
            _ => return,
        }
        if let (None, Some(manager), Some(seat)) = (&s.device, &s.manager, &s.seat) {
            s.device = Some(manager.get_device(seat, qh, ()));
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for Wl {
    fn event(state: &mut Self, seat: &wl_seat::WlSeat, event: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        let wl_seat::Event::Capabilities { capabilities: WEnum::Value(caps) } = event else { return };
        let s = &mut *state.0.lock().unwrap();
        match (caps.contains(wl_seat::Capability::Keyboard), &s.keyboard) {
            (true, None) => s.keyboard = Some(seat.get_keyboard(qh, ())),
            (false, Some(k)) => {
                if k.version() >= 3 {
                    k.release();
                }
                (s.keyboard, s.focus) = (None, false);
            }
            _ => {}
        }
        match (caps.contains(wl_seat::Capability::Pointer), &s.pointer) {
            (true, None) => s.pointer = Some(seat.get_pointer(qh, ())),
            (false, Some(p)) => {
                if p.version() >= 3 {
                    p.release();
                }
                s.pointer = None;
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for Wl {
    fn event(state: &mut Self, _: &wl_keyboard::WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        use wl_keyboard::Event as E;
        match event {
            E::Enter { serial, .. } => {
                let mut s = state.0.lock().unwrap();
                (s.serial, s.focus) = (serial, true);
            }
            E::Leave { .. } => state.0.lock().unwrap().focus = false,
            E::Key { serial, .. } | E::Modifiers { serial, .. } => state.0.lock().unwrap().serial = serial,
            _ => {}
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for Wl {
    fn event(state: &mut Self, _: &wl_pointer::WlPointer, event: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        // A selection is made with the mouse: its button is the event the new selection answers to.
        if let wl_pointer::Event::Button { serial, .. } = event {
            state.0.lock().unwrap().serial = serial;
        }
    }
}

impl Dispatch<Manager, ()> for Wl {
    fn event(_: &mut Self, _: &Manager, _: <Manager as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<Device, ()> for Wl {
    fn event(state: &mut Self, _: &Device, event: device::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        // A new offer is announced first (and says its types itself); this makes it the selection, or says there is none.
        if let device::Event::Selection { id } = event {
            if let Some(old) = std::mem::replace(&mut state.0.lock().unwrap().offer, id) {
                old.destroy();
            }
        }
    }

    event_created_child!(Wl, Device, [device::EVT_DATA_OFFER_OPCODE => (Offer, Mutex::new(Vec::new()))]);
}

impl Dispatch<Offer, Mutex<Vec<String>>> for Wl {
    fn event(_: &mut Self, _: &Offer, event: offer::Event, types: &Mutex<Vec<String>>, _: &Connection, _: &QueueHandle<Self>) {
        if let offer::Event::Offer { mime_type } = event {
            types.lock().unwrap().push(mime_type);
        }
    }
}

impl Dispatch<Source, Arc<[u8]>> for Wl {
    fn event(_: &mut Self, source: &Source, event: source::Event, text: &Arc<[u8]>, _: &Connection, _: &QueueHandle<Self>) {
        match event {
            // The program pasting can be slow or stuck: a thread of its own writes to it.
            source::Event::Send { fd, .. } => {
                let text = text.clone();
                let _ = std::thread::Builder::new().name("s-term-primary-send".into()).spawn(move || write_all(fd, &text, STUCK));
            }
            // Another selection took its place.
            source::Event::Cancelled => source.destroy(),
            _ => {}
        }
    }
}

fn pipe() -> Option<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    // Safety: on success both are new descriptors nothing else owns.
    unsafe { (libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) == 0).then(|| (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))) }
}

/// Waits until `fd` can be read or written (`events`), or has failed or closed, and says whether that came by `deadline`.
fn ready(fd: RawFd, events: libc::c_short, deadline: Instant) -> bool {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        let mut p = libc::pollfd { fd, events, revents: 0 };
        let n = unsafe { libc::poll(&mut p, 1, left.as_millis().min(60_000) as i32 + 1) };
        if n > 0 {
            return true;
        }
        if n < 0 && std::io::Error::last_os_error().kind() != ErrorKind::Interrupted {
            return false;
        }
    }
}

/// All that comes from a pipe until its other end closes, when that is within `within`.
fn read_all(fd: OwnedFd, within: Duration) -> Option<Vec<u8>> {
    let deadline = Instant::now() + within;
    let (mut file, mut out, mut buf) = (std::fs::File::from(fd), Vec::new(), [0u8; 16384]);
    loop {
        if !ready(file.as_raw_fd(), libc::POLLIN, deadline) {
            return None;
        }
        match file.read(&mut buf) {
            Ok(0) => return Some(out),
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
}

/// Writes `data` to a pipe, giving up once the reader has taken nothing for `stuck` (or has closed its end).
fn write_all(fd: OwnedFd, mut data: &[u8], stuck: Duration) {
    // Not blocking: a write larger than the pipe would wait on the reader without a limit.
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK);
    }
    let mut file = std::fs::File::from(fd);
    while !data.is_empty() {
        if !ready(file.as_raw_fd(), libc::POLLOUT, Instant::now() + stuck) {
            return;
        }
        match file.write(data) {
            Ok(0) => return,
            Ok(n) => data = &data[n..],
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selection_larger_than_a_pipe_arrives_whole() {
        // Linux pipes hold 64 KiB: the writer must go on as the reader takes it.
        let text: Arc<[u8]> = (0..300_000u32).map(|i| b'a' + (i % 26) as u8).collect::<Vec<u8>>().into();
        let (read, write) = pipe().unwrap();
        let sent = text.clone();
        let writer = std::thread::spawn(move || write_all(write, &sent, Duration::from_secs(5)));
        assert_eq!(read_all(read, Duration::from_secs(5)).as_deref(), Some(&text[..]));
        writer.join().unwrap();
    }

    #[test]
    fn a_stuck_program_is_left_after_the_wait() {
        // A reader that never reads: the writer fills the pipe and gives up instead of waiting for ever.
        let (read, write) = pipe().unwrap();
        let start = Instant::now();
        write_all(write, &vec![b'x'; 300_000], Duration::from_millis(150));
        assert!(start.elapsed() < Duration::from_secs(3));
        drop(read);
        // A writer that never writes nor closes: the read ends without an answer.
        let (read, write) = pipe().unwrap();
        assert_eq!(read_all(read, Duration::from_millis(150)), None);
        drop(write);
        // And a reader that went away is no error to the process (EPIPE, not SIGPIPE).
        let (read, write) = pipe().unwrap();
        drop(read);
        write_all(write, b"gone", Duration::from_millis(150));
    }
}
