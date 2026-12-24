use super::*;
use std::sync::mpsc::{channel, Receiver};

/// A window's door with one pane in it: a real bash with S-term's marks, in a folder of its own.
struct Window {
    door: Arc<Door>,
    pane: Pane,
    dir: PathBuf,
    _events: Receiver<(PaneId, Event)>,
}

const CELL: egui::Vec2 = egui::vec2(8.0, 16.0);
const WIDE: GridSize = GridSize { cols: 90, rows: 20 };

impl Window {
    fn new(id: PaneId) -> Self {
        let dir = std::env::temp_dir().join(format!("s-term-phone-{}-{id}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rc = dir.join("rc");
        std::fs::write(&rc, format!("PS1='❯ '\n. '{}/scripts/s-term-prompt.sh'\nunset HISTFILE\n", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let (tx, events) = channel();
        let pane = Pane::spawn(id, tx, egui::Context::default(), Some(dir.clone()), WIDE, CELL, &format!("bash --noprofile --rcfile {} -i", rc.display()), 1000, Default::default(), false).unwrap();
        let door: Arc<Door> = Arc::default();
        lock(&door.handles).insert(id, pane.handle());
        Self { door, pane, dir, _events: events }
    }

    /// A phone's connection, as the host has it.
    fn phone(&self) -> Phone {
        let (mine, theirs) = UnixStream::pair().unwrap();
        let door = self.door.clone();
        std::thread::spawn(move || serve(theirs, Vec::new(), &door, || true));
        let (tx, rx) = channel();
        let reader = mine.try_clone().unwrap();
        std::thread::spawn(move || {
            for l in BufReader::new(reader).lines().map_while(Result::ok) {
                if tx.send(serde_json::from_str(&l).unwrap()).is_err() {
                    return;
                }
            }
        });
        Phone { s: mine, rx, lines: Default::default(), last: Value::Null, list: Value::Null, acks: true, screens: 0 }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// What the phone app does with the messages.
struct Phone {
    s: UnixStream,
    rx: Receiver<Value>,
    lines: std::collections::BTreeMap<u64, String>,
    last: Value,
    list: Value,
    acks: bool,
    screens: usize,
}

impl Phone {
    fn say(&mut self, v: Value) {
        self.s.write_all(format!("{v}\n").as_bytes()).unwrap();
    }

    fn take(&mut self, max: Duration) -> Option<Value> {
        let m = self.rx.recv_timeout(max).ok()?;
        let lines = |m: &Value| m["lines"].as_array().unwrap().iter().map(|l| (l[0].as_u64().unwrap(), l.as_array().unwrap()[2..].iter().map(|r| r[0].as_str().unwrap()).collect::<String>())).collect::<Vec<_>>();
        match m["is"].as_str() {
            Some("screen") => {
                if self.last["epoch"] != m["epoch"] {
                    self.lines.clear();
                }
                let (old, from) = (self.last["top"].as_u64().unwrap_or(0), m["from"].as_u64().unwrap());
                self.lines.retain(|n, _| !(old..from).contains(n));
                self.lines.extend(lines(&m));
                self.lines.retain(|n, _| *n >= m["first"].as_u64().unwrap());
                self.last = m.clone();
                self.screens += 1;
                if self.acks {
                    self.say(json!({"do": "ack", "n": m["n"]}));
                }
            }
            Some("panes") => self.list = m.clone(),
            Some("back") if m["epoch"] == self.last["epoch"] => self.lines.extend(lines(&m)),
            _ => {}
        }
        Some(m)
    }

    fn until(&mut self, what: &str, mut ok: impl FnMut(&Self, &Value) -> bool) -> Value {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(15) {
            let m = self.take(Duration::from_millis(200)).unwrap_or_default();
            if ok(self, &m) {
                return m;
            }
        }
        panic!("{what}: never came. The screen:\n{}\n{}", self.screen().join("\n"), self.last);
    }

    /// The screen's lines, as the phone has them.
    fn screen(&self) -> Vec<String> {
        let top = self.last["top"].as_u64().unwrap_or(0);
        self.lines.range(top..).map(|(_, l)| l.clone()).collect()
    }

    fn shows(&self, line: &str) -> bool {
        self.screen().iter().any(|l| l == line)
    }
}

#[test]
fn a_pane_is_used_from_a_phone() {
    let w = Window::new(91_001);
    let mut p = w.phone();
    assert_eq!(p.take(Duration::from_secs(5)).unwrap()["is"], "ready");
    let pane = place(91_001);
    let list = p.until("the list", |_, m| m["is"] == "panes");
    assert_eq!((list["panes"][0]["pane"].as_str(), list["panes"][0]["name"].as_str(), list["panes"][0]["runs"].as_bool()), (Some(&pane[..]), w.dir.file_name().and_then(|n| n.to_str()), Some(false)), "{list}");

    // It gets the phone's size, and the program there knows it.
    p.say(json!({"do": "open", "pane": pane, "cols": 40, "rows": 12}));
    p.until("the prompt", |p, _| p.shows("❯"));
    assert_eq!((p.last["cols"].as_u64(), p.last["rows"].as_u64(), p.last["held"].as_bool()), (Some(40), Some(12), Some(true)));
    p.say(json!({"do": "say", "text": "stty size"}));
    p.until("its size", |p, _| p.shows("12 40"));

    // More than a screen goes by: every line has its number, also those that are asked for.
    p.say(json!({"do": "say", "text": "seq 1001 1600"}));
    p.until("the last line", |p, _| p.shows("1600"));
    let at = p.lines.iter().find(|(_, l)| *l == "1600").map(|(n, _)| *n).unwrap();
    assert_eq!(p.lines[&(at - 5)], "1595");
    // (None of an older screen is left among them.)
    assert!(p.lines.range(at - 599..=at).all(|(n, l)| *l == (1600 - (at - n)).to_string()), "{:?}", p.lines);
    p.say(json!({"do": "back", "epoch": p.last["epoch"], "from": at - 599, "to": at - 299}));
    p.until("older lines", |_, m| m["is"] == "back");
    assert!((1001..=1300).all(|i| p.lines[&(at - (1600 - i))] == i.to_string()));
    // (Of a count that is over, nothing comes.)
    p.say(json!({"do": "back", "epoch": 1, "from": at - 599, "to": at - 300}));

    // The keys: text without its Enter, Ctrl+C, the arrow up, a paste.
    p.say(json!({"do": "type", "text": "echo no"}));
    p.until("what is typed", |p, _| p.shows("❯ echo no"));
    p.say(json!({"do": "key", "key": "c", "mods": 4}));
    p.say(json!({"do": "key", "key": "ArrowUp"}));
    p.until("the line before", |p, _| p.screen().last().is_some_and(|l| l == "❯ seq 1001 1600") || p.shows("❯ seq 1001 1600"));
    p.say(json!({"do": "key", "key": "c", "mods": 4}));
    // (What is typed before the shell has dealt with Ctrl+C, the kernel throws away.)
    p.until("an empty prompt", |p, _| p.screen().iter().rfind(|l| !l.is_empty()).is_some_and(|l| l == "❯"));
    p.say(json!({"do": "say", "text": "printf 'a%s\\n' b\nprintf 'c%s\\n' d"}));
    p.until("both lines of a paste", |p, _| p.shows("ab") && p.shows("cd"));

    // Typed at the window: it has its size back, and the phone hears of it. Typed on the phone: that one's again.
    w.pane.fit_for_tests().to_window();
    p.until("the window's size", |p, _| p.last["held"] == false && p.last["cols"] == 90);
    p.say(json!({"do": "say", "text": "stty size"}));
    p.until("the phone's again", |p, _| p.last["held"] == true && p.shows("12 40"));

    // Closed on the phone: the window's again.
    p.say(json!({"do": "close"}));
    assert!((0..200).any(|_| w.pane.fit_for_tests().now() == WIDE || { std::thread::sleep(Duration::from_millis(10)); false }));
    // (The list comes when it changes: this one may have come before.)
    p.until("the list says what ran", |p, _| p.list["panes"][0]["ran"] == "stty size" && p.list["panes"][0]["runs"] == false);

    // What isn't there, and a shell that ends.
    p.say(json!({"do": "open", "pane": place(5), "cols": 40, "rows": 12}));
    p.until("no such pane", |_, m| m["is"] == "gone");
    p.say(json!({"do": "open", "pane": pane, "cols": 40, "rows": 12}));
    p.until("the prompt again", |p, _| p.shows("❯"));
    p.say(json!({"do": "key", "key": "d", "mods": 4}));
    p.until("it ended", |_, m| m["is"] == "gone" && m["pane"] == pane);
    p.until("an empty list", |_, m| m["is"] == "panes" && m["panes"] == json!([]));
}

#[test]
fn a_slow_phone_gets_the_newest_screen_and_no_queue() {
    let w = Window::new(91_002);
    let mut p = w.phone();
    p.acks = false;
    p.say(json!({"do": "open", "pane": place(91_002), "cols": 40, "rows": 12}));
    p.until("a screen", |p, _| p.screens > 0);
    p.say(json!({"do": "say", "text": "for i in $(seq 1 60); do echo line $i; sleep 0.02; done"}));
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(2500) {
        p.take(Duration::from_millis(100));
    }
    assert!(p.screens as u64 <= IN_FLIGHT, "{} screens nobody took", p.screens);
    // Now it reads: the next screen has the end, and what went by meanwhile.
    p.acks = true;
    p.say(json!({"do": "ack", "n": p.last["n"]}));
    p.until("the end", |p, _| p.shows("line 60"));
    let all: Vec<&String> = p.lines.values().filter(|l| l.starts_with("line ")).collect();
    assert_eq!(all.len(), 60, "{all:?}");
}

#[test]
fn a_full_screen_program_has_a_count_of_its_own() {
    let w = Window::new(91_003);
    let mut p = w.phone();
    p.say(json!({"do": "open", "pane": place(91_003), "cols": 40, "rows": 12}));
    p.until("the prompt", |p, _| p.shows("❯"));
    let epoch = p.last["epoch"].clone();
    p.say(json!({"do": "say", "text": "printf '\\033[?1049h\\033[Hfull'; read -r x; printf '\\033[?1049l'"}));
    p.until("the program", |p, _| p.shows("full"));
    assert!(p.last["alt"] == true && p.last["wheel"] == true && p.last["epoch"] != epoch, "{}", p.last);
    assert_eq!(p.last["first"], p.last["top"], "nothing to scroll to");
    p.say(json!({"do": "key", "key": "Enter"}));
    p.until("the shell", |p, _| p.last["alt"] == false && p.screen().iter().any(|l| l.starts_with("❯ printf")));
}

fn term(cols: usize, rows: usize, bytes: &str) -> Term<alacritty_terminal::event::VoidListener> {
    let mut t = Term::new(Default::default(), &GridSize { cols, rows }, alacritty_terminal::event::VoidListener);
    let mut p: alacritty_terminal::vte::ansi::Processor = Default::default();
    bytes.bytes().for_each(|b| p.advance(&mut t, b));
    t
}

#[test]
fn lines_say_how_they_look() {
    let t = term(20, 6, "a\x1b[1;31mb\x1b[0m\x1b[38;5;208;44mc\x1b[0m \x1b[38;2;1;2;3md\x1b[0m   \r\n日本👩‍💻é\r\nxxxxxxxxxxxxxxxxxxxxyy\r\n");
    assert_eq!(styled(&t, 0, 0), json!([0, 0, ["a"], ["b", 1, -1, 1], ["c", 208, 4, 0], [" "], ["d", (1 << 24) | 0x010203, -1, 0]]));
    assert_eq!(styled(&t, 1, 0), json!([1, 0, ["日", -1, -1, 0, 2], ["本", -1, -1, 0, 2], ["👩‍💻", -1, -1, 0, 2], ["é"]]));
    assert_eq!((styled(&t, 2, 0), styled(&t, 3, 0)), (json!([2, 1, ["x".repeat(20)]]), json!([3, 0, ["yy"]])));
    // A bar of colour is no blank, a colour the program changed is told as it is, and what is hidden stays so.
    let t = term(20, 2, "\x1b[42m  \x1b[0m\r\n\x1b]4;1;rgb:0a/0b/0c\x07\x1b[31mr\x1b[8msecret");
    assert_eq!(styled(&t, 0, 0), json!([0, 0, ["  ", -1, 2, 0]]));
    assert_eq!(styled(&t, 1, 0), json!([1, 0, ["r      ", (1 << 24) | 0x0a0b0c, -1, 0]]));
    // Lines that went up have the numbers before the screen's, also once the history is full.
    let mut t = term(10, 2, "");
    t.set_options(alacritty_terminal::term::Config { scrolling_history: 5, ..Default::default() });
    let mut p: alacritty_terminal::vte::ansi::Processor = Default::default();
    (0..50).flat_map(|i| format!("{i}\r\n").into_bytes()).for_each(|b| p.advance(&mut t, b));
    let top = t.grid().scrolled();
    assert_eq!((top, t.grid().history_size()), (49, 5));
    assert_eq!((styled(&t, top - 5, top), styled(&t, top, top)), (json!([44, 0, ["44"]]), json!([49, 0, ["49"]])));
}

#[test]
fn keys_and_the_wheel() {
    let none = TermMode::empty();
    let key = |k: &str, m: u8| key_bytes(k, m, none).map(|b| String::from_utf8(b).unwrap());
    assert_eq!([key("Enter", 0), key("Escape", 0), key("Tab", 1), key("Backspace", 0)], ["\r", "\x1b", "\x1b[Z", "\x7f"].map(|s| Some(s.to_string())));
    assert_eq!([key("ArrowUp", 0), key("ArrowLeft", 4), key("PageUp", 0), key("F5", 0)], ["\x1b[A", "\x1b[1;5D", "\x1b[5~", "\x1b[15~"].map(|s| Some(s.to_string())));
    assert_eq!(key_bytes("ArrowUp", 0, TermMode::APP_CURSOR), Some(b"\x1bOA".to_vec()));
    assert_eq!([key("c", 4), key("C", 4), key("[", 4), key("x", 2), key("|", 0), key("ñ", 0), key("b", 6)], ["\x03", "\x03", "\x1b", "\x1bx", "|", "ñ", "\x1b\x02"].map(|s| Some(s.to_string())));
    assert_eq!([key("Nonsense", 0), key("ñ", 4), key("\x1b", 0)], [None, None, None]);
    // A paste can't end itself, and typed text can't hold keys.
    assert_eq!(typed("ls\r\ncd\n\x1b[A\x03"), b"ls\rcd\r[A".to_vec());
    assert_eq!(wheel(2, (3, 4), TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE), b"\x1b[<64;4;5M\x1b[<64;4;5M".to_vec());
    assert_eq!(wheel(-1, (0, 0), TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL), b"\x1b[B".to_vec());
    assert_eq!(wheel(3, (0, 0), none), Vec::<u8>::new(), "the phone scrolls by itself");
    assert_eq!(size_of(&json!({"cols": 1, "rows": 9999})), GridSize { cols: 20, rows: 200 });
    assert_eq!((pane_of(&json!(place(7))), pane_of(&json!("1:7")), pane_of(&json!(7))), (Some(7), None, None));
}
