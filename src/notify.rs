//! Desktop notifications (`notify-send` with click-to-focus) and synthesized notification sounds.

use std::f32::consts::{PI, TAU};
use std::io::Read;
use std::os::unix::io::FromRawFd;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::protocol::{wl_registry, wl_seat::WlSeat, wl_surface::WlSurface};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::xdg::activation::v1::client::{xdg_activation_token_v1::{self, XdgActivationTokenV1}, xdg_activation_v1::XdgActivationV1};

use crate::config::NotificationTone;
use crate::pane::PaneId;

/// Handle to raise this S-term window on Wayland using an `xdg_activation_v1` token (e.g. from a
/// clicked desktop notification). Bound once at startup on the main thread; calling `activate`
/// only writes a request + flushes, so it is safe to call from a background thread even while the
/// window is minimized or hidden.
#[derive(Clone)]
pub struct WaylandActivator {
    conn: Connection,
    surface: WlSurface,
    activation: XdgActivationV1,
}

#[derive(Default)]
struct RegState {
    activation: Option<XdgActivationV1>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for RegState {
    fn event(state: &mut Self, registry: &wl_registry::WlRegistry, event: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_registry::Event::Global { name, interface, version } = event {
            if interface == "xdg_activation_v1" && state.activation.is_none() {
                state.activation = Some(registry.bind::<XdgActivationV1, _, _>(name, version.min(1), qh, ()));
            }
        }
    }
}

impl Dispatch<XdgActivationV1, ()> for RegState {
    fn event(_: &mut Self, _: &XdgActivationV1, _: <XdgActivationV1 as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

/// Waits for the token of `WaylandActivator::token`.
#[derive(Default)]
struct TokenState(Option<String>);

impl Dispatch<XdgActivationTokenV1, ()> for TokenState {
    fn event(state: &mut Self, _: &XdgActivationTokenV1, event: xdg_activation_token_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_activation_token_v1::Event::Done { token } = event {
            state.0 = Some(token);
        }
    }
}

impl WaylandActivator {
    /// A token that lets a program S-term opens (the file manager, a browser) come to the front, since the user just
    /// clicked or pressed a key here. Asks the compositor: not on the UI thread.
    pub fn token(&self) -> Option<String> {
        let (seat, serial) = smithay_clipboard::dnd::last_input()?;
        // Safety: the seat the clipboard's client last heard of; it forgets one that is removed.
        let id = unsafe { ObjectId::from_ptr(WlSeat::interface(), seat as *mut _).ok()? };
        let seat = WlSeat::from_id(&self.conn, id).ok()?;
        let mut queue = self.conn.new_event_queue::<TokenState>();
        let token = self.activation.get_activation_token(&queue.handle(), ());
        token.set_serial(serial, &seat);
        token.set_surface(&self.surface);
        token.commit();
        let mut state = TokenState::default();
        // (It is answered at once, before the round trip ends.)
        queue.roundtrip(&mut state).ok()?;
        token.destroy();
        state.0.filter(|t| !t.is_empty())
    }

    /// Binds `xdg_activation_v1` for the eframe window on Wayland. Returns `None` on X11 or if
    /// the compositor doesn't advertise `xdg_activation_v1`.
    pub fn from_creation(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        let RawDisplayHandle::Wayland(d) = cc.display_handle().ok()?.as_raw() else { return None };
        let RawWindowHandle::Wayland(w) = cc.window_handle().ok()?.as_raw() else { return None };
        // Safety: eframe keeps the wl_display and wl_surface alive for the whole app lifetime,
        // and `from_foreign_display` runs in guest mode (never closes the display on drop).
        let backend = unsafe { Backend::from_foreign_display(d.display.as_ptr().cast()) };
        let conn = Connection::from_backend(backend);
        let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), w.surface.as_ptr().cast()).ok()? };
        let surface = WlSurface::from_id(&conn, id).ok()?;
        let mut queue = conn.new_event_queue::<RegState>();
        let qh = queue.handle();
        let _registry = conn.display().get_registry(&qh, ());
        let mut state = RegState::default();
        queue.roundtrip(&mut state).ok()?;
        let activation = state.activation?;
        Some(Self { conn, surface, activation })
    }

