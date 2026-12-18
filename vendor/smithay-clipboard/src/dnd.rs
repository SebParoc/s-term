//! Drag and drop of files, on the clipboard's own data device (S-term's addition; see README.md).
//!
//! What happens is told to the handler (`set_handler`) on the clipboard's thread, as it comes: a drag enters a
//! surface, says what it carries, moves, and is dropped or leaves. `start_drag` drags files out, while a mouse
//! button pressed in one of the app's surfaces is still held.

use std::io::Read;
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::os::unix::io::AsRawFd;
use std::sync::{Arc, Mutex};

use sctk::data_device_manager::WritePipe;
use sctk::data_device_manager::data_offer::DragOffer;
use sctk::data_device_manager::data_source::DragSource;
use sctk::reexports::calloop::PostAction;
use sctk::reexports::calloop::channel::Sender;
use sctk::reexports::client::globals::GlobalList;
use sctk::reexports::client::protocol::wl_buffer::{self, WlBuffer};
use sctk::reexports::client::protocol::wl_compositor::{self, WlCompositor};
use sctk::reexports::client::protocol::wl_data_device::WlDataDevice;
use sctk::reexports::client::protocol::wl_data_device_manager::DndAction;
use sctk::reexports::client::protocol::wl_data_source::WlDataSource;
use sctk::reexports::client::protocol::wl_seat::WlSeat;
use sctk::reexports::client::protocol::wl_shm::{self, WlShm};
use sctk::reexports::client::protocol::wl_shm_pool::{self, WlShmPool};
use sctk::reexports::client::protocol::wl_surface::{self, WlSurface};
use sctk::reexports::client::{Connection, Dispatch, Proxy, QueueHandle};

use crate::state::{State, set_non_blocking};
use crate::worker::Command;

/// The list of files a drag carries (RFC 2483).
const URI_LIST: &str = "text/uri-list";
/// More than this from the program dragging is not a list of files.
const MAX_DATA: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone)]
pub enum Event {
    /// A drag that carries files came over a surface (its `wl_surface` pointer), at `x`, `y` in its logical pixels.
    /// `own`: it is the one `start_drag` began.
    Enter { surface: usize, x: f64, y: f64, own: bool },
    /// The files the drag carries, as a `text/uri-list`: sent once they have come, before any `Drop`.
    Data(String),
    Motion { x: f64, y: f64 },
    /// The drag went elsewhere, or was given up.
    Leave,
    /// It was let go here. `uris` is what `Data` said; the drag is over (no `Leave` follows).
    Drop { x: f64, y: f64, uris: String, own: bool },
    /// The drag `start_drag` began is over; `taken`: something accepted it.
    Ended { taken: bool },
}

/// A picture that follows the pointer: premultiplied ARGB8888 in native byte order, `width` by `height` buffer
/// pixels at `scale` of them per logical one, its top left corner `offset` logical pixels from the pointer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Icon {
    pub width: u32,
    pub height: u32,
    pub scale: u32,
    pub offset: (i32, i32),
    pub argb: Vec<u32>,
}

/// What to drag out: the files as a `text/uri-list`, and as plain text for programs that take only that.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drag {
    pub uris: String,
    pub text: String,
    pub icon: Option<Icon>,
}

type Handler = Arc<dyn Fn(Event) + Send + Sync>;

static HANDLER: Mutex<Option<Handler>> = Mutex::new(None);
static COMMANDS: Mutex<Option<Sender<Command>>> = Mutex::new(None);
static INPUT: Mutex<Option<(usize, u32)>> = Mutex::new(None);

/// Sets what hears of drags. It is called on the clipboard's thread and must not wait.
pub fn set_handler(handler: impl Fn(Event) + Send + Sync + 'static) {
    *HANDLER.lock().unwrap() = Some(Arc::new(handler));
}

/// Starts dragging files out of the app, from the surface where the mouse button now held was pressed. Returns
/// false when there is no Wayland clipboard to do it with. The compositor may still refuse, without a word.
pub fn start_drag(drag: Drag) -> bool {
    send(Command::StartDrag(Box::new(drag)))
}

