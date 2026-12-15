//! The primary selection: the text last selected in any program, which middle-click and Shift+Insert paste, the
//! habit every Linux terminal keeps (xterm, alacritty, kitty, foot). On Wayland it goes through smithay-clipboard
//! on the window's own connection, as egui's clipboard does; on X11 through xclip or xsel. Reading it waits on the
//! program that owns the selection, which can be slow or stuck, so a thread of its own does it and a frame never
//! waits.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use crate::pane::PaneId;

/// An answer that comes later than this is dropped: text appearing long after the click would surprise more
/// than nothing at all.
const LATE: Duration = Duration::from_secs(2);

enum Req {
    Get(u64),
    Set(String),
}

enum Backend {
    Wayland(smithay_clipboard::Clipboard),
    X11,
}

pub struct Primary {
    tx: Option<Sender<Req>>,
    rx: Receiver<(u64, String)>,
    /// The latest request: its number, the pane it pastes into, and when it was made.
    asked: Option<(u64, PaneId, Instant)>,
    next: u64,
}

impl Primary {
    pub fn new(ctx: egui::Context, display: Option<raw_window_handle::RawDisplayHandle>) -> Self {
        use raw_window_handle::RawDisplayHandle as D;
        let backend = match display {
            // Safety: the display is the window's own connection, which outlives the app (and so this thread's
            // requests): the same use egui-winit makes of it for the clipboard.
            Some(D::Wayland(w)) => Some(Backend::Wayland(unsafe { smithay_clipboard::Clipboard::new(w.display.as_ptr()) })),
            Some(D::Xlib(_) | D::Xcb(_)) => Some(Backend::X11),
            _ => None,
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
        Primary { tx, rx, asked: None, next: 0 }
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

fn get(backend: &Backend) -> Option<String> {
    match backend {
        Backend::Wayland(c) => c.load_primary().ok(),
        Backend::X11 => [("xclip", &["-o", "-selection", "primary"][..]), ("xsel", &["--primary", "--output"][..])].into_iter().find_map(|(bin, args)| {
            let out = std::process::Command::new(bin).args(args).stderr(std::process::Stdio::null()).output().ok()?;
            out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
        }),
    }
}

fn set(backend: &Backend, text: String) {
    match backend {
        Backend::Wayland(c) => c.store_primary(text),
        Backend::X11 => {
            use std::io::Write;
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
