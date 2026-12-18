//! Smithay Clipboard
//!
//! Provides access to the Wayland clipboard for gui applications. The user
//! should have surface around.
//!
//! With drag and drop added (`dnd`): see README.md.

#![deny(clippy::all, clippy::if_not_else, clippy::enum_glob_use)]
use std::ffi::c_void;
use std::io::Result;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, Weak};

use sctk::reexports::calloop::channel::{self, Sender};
use sctk::reexports::client::Connection;
use sctk::reexports::client::backend::Backend;

pub mod dnd;
mod mime;
mod state;
mod worker;

/// Access to a Wayland clipboard.
pub struct Clipboard(Arc<Worker>);

/// The thread that does the work, shared by every `Clipboard` on its display: each thread makes a
/// `wl_data_device`, and the app must have only one (see README.md).
struct Worker {
    display: usize,
    request_sender: Sender<worker::Command>,
    /// Locked from a request until its reply, so that each caller gets its own.
    request_receiver: Mutex<Receiver<Result<String>>>,
    clipboard_thread: Option<std::thread::JoinHandle<()>>,
}

static SHARED: Mutex<Weak<Worker>> = Mutex::new(Weak::new());

impl Clipboard {
    /// Creates new clipboard which will be running on its own thread with its
    /// own event queue to handle clipboard requests, or shares the one there is.
    ///
    /// # Safety
    ///
    /// `display` must be a valid `*mut wl_display` pointer, and it must remain
    /// valid for as long as `Clipboard` object is alive.
    pub unsafe fn new(display: *mut c_void) -> Self {
        let mut shared = SHARED.lock().unwrap();
        if let Some(worker) = shared.upgrade().filter(|w| w.display == display as usize) {
            return Self(worker);
        }
        let backend = unsafe { Backend::from_foreign_display(display.cast()) };
        let connection = Connection::from_backend(backend);

        // Create channel to send data to clipboard thread.
        let (request_sender, rx_chan) = channel::channel();
        // Create channel to get data from the clipboard thread.
        let (clipboard_reply_sender, request_receiver) = mpsc::channel();

        let name = String::from("smithay-clipboard");
        let clipboard_thread = worker::spawn(name, connection, rx_chan, clipboard_reply_sender);
        dnd::set_commands(Some(request_sender.clone()));

        let worker = Arc::new(Worker {
            display: display as usize,
            request_receiver: Mutex::new(request_receiver),
            request_sender,
            clipboard_thread,
        });
        *shared = Arc::downgrade(&worker);
        Self(worker)
    }

    fn load_with(&self, command: worker::Command) -> Result<String> {
        let receiver = self.0.request_receiver.lock().unwrap();
        let _ = self.0.request_sender.send(command);

        if let Ok(reply) = receiver.recv() {
            reply
        } else {
            // The clipboard thread is dead, however we shouldn't crash downstream, so
            // propogating an error.
            Err(std::io::Error::other("clipboard is dead."))
        }
    }

    /// Load clipboard data.
    ///
    /// Loads content from a clipboard on a last observed seat.
    pub fn load(&self) -> Result<String> {
        self.load_with(worker::Command::Load)
    }

    /// Store to a clipboard.
    ///
    /// Stores to a clipboard on a last observed seat.
    pub fn store<T: Into<String>>(&self, text: T) {
        let request = worker::Command::Store(text.into());
        let _ = self.0.request_sender.send(request);
    }

    /// Load primary clipboard data.
    ///
    /// Loads content from a  primary clipboard on a last observed seat.
    pub fn load_primary(&self) -> Result<String> {
        self.load_with(worker::Command::LoadPrimary)
    }

    /// Store to a primary clipboard.
    ///
    /// Stores to a primary clipboard on a last observed seat.
    pub fn store_primary<T: Into<String>>(&self, text: T) {
        let request = worker::Command::StorePrimary(text.into());
        let _ = self.0.request_sender.send(request);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Shutdown smithay-clipboard.
        dnd::set_commands(None);
        let _ = self.request_sender.send(worker::Command::Exit);
        if let Some(clipboard_thread) = self.clipboard_thread.take() {
            let _ = clipboard_thread.join();
        }
    }
}
