//! For tests: a mail server that plays back recorded answers.

use crate::Server;

/// A scripted server: answers each command with the recorded lines, `{tag}` standing for the command's tag. An
/// expected line starting with "=" is a whole line sent without a tag (as after a "+" go-ahead).
pub(crate) async fn scripted(script: Vec<(&'static str, Vec<&'static str>)>) -> u16 {
    scripted_from("* OK [CAPABILITY IMAP4rev1] ready", script).await
}

/// [`scripted`], with this greeting. Ends the connection after the script, so a command it didn't expect fails.
pub(crate) async fn scripted_from(greeting: &'static str, script: Vec<(&'static str, Vec<&'static str>)>) -> u16 {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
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
    });
    port
}

pub(crate) fn server(port: u16) -> Server {
    Server { host: "127.0.0.1".into(), port, security: crate::Security::None, username: "u".into(), password: "p".into() }
}