/// Says whether what is dragged over the app could be dropped where it now is, for the pointer's shape; a drop where
/// it couldn't leaves instead. A drag that enters is accepted until this says otherwise.
pub fn accept(yes: bool) {
    send(Command::AcceptDrag(yes));
}

/// The seat (its `wl_seat` pointer) and serial of the last key or mouse button the app got: what the compositor asks
/// for before it lets another program's window come to the front (xdg_activation_v1).
pub fn last_input() -> Option<(usize, u32)> {
    *INPUT.lock().unwrap()
}

pub(crate) fn note_input(seat: &WlSeat, serial: u32) {
    *INPUT.lock().unwrap() = Some((seat.id().as_ptr() as usize, serial));
}

pub(crate) fn forget_input(seat: &WlSeat) {
    INPUT.lock().unwrap().take_if(|i| i.0 == seat.id().as_ptr() as usize);
}

fn send(command: Command) -> bool {
    COMMANDS.lock().unwrap().as_ref().is_some_and(|c| c.send(command).is_ok())
}

pub(crate) fn set_commands(sender: Option<Sender<Command>>) {
    *COMMANDS.lock().unwrap() = sender;
}

fn tell(event: Event) {
    let handler = HANDLER.lock().unwrap().clone();
    if let Some(handler) = handler {
        handler(event);
    }
}

/// A drag over one of the app's surfaces.
struct Over {
    offer: DragOffer,
    own: bool,
    accepted: bool,
    /// What the compositor has settled on. Finishing with none is a protocol error, which ends the app.
    action: DndAction,
    data: Option<String>,
    /// Where it was let go, while its data hasn't come yet.
    dropped: Option<(f64, f64)>,
    at: (f64, f64),
    /// Tells this drag's data from an earlier one's that comes late.
    id: u64,
}

/// The drag this app started.
struct Out {
    source: DragSource,
    uris: Arc<[u8]>,
    text: Arc<[u8]>,
    icon: Option<(WlSurface, WlBuffer)>,
}

#[derive(Default)]
pub(crate) struct Dnd {
    over: Option<Over>,
    out: Option<Out>,
    /// The last press of a mouse button and the surface it was in, while a button is held.
    press: Option<(u32, WlSurface)>,
    compositor: Option<WlCompositor>,
    shm: Option<WlShm>,
    ids: u64,
}

impl Dnd {
    pub(crate) fn new(globals: &GlobalList, qh: &QueueHandle<State>) -> Self {
        // (Version 4 at most: from 5 on, an icon's offset is a request of its own.)
        Self { compositor: globals.bind(qh, 1..=4, ()).ok(), shm: globals.bind(qh, 1..=1, ()).ok(), ..Default::default() }
    }
}

impl State {
    pub(crate) fn drag_entered(&mut self, device: &WlDataDevice, x: f64, y: f64, surface: &WlSurface) {
        self.dnd.over = None;
        let Some(offer) = self.offer_of(device) else { return };
        if !offer.with_mime_types(|t| t.iter().any(|t| t == URI_LIST)) {
            offer.accept_mime_type(offer.serial, None);
            return;
        }
        self.dnd.ids += 1;
        let id = self.dnd.ids;
        // Only copying is asked for: after a move the program dragging may delete what it dragged, and a path typed
        // into a terminal has copied nothing.
        offer.accept_mime_type(offer.serial, Some(URI_LIST.to_string()));
        offer.set_actions(DndAction::Copy, DndAction::Copy);
        let own = self.dnd.out.is_some();
        let pipe = offer.receive(URI_LIST.to_string());
        self.dnd.over = Some(Over { offer, own, accepted: true, action: DndAction::empty(), data: None, dropped: None, at: (x, y), id });
        tell(Event::Enter { surface: surface.id().as_ptr() as usize, x, y, own });
        match pipe {
            Ok(pipe) if set_non_blocking(pipe.as_raw_fd()).is_ok() => {
                let (mut buf, mut data) = ([0u8; 8192], Vec::new());
                let _ = self.loop_handle.insert_source(pipe, move |_, file, state| {
                    let file = unsafe { file.get_mut() };
                    loop {
                        match file.read(&mut buf) {
                            Ok(0) => {
                                state.drag_data(id, String::from_utf8_lossy(&data).into_owned());
                                break PostAction::Remove;
                            },
                            Ok(n) if data.len() + n <= MAX_DATA => data.extend_from_slice(&buf[..n]),
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break PostAction::Continue,
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {},
                            _ => {
                                state.drag_data(id, String::new());
                                break PostAction::Remove;
                            },
                        }
                    }
                });
            },
            _ => self.drag_data(id, String::new()),
        }
    }

