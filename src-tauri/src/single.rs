//! One copy of the app at a time, on macOS. The running copy listens on a socket in the app's data folder, which only
//! this user can use; a second start hands over what it was started with there and ends. It ends only when the answer is
//! Brevduva's own: with no socket, one nobody listens on, or a program that says something else (or nothing), the app
//! starts. (Linux asks the user's own D-Bus session and Windows a window of the user's: tauri-plugin-single-instance.)

use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use tauri::plugin::{Builder, TauriPlugin};
use tauri::{AppHandle, RunEvent, Wry};

/// The socket's name in the data folder (short: a socket's whole path may be 103 bytes at most).
const SOCKET: &str = "app.sock";
/// What a second start says first, and what the running copy answers.
const HELLO: &[u8] = b"brevduva start 1\n";
const ANSWER: &[u8] = b"brevduva running 1\n";
/// Ends what a second start says (JSON has no line break of its own). The end of the stream isn't relied on: now and
/// then macOS doesn't wake a reader for it, and both sides waited until they gave up.
const END: u8 = b'\n';
/// How long either side waits for the other.
const WAIT: Duration = Duration::from_secs(3);
/// The most a second start hands over (a mailto: link with a long text fits many times over).
const MOST: usize = 4 * 1024 * 1024;

/// `started` gets what each later start was started with (its arguments, the program's name first).
pub fn plugin(started: impl Fn(&AppHandle, Vec<String>) + Send + 'static) -> TauriPlugin<Wry> {
    Builder::new("single")
        .setup(move |app, _| {
            let socket = socket_in(&crate::data_dir(app));
            let args: Vec<String> = std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect();
            if hand_over(&socket, &args, WAIT) {
                std::process::exit(0);
            }
            let app = app.clone();
            if let Err(e) = listen(&socket, move |args| started(&app, args)) {
                crate::log(&format!("a second start will not find this copy: {e}"));
            }
            Ok(())
        })
        // before an update restarts the app too: the new version finds no socket and starts
        .on_event(|app, event| {
            if let RunEvent::Exit = event {
                let _ = std::fs::remove_file(socket_in(&crate::data_dir(app)));
            }
        })
        .build()
}

fn socket_in(data: &Path) -> PathBuf {
    data.join(SOCKET)
}

/// Hands `args` to the running copy. True only when Brevduva answered that it has them.
fn hand_over(socket: &Path, args: &[String], wait: Duration) -> bool {
    let ask = || -> io::Result<bool> {
        let mut s = UnixStream::connect(socket)?;
        s.set_write_timeout(Some(wait))?;
        s.set_read_timeout(Some(wait))?;
        s.write_all(HELLO)?;
        let mut args = serde_json::to_vec(args)?;
        args.push(END);
        s.write_all(&args)?;
        // for a running copy of 1.8.2 or earlier, which reads until here (one that has answered may be gone already)
        let _ = s.shutdown(std::net::Shutdown::Write);
        let mut answer = [0; ANSWER.len()];
        s.read_exact(&mut answer)?;
        Ok(answer == *ANSWER)
    };
    ask().unwrap_or(false)
}

/// Takes the socket's place and passes on what later starts hand over, on a thread of its own.
fn listen(socket: &Path, started: impl Fn(Vec<String>) + Send + 'static) -> io::Result<()> {
    let folder = socket.parent().ok_or(io::ErrorKind::InvalidInput)?;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(folder)?;
    // nobody else can put a socket of their own in the folder
    if std::fs::metadata(folder)?.permissions().mode() & 0o022 != 0 {
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
    }
    // left by a copy that crashed, or held by something that did not answer
    match std::fs::remove_file(socket) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let listener = UnixListener::bind(socket)?;
    std::thread::Builder::new().name("single".into()).spawn(move || loop {
        match listener.accept() {
            Ok((s, _)) => {
                if let Ok(args) = take(s, WAIT) {
                    started(args);
                }
            }
            // (out of file handles, say: not a busy loop)
            Err(_) => std::thread::sleep(Duration::from_secs(1)),
        }
    })?;
    Ok(())
}