    /// Asks the Wayland compositor to raise and focus this window using a compositor-issued token.
    pub fn activate(&self, token: &str) {
        if token.is_empty() {
            return;
        }
        self.activation.activate(token.to_string(), &self.surface);
        let _ = self.conn.flush();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    /// User-selected notification preset (command finished, AI agent ready).
    Tone(NotificationTone),
    /// Soft single warm bubble tap (terminal bell).
    Bell,
}

/// Spawns `notify-send` with `-A default=Open` and `--activation-token-fd=3`, returning
/// `(clicked_default, activation_token)`. Returns `None` if `notify-send` doesn't support those flags.
fn run_notify_with_token(summary: &str, body: &str) -> Option<(bool, Option<String>)> {
    let mut fds = [0i32; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return None;
    }
    let (r_fd, w_fd) = (fds[0], fds[1]);
    unsafe {
        libc::fcntl(r_fd, libc::F_SETFD, libc::FD_CLOEXEC);
        libc::fcntl(w_fd, libc::F_SETFD, libc::FD_CLOEXEC);
    }
    // Always close `r_fd` on drop.
    let mut token_reader = unsafe { std::fs::File::from_raw_fd(r_fd) };

    let mut cmd = Command::new("notify-send");
    cmd.args([
        "--app-name=S-term",
        "--icon=s-term",
        "-t",
        "5000",
        "-h",
        "string:desktop-entry:s-term",
        "-A",
        "default=Open",
        "--activation-token-fd=3",
        "--",
        summary,
        body,
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(move || {
            if w_fd != 3 && libc::dup2(w_fd, 3) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = cmd.spawn();
    // Close write end in the parent so `token_reader` sees EOF once notify-send exits.
    unsafe {
        libc::close(w_fd);
    }
    let out = child.ok()?.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    let mut tok = String::new();
    let _ = token_reader.read_to_string(&mut tok);
    let tok = tok.trim().to_string();
    let clicked = String::from_utf8_lossy(&out.stdout).trim() == "default";
    Some((clicked, (!tok.is_empty()).then_some(tok)))
}

/// Sends a notification and waits until it goes: whether it was clicked, with what lets a window come to the front then.
pub fn ask(summary: &str, body: &str) -> Option<(bool, Option<String>)> {
    run_notify_with_token(summary, &escape_markup(body))
}

/// Sends a desktop notification and optionally plays a sound. Clicking the notification activates
/// the window (using GNOME/Wayland's `xdg_activation_v1` token) and asks the app to jump to `pane`.
/// The body as plain text for a notification server that reads markup (`<b>`, `<a href>`, entities).
fn escape_markup(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

pub fn send(
    ctx: egui::Context,
    pane: PaneId,
    summary: String,
    body: String,
    sound: Option<Sound>,
    focus_tx: Sender<PaneId>,
    activator: Option<WaylandActivator>,
) {
    if let Some(s) = sound {
        play_sound(s);
    }
    // Text from a program in a pane reaches these: `--` keeps it from being read as notify-send's
    // options, and GNOME reads markup in the body, so that is escaped.
    let body = escape_markup(&body);
    let _ = std::thread::Builder::new().name("s-term-notify".into()).spawn(move || {
        // 1. Modern notify-send (>= 0.8.4): click action + Wayland activation token.
        if let Some((clicked, token)) = run_notify_with_token(&summary, &body) {
            if clicked {
                if let (Some(act), Some(tok)) = (&activator, token.as_deref()) {
                    act.activate(tok);
                }
                let _ = focus_tx.send(pane);
                ctx.request_repaint();
            }
            return;
        }
        // 2. Fallback: notify-send >= 0.8 without `--activation-token-fd`.
        let out = Command::new("notify-send")
            .args([
                "--app-name=S-term",
                "--icon=s-term",
                "-t",
                "5000",
                "-h",
                "string:desktop-entry:s-term",
                "-A",
                "default=Open",
                "--",
                &summary,
                &body,
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        match out {
            Ok(o) if o.status.success() => {
                if String::from_utf8_lossy(&o.stdout).trim() == "default" {
                    let _ = focus_tx.send(pane);
                    ctx.request_repaint();
                }
            }
            // 3. Fallback for older notify-send (< 0.8) without `-A`.
            _ => {
                let _ = Command::new("notify-send")
                    .args(["--app-name=S-term", "--icon=s-term", "-t", "5000", "-h", "string:desktop-entry:s-term", "--", &summary, &body])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
    });
}

/// Plays a synthesized notification sound on a background thread using PipeWire / PulseAudio / ALSA.
pub fn play_sound(sound: Sound) {
    let _ = std::thread::Builder::new().name("s-term-sound".into()).spawn(move || {
        let Some(path) = ensure_wav(sound) else { return };
        let players: &[(&str, &[&str])] = &[
            ("pw-play", &[]),
            ("paplay", &[]),
            ("aplay", &["-q"]),
        ];
        for &(bin, args) in players {
            if Command::new(bin)
                .args(args)
                .arg(&path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
            {
                return;
            }
        }
    });
}

fn cache_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CACHE_HOME").filter(|d| !d.is_empty()).map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("s-term/sounds"))
}

fn file_name(sound: Sound) -> &'static str {
    match sound {
        Sound::Tone(NotificationTone::Bubble) => "tone-bubble-v1.wav",
        Sound::Tone(NotificationTone::Steam) => "tone-steam-v1.wav",
        Sound::Tone(NotificationTone::Blip) => "tone-blip-v1.wav",
        Sound::Tone(NotificationTone::Triad) => "tone-triad-v1.wav",
        Sound::Tone(NotificationTone::Flourish) => "tone-flourish-v1.wav",
        Sound::Tone(NotificationTone::Rhodes) => "tone-rhodes-v1.wav",
        Sound::Bell => "tone-bell-v1.wav",
    }
}

pub fn ensure_wav(sound: Sound) -> Option<PathBuf> {
    let dir = cache_dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(file_name(sound));
    if !path.is_file() {
        let bytes = synth_wav(sound);
        let tmp = path.with_extension("wav.tmp");
        std::fs::write(&tmp, bytes).ok()?;
        let _ = std::fs::rename(tmp, &path);
    }
    Some(path)
}

// ------------------------------------------------------------------------------------ DSP helpers

const SR: u32 = 44_100;
const SR_F: f32 = SR as f32;

fn atk(dt: f32, ms: f32) -> f32 {
    let s = ms / 1000.0;
    if dt >= s { 1.0 } else { 0.5 - 0.5 * (PI * dt / s).cos() }
}

fn lowpass1(sig: &[f32], cutoff_hz: f32) -> Vec<f32> {
    let rc = 1.0 / (TAU * cutoff_hz);
    let dt = 1.0 / SR_F;
    let a = dt / (rc + dt);
    let mut out = vec![0.0f32; sig.len()];
    let mut y = 0.0f32;
    for (o, &x) in out.iter_mut().zip(sig) {
        y += a * (x - y);
        *o = y;
    }
    out
}

fn biquad_lp(sig: &[f32], fc: f32, q: f32) -> Vec<f32> {
    let w0 = TAU * fc / SR_F;
    let (cw, sw) = (w0.cos(), w0.sin());
    let alpha = sw / (2.0 * q);
    let a0 = 1.0 + alpha;
    let b0 = ((1.0 - cw) * 0.5) / a0;
    let b1 = (1.0 - cw) / a0;
    let b2 = b0;
    let a1 = (-2.0 * cw) / a0;
    let a2 = (1.0 - alpha) / a0;
    let mut out = vec![0.0f32; sig.len()];
    let (mut x1, mut x2, mut y1, mut y2) = (0.0f32, 0.0, 0.0, 0.0);
    for (o, &x0) in out.iter_mut().zip(sig) {
        let y0 = b0 * x0 + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
        *o = y0;
        x2 = x1;
        x1 = x0;
        y2 = y1;
        y1 = y0;
    }
    out
}

fn add_room(dry: &[f32], taps: &[(f32, f32, f32)]) -> (Vec<f32>, Vec<f32>) {
    let mut l = dry.to_vec();
    let mut r = dry.to_vec();
    for &(delay_s, gl, gr) in taps {
        let d = (delay_s * SR_F) as usize;
        for i in d..dry.len() {
            l[i] += gl * dry[i - d];
            r[i] += gr * dry[i - d];
        }
    }
    (l, r)
}

fn lush_room(dry: &[f32], wet: f32) -> (Vec<f32>, Vec<f32>) {
    const TAPS: &[(f32, f32, f32)] = &[
        (0.013, 0.35, 0.12),
        (0.021, 0.15, 0.34),
        (0.034, 0.25, 0.16),
        (0.049, 0.12, 0.22),
        (0.071, 0.14, 0.10),
        (0.097, 0.08, 0.12),
        (0.131, 0.05, 0.06),
        (0.173, 0.03, 0.04),
    ];
    let n = dry.len();
    let (mut wl, mut wr) = (vec![0.0f32; n], vec![0.0f32; n]);
    for &(ds, gl, gr) in TAPS {
        let d = (ds * SR_F) as usize;
        for i in d..n {
            wl[i] += gl * dry[i - d];
            wr[i] += gr * dry[i - d];
        }
    }
    let wl = biquad_lp(&wl, 3200.0, 0.7);
    let wr = biquad_lp(&wr, 3000.0, 0.7);
    let l: Vec<f32> = (0..n).map(|i| dry[i] + wet * wl[i]).collect();
    let r: Vec<f32> = (0..n).map(|i| dry[i] + wet * wr[i]).collect();
    (l, r)
}

fn encode_stereo_wav(left: &[f32], right: &[f32], peak_target: f32) -> Vec<u8> {
    let n = left.len();
    let pk = left.iter().chain(right).fold(1e-9_f32, |m, &x| m.max(x.abs()));
    let scale = peak_target / pk;
    let fade = ((0.025 * SR_F) as usize).min(n);

    let mut pcm = Vec::with_capacity(n * 4);
    for i in 0..n {
        let f = if i < n - fade { 1.0 } else { (n - 1 - i) as f32 / fade.max(1) as f32 };
        let l = (left[i] * scale * f).tanh().clamp(-1.0, 1.0);
        let r = (right[i] * scale * f).tanh().clamp(-1.0, 1.0);
        pcm.extend_from_slice(&((l * i16::MAX as f32) as i16).to_le_bytes());
        pcm.extend_from_slice(&((r * i16::MAX as f32) as i16).to_le_bytes());
    }

    let data_len = pcm.len() as u32;
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&2u16.to_le_bytes()); // stereo
    wav.extend_from_slice(&SR.to_le_bytes());
    wav.extend_from_slice(&(SR * 4).to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(&pcm);
    wav
}

// ------------------------------------------------------------------------------------ presets

/// Synthesizes a 44.1 kHz 16-bit stereo WAV for `sound`.
fn synth_wav(sound: Sound) -> Vec<u8> {
    match sound {
        // #15 Deep bubble: low, creamy, zero-treble double-bubble (C4 -> G4).
        Sound::Tone(NotificationTone::Bubble) => {
            let n = (SR_F * 0.32) as usize;
            let notes = [(0.0f32, 261.63f32, 0.055f32, 0.88f32), (0.082, 392.00, 0.088, 1.0)];
            let mut dry = vec![0.0f32; n];
            for (i, slot) in dry.iter_mut().enumerate() {
                let t = i as f32 / SR_F;
                let mut s = 0.0;
                for (st, f0, tau, amp) in notes {
                    let dt = t - st;
                    if dt < 0.0 { continue; }
                    let env = atk(dt, 4.0) * (-dt / tau).exp();
                    let ph = TAU * f0 * (dt - 0.10 * 0.018 * (1.0 - (-dt / 0.018).exp()));
                    s += amp * env * (ph.sin() + 0.22 * (-dt / 0.025).exp() * (2.0 * ph).sin());
                }
                *slot = s;
            }
            let dry = biquad_lp(&dry, 1400.0, 0.9);
            let (l, r) = lush_room(&dry, 0.16);
            encode_stereo_wav(&l, &r, 0.56)
        }
        // #02 Steam: warm punchy two-tap + quiet octave shimmer (B4 -> F#5 + B5).
        Sound::Tone(NotificationTone::Steam) => {
            let n = (SR_F * 0.34) as usize;
            let notes = [(0.0f32, 493.88f32, 0.042f32, 0.85f32), (0.072, 739.99, 0.072, 1.0), (0.076, 987.77, 0.045, 0.25)];
            let mut dry = vec![0.0f32; n];
            for (i, slot) in dry.iter_mut().enumerate() {
                let t = i as f32 / SR_F;
                let mut s = 0.0;
                for (st, f0, tau, amp) in notes {
                    let dt = t - st;
                    if dt < 0.0 { continue; }
                    let env = atk(dt, 2.0) * (-dt / tau).exp();
                    let ph = TAU * f0 * (dt - 0.04 * 0.010 * (1.0 - (-dt / 0.010).exp()));
                    let tone = ph.sin() + 0.22 * (-dt / 0.022).exp() * (2.0 * ph).sin() - 0.08 * (-dt / 0.018).exp() * (3.0 * ph).sin();
                    s += amp * env * tone;
                }
                *slot = s;
            }
            let dry = lowpass1(&dry, 4200.0);
            let (l, r) = add_room(&dry, &[(0.018, 0.12, 0.07), (0.036, 0.05, 0.10)]);
            encode_stereo_wav(&l, &r, 0.52)
        }
        // #04 Blip: warm rounded low-mid double-blip (G4 -> C5).
        Sound::Tone(NotificationTone::Blip) => {
            let n = (SR_F * 0.28) as usize;
            let notes = [(0.0f32, 392.00f32, 0.042f32, 0.85f32), (0.075, 523.25, 0.068, 1.0)];
            let mut dry = vec![0.0f32; n];
            for (i, slot) in dry.iter_mut().enumerate() {
                let t = i as f32 / SR_F;
                let mut s = 0.0;
                for (st, f0, tau, amp) in notes {
                    let dt = t - st;
                    if dt < 0.0 { continue; }
                    let env = atk(dt, 3.0) * (-dt / tau).exp();
                    let ph = TAU * f0 * (dt - 0.06 * 0.012 * (1.0 - (-dt / 0.012).exp()));
                    let tone = ph.sin() + 0.30 * (-dt / 0.020).exp() * (2.0 * ph).sin() + 0.07 * (-dt / 0.010).exp() * (3.0 * ph).sin();
                    s += amp * env * tone;
                }
                *slot = s;
            }
            let dry = lowpass1(&dry, 3200.0);
            let (l, r) = add_room(&dry, &[(0.016, 0.10, 0.06), (0.030, 0.04, 0.08)]);
            encode_stereo_wav(&l, &r, 0.52)
        }
        // #08 Micro triad: snappy 3-note rising triad (C5 -> E5 -> G5).
        Sound::Tone(NotificationTone::Triad) => {
            let n = (SR_F * 0.36) as usize;
            let notes = [(0.0f32, 523.25f32, 0.045f32, 0.72f32), (0.055, 659.25, 0.050, 0.85), (0.110, 783.99, 0.095, 1.0)];
            let mut dry = vec![0.0f32; n];
            for (i, slot) in dry.iter_mut().enumerate() {
                let t = i as f32 / SR_F;
                let mut s = 0.0;
                for (st, f0, tau, amp) in notes {
                    let dt = t - st;
                    if dt < 0.0 { continue; }
                    let env = atk(dt, 2.0) * (-dt / tau).exp();
                    let ph = TAU * f0 * (dt - 0.04 * 0.010 * (1.0 - (-dt / 0.010).exp()));
                    let tone = ph.sin() + 0.24 * (-dt / 0.020).exp() * (2.0 * ph).sin() + 0.06 * (-dt / 0.010).exp() * (4.0 * ph).sin();
                    s += amp * env * tone;
                }
                *slot = s;
            }
            let dry = lowpass1(&dry, 4500.0);
            let (l, r) = add_room(&dry, &[(0.018, 0.11, 0.07), (0.036, 0.05, 0.09)]);
            encode_stereo_wav(&l, &r, 0.50)
        }
        // #13 Flourish: confident 3-note flourish (D5 -> F#5 -> A5) + warm sub pad & sparkle.
        Sound::Tone(NotificationTone::Flourish) => {
            let n = (SR_F * 0.58) as usize;
            let notes = [
                (0.000f32, 587.33f32, 0.065f32, 0.70f32),
                (0.065, 739.99, 0.075, 0.82),
                (0.130, 880.00, 0.170, 1.00),
                (0.130, 293.66, 0.200, 0.38),
                (0.135, 1174.66, 0.140, 0.25),
            ];
            let mut dry = vec![0.0f32; n];
            for (i, slot) in dry.iter_mut().enumerate() {
                let t = i as f32 / SR_F;
                let mut s = 0.0;
                for (st, f0, tau, amp) in notes {
                    let dt = t - st;
                    if dt < 0.0 { continue; }
                    let env = atk(dt, 3.0) * (-dt / tau).exp();
                    let ph = TAU * f0 * dt;
                    let sh = (-dt / 0.035).exp();
                    let tone = ph.sin() + 0.25 * sh * (2.0 * ph).sin() + 0.08 * sh * (3.0 * ph).sin();
                    s += amp * env * tone;
                }
                *slot = s;
            }
            let dry = biquad_lp(&dry, 4400.0, 0.9);
            let (l, r) = lush_room(&dry, 0.30);
            encode_stereo_wav(&l, &r, 0.50)
        }
        // #16 Rhodes: warm lo-fi electric piano tine + F4 -> C5/E5 interval.
        Sound::Tone(NotificationTone::Rhodes) => {
            let n = (SR_F * 0.58) as usize;
            let notes = [(0.0f32, 349.23f32, 0.16f32, 0.78f32), (0.095, 523.25, 0.22, 0.95), (0.100, 659.25, 0.18, 0.52)];
            let mut dry = vec![0.0f32; n];
            for (i, slot) in dry.iter_mut().enumerate() {
                let t = i as f32 / SR_F;
                let mut s = 0.0;
                for (st, f0, tau, amp) in notes {
                    let dt = t - st;
                    if dt < 0.0 { continue; }
                    let env = atk(dt, 3.5) * (-dt / tau).exp();
                    let ph = TAU * f0 * dt;
                    let tine = 0.14 * (-dt / 0.014).exp() * (7.0 * ph).sin();
                    let body = ph.sin() + 0.22 * (-dt / 0.05).exp() * (2.0 * ph).sin() + 0.06 * (3.0 * ph).sin();
                    let trem = 1.0 - 0.06 * (TAU * 5.2 * dt).sin();
                    s += amp * env * trem * (body + tine);
                }
                *slot = s;
            }
            let dry = biquad_lp(&dry, 3400.0, 0.7);
            let (l, r) = lush_room(&dry, 0.26);
            encode_stereo_wav(&l, &r, 0.52)
        }
        // Soft single warm bubble pop (E4) for terminal bells.
        Sound::Bell => {
            let n = (SR_F * 0.24) as usize;
            let mut dry = vec![0.0f32; n];
            for (i, slot) in dry.iter_mut().enumerate() {
                let t = i as f32 / SR_F;
                let env = atk(t, 4.0) * (-t / 0.068).exp();
                let ph = TAU * 329.63 * (t - 0.09 * 0.016 * (1.0 - (-t / 0.016).exp()));
                *slot = env * (ph.sin() + 0.20 * (-t / 0.022).exp() * (2.0 * ph).sin());
            }
            let dry = biquad_lp(&dry, 1400.0, 0.9);
            let (l, r) = lush_room(&dry, 0.15);
            encode_stereo_wav(&l, &r, 0.46)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_bodies_are_plain_text() {
        assert_eq!(escape_markup("<a href=\"x\">Allow</a> & go"), "&lt;a href=\"x\"&gt;Allow&lt;/a&gt; &amp; go");
    }

    #[test]
    fn synthesized_wavs_are_valid_and_unclipped() {
        let all = NotificationTone::ALL.into_iter().map(Sound::Tone).chain([Sound::Bell]);
        for sound in all {
            let wav = synth_wav(sound);
            assert_eq!(&wav[0..4], b"RIFF");
            assert_eq!(&wav[8..12], b"WAVE");
            assert_eq!(&wav[36..40], b"data");
            let samples: Vec<i16> = wav[44..].chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
            assert!(samples.len() > 15_000);
            assert_eq!(samples[0], 0);
            assert!(samples.last().unwrap().abs() < 16);
            let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap() as f32 / i16::MAX as f32;
            assert!(peak > 0.20 && peak < 0.85, "{sound:?} peak {peak} out of comfortable range");
        }
    }
}