    fn drag_data(&mut self, id: u64, uris: String) {
        let Some(over) = self.dnd.over.as_mut().filter(|o| o.id == id) else { return };
        over.data = Some(uris.clone());
        if over.dropped.is_none() {
            tell(Event::Data(uris));
        }
        self.drag_settle();
    }

    pub(crate) fn drag_moved(&mut self, x: f64, y: f64) {
        if let Some(over) = &mut self.dnd.over {
            over.at = (x, y);
            tell(Event::Motion { x, y });
        }
    }

    pub(crate) fn drag_left(&mut self) {
        // (A drop is followed by a leave on some compositors: the drop still settles.)
        if self.dnd.over.as_ref().is_some_and(|o| o.dropped.is_none()) {
            self.dnd.over = None;
            tell(Event::Leave);
        }
    }

    pub(crate) fn drag_action(&mut self, action: DndAction) {
        if let Some(over) = &mut self.dnd.over {
            over.action = action;
        }
    }

    pub(crate) fn drag_accept(&mut self, yes: bool) {
        let Some(over) = self.dnd.over.as_mut().filter(|o| o.dropped.is_none() && o.accepted != yes) else { return };
        over.accepted = yes;
        over.offer.accept_mime_type(over.offer.serial, yes.then(|| URI_LIST.to_string()));
        let actions = if yes { DndAction::Copy } else { DndAction::empty() };
        over.offer.set_actions(actions, actions);
    }

    pub(crate) fn drag_dropped(&mut self) {
        if let Some(over) = &mut self.dnd.over {
            over.dropped = Some(over.at);
            self.drag_settle();
        }
    }

    /// Once it has been let go and its data has come: tells the app, and the program that dragged it.
    fn drag_settle(&mut self) {
        if !self.dnd.over.as_ref().is_some_and(|o| o.dropped.is_some() && o.data.is_some()) {
            return;
        }
        let Some(Over { offer, own, accepted, action, data: Some(uris), dropped: Some((x, y)), .. }) = self.dnd.over.take() else { return };
        if accepted && (offer.inner().version() < 3 || action.intersects(DndAction::Copy | DndAction::Move)) {
            offer.finish();
        }
        offer.destroy();
        tell(Event::Drop { x, y, uris, own });
    }

    fn offer_of(&self, device: &WlDataDevice) -> Option<DragOffer> {
        self.seats.values().filter_map(|s| s.data_device.as_ref()).find(|d| d.inner() == device)?.data().drag_offer()
    }