/// What a second start hands over, answered once it is read whole: up to its END, or the end of the stream (1.8.2 and
/// earlier). Something that doesn't begin as Brevduva does is not waited for.
fn take(mut s: UnixStream, wait: Duration) -> io::Result<Vec<String>> {
    s.set_read_timeout(Some(wait))?;
    s.set_write_timeout(Some(wait))?;
    let mut said = Vec::new();
    let mut part = [0; 8192];
    while said.len() <= HELLO.len() || said.last() != Some(&END) {
        let n = match s.read(&mut part) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            n => n?,
        };
        if n == 0 {
            break;
        }
        said.extend_from_slice(&part[..n]);
        let start = said.len().min(HELLO.len());
        if said[..start] != HELLO[..start] || said.len() > MOST {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    let args = said.strip_prefix(HELLO).ok_or(io::ErrorKind::InvalidData)?;
    let args = serde_json::from_slice(args)?;
    s.write_all(ANSWER)?;
    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    const SHORT: Duration = Duration::from_millis(200);

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// A folder with a short path, as a socket's path must be.
    fn folder() -> tempfile::TempDir {
        tempfile::Builder::new().prefix("bs").tempdir().unwrap()
    }

    #[test]
    fn a_second_start_hands_over_its_links_and_ends() {
        let d = folder();
        let socket = socket_in(&d.path().join("data"));
        let (tx, rx) = mpsc::channel();
        listen(&socket, move |a| tx.send(a).unwrap()).unwrap();
        for list in
            [args(&["brevduva"]), args(&["brevduva", "mailto:eva@x.test?subject=Hej%20d%C3%A4r", "/tmp/å b\n.eml"])]
        {
            assert!(hand_over(&socket, &list, WAIT));
            assert_eq!(rx.recv_timeout(WAIT).unwrap(), list);
        }
    }

    #[test]
    fn with_no_running_copy_the_app_starts_and_takes_the_place() {
        let d = folder();
        let socket = socket_in(d.path());
        assert!(!hand_over(&socket, &args(&["brevduva"]), SHORT));
        // a copy that crashed left its socket behind
        drop(UnixListener::bind(&socket).unwrap());
        assert!(socket.exists());
        assert!(!hand_over(&socket, &args(&["brevduva"]), SHORT));
        listen(&socket, |_| {}).unwrap();
        assert!(hand_over(&socket, &args(&["brevduva"]), WAIT));
    }

    #[test]
    fn a_program_that_does_not_answer_as_brevduva_does_not_stop_the_start() {
        for says in [&b""[..], b"hello\n", b"brevduva nothing at all, but long\n"] {
            let d = folder();
            let socket = socket_in(d.path());
            let other = UnixListener::bind(&socket).unwrap();
            let t = std::thread::spawn(move || {
                let (mut s, _) = other.accept().unwrap();
                let _ = s.write_all(says);
                // (kept open: a program that says nothing is waited for only a while)
                std::thread::sleep(SHORT * 2);
                other
            });
            assert!(!hand_over(&socket, &args(&["brevduva"]), SHORT));
            // and the app takes the place, so later starts find it
            let (tx, rx) = mpsc::channel();
            listen(&socket, move |a| tx.send(a).unwrap()).unwrap();
            assert!(hand_over(&socket, &args(&["brevduva", "x"]), WAIT));
            assert_eq!(rx.recv_timeout(WAIT).unwrap(), args(&["brevduva", "x"]));
            t.join().unwrap();
        }
    }

    /// What a start says, in these parts, and whether it is answered. `ends`: it closes its side after.
    fn answered(socket: &Path, parts: &[&[u8]], ends: bool) -> bool {
        let mut s = UnixStream::connect(socket).unwrap();
        s.set_read_timeout(Some(WAIT)).unwrap();
        for p in parts {
            s.write_all(p).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
        if ends {
            s.shutdown(std::net::Shutdown::Write).unwrap();
        }
        let mut answer = [0; ANSWER.len()];
        s.read_exact(&mut answer).is_ok() && answer == *ANSWER
    }

    /// The end of the stream may never be noticed (macOS loses it now and then), so the answer can't wait for it.
    #[test]
    fn a_start_is_answered_before_its_stream_ends() {
        let d = folder();
        let socket = socket_in(d.path());
        let (tx, rx) = mpsc::channel();
        listen(&socket, move |a| tx.send(a).unwrap()).unwrap();
        // in pieces that split the greeting, and with one that ends just after it
        for parts in [
            &[HELLO, b"[\"brevduva\",", b"\"a\\nb\"]\n"][..],
            &[&HELLO[..4], &HELLO[4..], b"[\"brevduva\",\"a\\nb\"]\n"],
        ] {
            assert!(answered(&socket, parts, false));
            assert_eq!(rx.recv_timeout(WAIT).unwrap(), args(&["brevduva", "a\nb"]));
        }
        // longer than one read
        let long = args(&["brevduva", &"x".repeat(100_000)]);
        assert!(hand_over(&socket, &long, WAIT));
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), long);
    }

    /// 1.8.2 and earlier have no END: such a start ends its stream, and such a running copy reads until that.
    #[test]
    fn an_earlier_version_is_understood_and_understands() {
        let d = folder();
        let socket = socket_in(d.path());
        // An earlier start. (Tried again: the lost end of the stream can happen here, as it did in those versions.)
        listen(&socket, |_| {}).unwrap();
        assert!((0..3).any(|_| answered(&socket, &[HELLO, b"[\"brevduva\"]"], true)));
        // an earlier running copy: what it reads, to the end, is the greeting and JSON
        let earlier = socket_in(&d.path().join("e"));
        std::fs::create_dir(earlier.parent().unwrap()).unwrap();
        let l = UnixListener::bind(&earlier).unwrap();
        let t = std::thread::spawn(move || {
            for s in l.incoming().take(3) {
                let mut s = s.unwrap();
                s.set_read_timeout(Some(WAIT)).unwrap();
                let mut said = Vec::new();
                if s.read_to_end(&mut said).is_ok() {
                    let _ = s.write_all(ANSWER);
                    return serde_json::from_slice::<Vec<String>>(said.strip_prefix(HELLO).unwrap()).unwrap();
                }
            }
            Vec::new()
        });
        assert!((0..3).any(|_| hand_over(&earlier, &args(&["brevduva", "x"]), WAIT)));
        assert_eq!(t.join().unwrap(), args(&["brevduva", "x"]));
    }

    #[test]
    fn what_is_not_from_brevduva_is_not_passed_on() {
        let d = folder();
        let socket = socket_in(d.path());
        let (tx, rx) = mpsc::channel();
        listen(&socket, move |a| tx.send(a).unwrap()).unwrap();
        let mut s = UnixStream::connect(&socket).unwrap();
        s.set_read_timeout(Some(WAIT)).unwrap();
        // (left open: it is turned away for what it says, not once it ends)
        s.write_all(b"/\0\0brevduva\0mailto:x@x.test").unwrap();
        let mut answer = Vec::new();
        let _ = s.read_to_end(&mut answer);
        assert!(answer.is_empty());
        // the next real one still gets through, alone
        assert!(hand_over(&socket, &args(&["brevduva"]), WAIT));
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), args(&["brevduva"]));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn only_this_user_can_write_to_the_sockets_folder() {
        let d = folder();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let made = d.path().join("new");
        listen(&socket_in(&made), |_| {}).unwrap();
        assert_eq!(mode(&made), 0o700);
        let open = d.path().join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
        listen(&socket_in(&open), |_| {}).unwrap();
        assert_eq!(mode(&open), 0o700);
    }
}
