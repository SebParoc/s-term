//! How a pane's shell is started, so that it marks its prompts, commands and results (OSC 133, `crate::commands`)
//! whatever the user's startup files do or don't have. Nothing is installed in them, so nothing there goes stale: the
//! scripts are built in, written to a folder of S-term's own, and given to the shell to read after the user's files.
//!
//! - bash: `--rcfile` with a file that reads `~/.bashrc` and then the script. A login bash takes no `--rcfile`: it
//!   starts in POSIX mode, where it reads `$ENV` instead of its files, and that file leaves the mode and reads them.
//! - zsh: `ZDOTDIR` points at a `.zshenv` that puts `ZDOTDIR` back, reads the user's, and has the script read at the
//!   first prompt.
//! - fish: `--init-command`, which it runs after its config.
//!
//! A shell started inside the pane's gets none of this, and reads what it always does. The script sits well with one
//! installed in `~/.bashrc.d` or sourced from the rc files, of any version (`scripts/s-term-prompt.*` say how).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// A program and what it is started with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Start {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Bash { login: bool },
    Zsh,
    Fish,
}

/// Why a shell is started as it is written, without S-term's marks.
#[derive(Clone, Debug, PartialEq)]
enum Bare {
    /// Not a shell S-term knows: its name.
    Unknown(String),
    /// One it knows, with options of its own about what it reads or runs.
    Options(&'static str),
}

/// The words of the shell setting, or the user's login shell when it is empty.
fn words(setting: &str, login_shell: Option<String>) -> Vec<String> {
    let words: Vec<String> = setting.split_whitespace().map(String::from).collect();
    if words.is_empty() { login_shell.into_iter().filter(|s| !s.is_empty()).collect() } else { words }
}

fn kind(words: &[String]) -> Result<Kind, Bare> {
    let program = words.first().map(String::as_str).unwrap_or_default();
    let name = program.rsplit('/').next().unwrap_or_default();
    let args = &words[words.len().min(1)..];
    let login = args.iter().any(|a| matches!(a.as_str(), "-l" | "--login" | "-il" | "-li"));
    let (kind, name) = match name {
        "bash" => (Kind::Bash { login }, "bash"),
        "zsh" => (Kind::Zsh, "zsh"),
        "fish" => (Kind::Fish, "fish"),
        n => return Err(Bare::Unknown(n.to_string())),
    };
    // Any other option may say what to read instead (--rcfile, --norc, -f) or what to run (-c, a script).
    if args.iter().all(|a| matches!(a.as_str(), "-i" | "-l" | "--login" | "-il" | "-li")) { Ok(kind) } else { Err(Bare::Options(name)) }
}

/// The start of a shell of that kind, with the files of `files` in `dir`. `env` looks a variable up where S-term runs.
fn with_marks(words: &[String], kind: Kind, dir: &Path, env: &dyn Fn(&str) -> Option<String>) -> Start {
    let at = |name: &str| dir.join(name).to_string_lossy().into_owned();
    // What takes a variable's place hands the shell the one that was there, if any, to put back.
    let swap = |name: &str, new: String| std::iter::once((name.to_string(), new)).chain(env(name).map(|old| (format!("S_TERM_{name}"), old))).collect::<Vec<_>>();
    // (bash wants its long options first.)
    let (first, env): (Vec<String>, _) = match kind {
        Kind::Bash { login: false } => (vec!["--rcfile".into(), at("bashrc")], vec![]),
        Kind::Bash { login: true } => (vec!["--posix".into()], swap("ENV", at("bash-login"))),
        Kind::Zsh => (vec![], swap("ZDOTDIR", at("zsh"))),
        Kind::Fish => (vec!["--init-command".into(), format!("source '{}'", at("s-term-prompt.fish").replace('\\', "\\\\").replace('\'', "\\'"))], vec![]),
    };
    // (Sorted, "--login" too: after a single-letter option bash takes no long one.)
    let mut own: Vec<String> = words[1..].to_vec();
    own.sort_by_key(|a| !a.starts_with("--"));
    Start { program: words[0].clone(), args: first.into_iter().chain(own).collect(), env }
}

/// The files the shells read, by their path in the folder.
fn files() -> [(&'static str, String); 5] {
    const BASH: &str = include_str!("../scripts/s-term-prompt.sh");
    [
        ("bashrc", [include_str!("../scripts/shell/bashrc"), BASH].concat()),
        ("bash-login", [include_str!("../scripts/shell/bash-login"), BASH].concat()),
        ("zsh/.zshenv", include_str!("../scripts/shell/zshenv").to_string()),
        ("zsh/s-term-prompt.zsh", include_str!("../scripts/s-term-prompt.zsh").to_string()),
        ("s-term-prompt.fish", include_str!("../scripts/s-term-prompt.fish").to_string()),
    ]
}

/// Puts them in `dir` where they aren't there yet as they should be, each in one go: another window may be doing the
/// same, and a shell reading them.
fn write_files(dir: &Path) -> std::io::Result<()> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    for (name, text) in files() {
        let path = dir.join(name);
        if std::fs::read(&path).is_ok_and(|there| there == text.as_bytes()) {
            continue;
        }
        let folder = path.parent().unwrap_or(dir);
        std::fs::create_dir_all(folder)?;
        let tmp = folder.join(format!(".new-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::write(&tmp, &text)?;
        std::fs::rename(&tmp, &path)?;
    }
    Ok(())
}

/// The folder with the files in it: under the session's runtime folder, or in the cache when that can't be written. It
/// is named by what they say, so S-terms of different versions each have their own.
fn folder() -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    files().hash(&mut h);
    let name = format!("s-term/shell/{:016x}", h.finish());
    let bases = [var("XDG_RUNTIME_DIR"), var("XDG_CACHE_HOME").or_else(|| Some(var("HOME")?.join(".cache")))];
    bases.into_iter().flatten().map(|b| b.join(&name)).find(|dir| write_files(dir).is_ok())
}

/// What a new pane starts for the shell setting; None when it is empty and nothing says what the user's shell is.
pub fn start(setting: &str) -> Option<Start> {
    let words = words(setting, std::env::var("SHELL").ok());
    let program = words.first()?.clone();
    let marked = kind(&words).ok().and_then(|k| Some(with_marks(&words, k, &folder()?, &|name| std::env::var(name).ok())));
    Some(marked.unwrap_or_else(|| Start { program, args: words[1..].to_vec(), env: vec![] }))
}

/// Why the setting's shell doesn't get S-term's prompt and marks, in words for Settings; None when it does.
pub fn without_marks(setting: &str) -> Option<String> {
    Some(match kind(&words(setting, std::env::var("SHELL").ok())).err()? {
        Bare::Unknown(name) if name.is_empty() => "S-term can't tell which shell you use: set it in Terminal → Shell command.".to_string(),
        Bare::Unknown(name) => format!("S-term adds its prompt and marks to bash, zsh and fish. {name} shows only the marks it makes by itself."),
        Bare::Options(name) => format!("Your shell command gives {name} options of its own, so S-term starts it as written, without its prompt and marks."),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(setting: &str) -> Vec<String> {
        words(setting, Some("/bin/bash".into()))
    }

    /// The command line and what is set for it, with nothing (or `old`) in the environment.
    fn made(setting: &str, old: Option<&str>) -> (String, Vec<(String, String)>) {
        let words = said(setting);
        let s = with_marks(&words, kind(&words).unwrap(), Path::new("/run/s"), &|_| old.map(String::from));
        (std::iter::once(s.program).chain(s.args).collect::<Vec<_>>().join(" "), s.env)
    }

    #[test]
    fn each_shell_is_given_the_marks_its_own_way() {
        let set = |k: &str, v: &str| (k.to_string(), v.to_string());
        assert_eq!(made("", None), ("/bin/bash --rcfile /run/s/bashrc".into(), vec![]), "the user's shell when the setting is empty");
        assert_eq!(made("bash -i", None), ("bash --rcfile /run/s/bashrc -i".into(), vec![]));
        assert_eq!(made("/usr/bin/bash -i --login", None), ("/usr/bin/bash --posix --login -i".into(), vec![set("ENV", "/run/s/bash-login")]));
        assert_eq!(made("bash -l", Some("/x")), ("bash --posix -l".into(), vec![set("ENV", "/run/s/bash-login"), set("S_TERM_ENV", "/x")]));
        assert_eq!(made("zsh -l", None), ("zsh -l".into(), vec![set("ZDOTDIR", "/run/s/zsh")]));
        assert_eq!(made("zsh", Some("/z")), ("zsh".into(), vec![set("ZDOTDIR", "/run/s/zsh"), set("S_TERM_ZDOTDIR", "/z")]));
        assert_eq!(made("fish", None), ("fish --init-command source '/run/s/s-term-prompt.fish'".into(), vec![]));
        let odd = with_marks(&said("fish"), Kind::Fish, Path::new("/it's"), &|_| None);
        assert_eq!(odd.args[1], "source '/it\\'s/s-term-prompt.fish'");
    }

    #[test]
    fn a_shell_with_options_of_its_own_is_left_alone() {
        for s in ["bash --norc", "bash --rcfile /x -i", "bash -c top", "zsh -f", "fish --no-config", "bash script.sh"] {
            assert!(matches!(kind(&said(s)), Err(Bare::Options(_))), "{s}");
        }
        for s in ["nu", "/bin/sh", "tmux new", "ssh host bash"] {
            assert!(matches!(kind(&said(s)), Err(Bare::Unknown(_))), "{s}");
        }
        assert_eq!(kind(&words("", None)), Err(Bare::Unknown(String::new())));
        assert_eq!(start("nu --login"), Some(Start { program: "nu".into(), args: vec!["--login".into()], env: vec![] }));
        assert_eq!(without_marks("/usr/bin/bash -l"), None);
        assert!(without_marks("/usr/bin/nu").unwrap().contains(" nu shows"));
        assert!(without_marks("zsh -f").unwrap().contains("gives zsh options"));
    }

    #[test]
    fn the_files_are_written_whole_and_put_right() {
        let dir = std::env::temp_dir().join(format!("s-term-shell-files-{}", std::process::id()));
        write_files(&dir).unwrap();
        std::fs::write(dir.join("bashrc"), "half").unwrap();
        write_files(&dir).unwrap();
        for (name, text) in files() {
            assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), text, "{name}");
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 4, "and nothing else is left there");
        // The user's own file comes first, then the marks.
        let rc = files()[0].1.clone();
        assert!(rc.find(". ~/.bashrc").unwrap() < rc.find("133;D").unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A real bash, started this way in a real PTY with a home of its own that has the first prompt script S-term
    /// installed, which marks nothing: one prompt, and each mark once.
    #[test]
    fn a_bash_with_an_old_script_marks_its_commands() {
        use std::io::{Read, Write};
        let home = std::env::temp_dir().join(format!("s-term-shell-home-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let old = "__s_term_prompt() { local s=$?; PS1='\\[\\e[1;35m\\]❯\\[\\e[0m\\] '; return $s; }\nPROMPT_COMMAND=\"__s_term_prompt${PROMPT_COMMAND:+;$PROMPT_COMMAND}\"\n";
        std::fs::write(home.join(".bashrc"), format!("HISTFILE=\nMINE=yes\n{old}")).unwrap();
        write_files(&home.join("files")).unwrap();
        let words = said("bash");
        let s = with_marks(&words, kind(&words).unwrap(), &home.join("files"), &|_| None);
        let mut opts = alacritty_terminal::tty::Options { shell: Some(alacritty_terminal::tty::Shell::new(s.program, s.args)), working_directory: Some(home.clone()), ..Default::default() };
        opts.env.extend(s.env);
        let at = home.to_string_lossy().into_owned();
        for (k, v) in [("HOME", at.as_str()), ("TERM", "xterm-256color"), ("TERM_PROGRAM", "s-term"), ("S_TERM_EXIT_FILE", "")] {
            opts.env.insert(k.into(), v.into());
        }
        let size = alacritty_terminal::event::WindowSize { num_lines: 24, num_cols: 80, cell_width: 8, cell_height: 16 };
        let pty = alacritty_terminal::tty::new(&opts, size, 0).unwrap();
        let mut file = pty.file().try_clone().unwrap();
        // Reads until the last of `what`, and gives what came.
        let mut until = |what: &str| {
            let (mut got, mut buf) = (Vec::new(), [0; 4096]);
            let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !String::from_utf8_lossy(&got).contains(what) {
                assert!(std::time::Instant::now() < end, "no {what:?} in {:?}", String::from_utf8_lossy(&got));
                match file.read(&mut buf) {
                    Ok(n) => got.extend_from_slice(&buf[..n]),
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(10)),
                }
            }
            String::from_utf8_lossy(&got).into_owned()
        };
        let mut hand = pty.file().try_clone().unwrap();
        until("133;B");
        let pid = pty.child().id();
        for (line, code) in [("cat nothere", 1), ("echo $MINE", 0), ("echo end", 0)] {
            hand.write_all(format!("{line}\r").as_bytes()).unwrap();
            let got = until(&format!("133;D;{code};s={pid}\x07"));
            assert_eq!(got.matches(&format!("\x1b]133;C;s={pid}\x07")).count(), 1, "{got:?}");
            if line.contains("MINE") {
                assert!(got.contains("yes"), "~/.bashrc was read: {got:?}");
            }
        }
        drop(pty);
        let _ = std::fs::remove_dir_all(&home);
    }
}