    pub(crate) fn start_drag(&mut self, drag: Drag) {
        let over = || tell(Event::Ended { taken: false });
        if self.dnd.out.is_some() {
            return;
        }
        let Some((serial, origin)) = self.dnd.press.clone() else { return over() };
        let Some(device) = self.latest_seat.as_ref().and_then(|s| self.seats.get(s)).and_then(|s| s.data_device.as_ref()) else { return over() };
        let Some(manager) = &self.data_device_manager_state else { return over() };
        let types = [URI_LIST, "text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];
        let source = manager.create_drag_and_drop_source(&self.queue_handle, types, DndAction::Copy);
        let icon = drag.icon.as_ref().and_then(|i| self.icon(i));
        source.start_drag(device, &origin, icon.as_ref().map(|(s, _)| s), serial);
        if let (Some((surface, buffer)), Some(i)) = (&icon, &drag.icon) {
            if surface.version() >= 3 {
                surface.set_buffer_scale(i.scale as i32);
            }
            surface.attach(Some(buffer), i.offset.0, i.offset.1);
            surface.damage(0, 0, i32::MAX, i32::MAX);
            surface.commit();
        }
        self.dnd.out = Some(Out { source, uris: drag.uris.into_bytes().into(), text: drag.text.into_bytes().into(), icon });
    }

    /// A mouse button went down in a surface, or (None) came up.
    pub(crate) fn pointer_pressed(&mut self, press: Option<(u32, WlSurface)>) {
        // The compositor keeps the buttons to itself while a drag goes on: hearing of one means that it refused the
        // drag (the button was already up when the request came), which it doesn't say.
        if self.dnd.out.is_some() {
            self.drag_ended(false);
        }
        self.dnd.press = press;
    }

    /// Whether `source` is the drag this app started (and not the clipboard).
    pub(crate) fn is_drag(&self, source: &WlDataSource) -> bool {
        self.dnd.out.as_ref().is_some_and(|o| o.source.inner() == source)
    }

    pub(crate) fn drag_send(&mut self, mime: &str, pipe: WritePipe) {
        let Some(out) = &self.dnd.out else { return };
        let contents = if mime == URI_LIST { out.uris.clone() } else { out.text.clone() };
        self.send_contents(contents, pipe);
    }

    pub(crate) fn drag_ended(&mut self, taken: bool) {
        // (Dropping the source destroys it.)
        if let Some((surface, buffer)) = self.dnd.out.take().and_then(|o| o.icon) {
            surface.destroy();
            buffer.destroy();
        }
        self.dnd.press = None;
        tell(Event::Ended { taken });
    }

    fn icon(&self, icon: &Icon) -> Option<(WlSurface, WlBuffer)> {
        let (compositor, shm) = (self.dnd.compositor.as_ref()?, self.dnd.shm.as_ref()?);
        let (w, h) = (icon.width as usize, icon.height as usize);
        // (A size the scale doesn't divide is a protocol error.)
        if w == 0 || h == 0 || icon.scale == 0 || icon.argb.len() != w * h || !icon.width.is_multiple_of(icon.scale) || !icon.height.is_multiple_of(icon.scale) {
            return None;
        }
        let size = w * h * 4;
        // Safety: a new descriptor that nothing else owns.
        let fd = unsafe {
            let fd = libc::memfd_create(c"s-term-drag".as_ptr(), libc::MFD_CLOEXEC);
            if fd < 0 {
                return None;
            }
            OwnedFd::from_raw_fd(fd)
        };
        let bytes: Vec<u8> = icon.argb.iter().flat_map(|p| p.to_ne_bytes()).collect();
        let mut file = std::fs::File::from(fd);
        std::io::Write::write_all(&mut file, &bytes).ok()?;
        let pool = shm.create_pool(file.as_fd(), size as i32, &self.queue_handle, ());
        let buffer = pool.create_buffer(0, w as i32, h as i32, w as i32 * 4, wl_shm::Format::Argb8888, &self.queue_handle, ());
        pool.destroy();
        Some((compositor.create_surface(&self.queue_handle, ()), buffer))
    }
}

/// The icon's objects: nothing they say matters here.
macro_rules! ignore {
    ($($proxy:ty, $event:ty;)*) => {$(
        impl Dispatch<$proxy, (), State> for State {
            fn event(_: &mut State, _: &$proxy, _: $event, _: &(), _: &Connection, _: &QueueHandle<State>) {}
        }
    )*};
}

ignore! {
    WlCompositor, wl_compositor::Event;
    WlShm, wl_shm::Event;
    WlShmPool, wl_shm_pool::Event;
    WlBuffer, wl_buffer::Event;
    WlSurface, wl_surface::Event;
}
