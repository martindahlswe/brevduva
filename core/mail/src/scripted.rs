//! For tests: a mail server that plays back recorded answers. Here and in other crates' tests (the `test-support`
//! feature), never in the app.

use crate::Server;

/// A scripted server: answers each command with the recorded lines, `{tag}` standing for the command's tag. An
/// expected line starting with "=" is a whole line sent without a tag (as after a "+" go-ahead).
pub async fn scripted(script: Vec<(&'static str, Vec<&'static str>)>) -> u16 {
    scripted_from("* OK [CAPABILITY IMAP4rev1] ready", script).await
}

/// [`scripted`], with this greeting. Ends the connection after the script, so a command it didn't expect fails.
pub async fn scripted_from(greeting: &'static str, script: Vec<(&'static str, Vec<&'static str>)>) -> u16 {
    scripted_each(greeting, vec![script]).await
}

/// [`scripted_from`] for a client that connects more than once: each connection, in turn, plays its own script.
pub async fn scripted_each(greeting: &'static str, scripts: Vec<Vec<(&'static str, Vec<&'static str>)>>) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        for script in scripts {
            let (tcp, _) = listener.accept().await.unwrap();
            tokio::spawn(play(tcp, greeting, script));
        }
    });
    port
}

async fn play(tcp: tokio::net::TcpStream, greeting: &'static str, script: Vec<(&'static str, Vec<&'static str>)>) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let mut io = BufReader::new(tcp);
    io.get_mut().write_all(format!("{greeting}\r\n").as_bytes()).await.unwrap();
    let mut tag = String::new();
    for (expect, answer) in script {
        let mut line = String::new();
        io.read_line(&mut line).await.unwrap();
        let line = line.trim_end();
        if let Some(raw) = expect.strip_prefix('=') {
            // a line sent after a go-ahead (DONE, an AUTHENTICATE answer): no tag
            assert_eq!(line, raw);
        } else if expect != "DONE" {
            let (t, rest) = line.split_once(' ').unwrap();
            tag = t.to_string();
            assert!(rest.starts_with(expect), "expected {expect}, got {rest}");
        } else {
            assert_eq!(line, "DONE");
        }
        for a in answer {
            io.get_mut().write_all(format!("{}\r\n", a.replace("{tag}", &tag)).as_bytes()).await.unwrap();
        }
    }
}

/// The server to connect to a test server on `port` with: no encryption (127.0.0.1 may be given a password plainly).
pub fn server(port: u16) -> Server {
    Server {
        host: "127.0.0.1".into(),
        port,
        security: crate::Security::None,
        username: "u".into(),
        password: "p".into(),
    }
}
