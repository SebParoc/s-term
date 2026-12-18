# smithay-clipboard, with drag and drop

[smithay-clipboard](https://github.com/smithay/smithay-clipboard) 0.7.3 (MIT, see `LICENSE`), the crate egui-winit
reads and writes the Wayland clipboard with, plus what S-term needs for dragging files in and out of its window.
winit 0.30 has no drag and drop on Wayland.

Why here and not in a Wayland client of S-term's own: the clipboard and drag and drop are both events of one object,
`wl_data_device`. A program may make several, but Mutter sends a drag to only one of them, and which one changes each
time the window gains or loses the focus (`meta_wayland_drag_grab_set_focus` takes the first in a list that
`meta_wayland_data_device_set_focus` reverses); one made while the window has no focus takes the clipboard's off the
list for good (`get_data_device`). So the app must have one, and egui-winit's clipboard already does.

What differs from 0.7.3:

- `src/dnd.rs` is new: what is dragged over the window and dropped on it (`Event`, through `set_handler`), and
  starting a drag of files out of it (`start_drag`).
- `src/state.rs`: the data device's, offer's and source's drag events, which did nothing, call `dnd.rs`; the pointer's
  last press is kept, which `start_drag` must name; `send_request` takes the contents to send.
- `src/lib.rs`: every `Clipboard` on the same display shares one worker (egui-winit makes one per viewport).
- `src/worker.rs`: the commands of `dnd.rs`.

To update: take the new version's `src`, put these changes back, and try all of it with another program beside S-term:
a file dragged each way, out and back in again, and text copied and pasted each way.
