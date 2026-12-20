//! The bytes between Brevduva and the mail server: a TCP connection, TLS on it, and deflate on that when the server
//! takes COMPRESS=DEFLATE (RFC 4978), plus the loop that hands them to and from imap-next's client.
//!
//! imap-next's own stream knows TCP and TLS only, with no place for compression in between, so [`Wire`] does its job
//! here over a [`Conn`]: the same steps (write what the client has to send, read what the server sent) on any of the
//! three.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};
use imap_next::{Interrupt, Io, State};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::TlsStream;

/// Bytes read from the network at a time.
const CHUNK: usize = 16 * 1024;

/// Compressed bytes that may wait to be sent before a write waits for them to go: 256 KB.
const MAX_WAITING: usize = 256 * 1024;

/// Raw deflate both ways (RFC 4978 §3: RFC 1951, no zlib header). Every write is compressed and flushed at once with a
/// sync flush, so the server can read each command (or each part of one, before a literal's go-ahead) as soon as it is
/// written: nothing ever waits in the compressor while the app waits for an answer. A sync flush keeps the window,
/// so later commands still compress against earlier ones.
pub struct Deflate<S> {
    inner: S,
    compress: Compress,
    decompress: Decompress,
    /// Compressed, not sent yet: from `sent` on.
    out: Vec<u8>,
    sent: usize,
    /// Sent but not flushed through the layers below (TLS) yet.
    unflushed: bool,
    /// Read from the server, not inflated yet: from `used` on.
    input: Vec<u8>,
    used: usize,
    /// The last inflate filled all the room it had: it may have more to give even without new input.
    more: bool,
    /// The server ended its deflate stream: nothing more comes.
    ended: bool,
}

impl<S> Deflate<S> {
    /// Over `inner`; `already` is what was read from the server past its OK to COMPRESS (compressed already).
    pub fn new(inner: S, already: &[u8]) -> Deflate<S> {
        Deflate {
            inner,
            compress: Compress::new(Compression::default(), false),
            decompress: Decompress::new(false),
            out: Vec::new(),
            sent: 0,
            unflushed: false,
            input: already.to_vec(),
            used: 0,
            more: false,
            ended: false,
        }
    }

    /// Bytes the app has written and read, and bytes that went over the network for them (both ways together).
    pub fn totals(&self) -> (u64, u64) {
        (self.compress.total_in() + self.decompress.total_out(), self.compress.total_out() + self.decompress.total_in())
    }
}

fn corrupt(e: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("compressed data from the mail server couldn't be read: {e}"))
}

/// All of `data` deflated onto `out`, then a sync flush.
fn deflate(c: &mut Compress, mut data: &[u8], out: &mut Vec<u8>) -> io::Result<()> {
    loop {
        out.reserve(data.len() / 2 + 64);
        let before = c.total_in();
        c.compress_vec(data, out, FlushCompress::Sync).map_err(corrupt)?;
        data = &data[(c.total_in() - before) as usize..];
        // done when all input is taken and the flush had room to finish
        if data.is_empty() && out.len() < out.capacity() {
            return Ok(());
        }
    }
}

impl<S: AsyncWrite + Unpin> Deflate<S> {
    /// Sends what is waiting; Ready once all of it is handed to the layer below.
    fn poll_send(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        while self.sent < self.out.len() {
            let n = ready!(Pin::new(&mut self.inner).poll_write(cx, &self.out[self.sent..]))?;
            if n == 0 {
                return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
            }
            self.sent += n;
            self.unflushed = true;
        }
        self.out.clear();
        self.sent = 0;
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Deflate<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        let me = &mut *self;
        if data.is_empty() {
            return Poll::Ready(Ok(0));
        }
        if me.out.len() - me.sent > MAX_WAITING {
            ready!(me.poll_send(cx))?;
        }
        deflate(&mut me.compress, data, &mut me.out)?;
        // on its way at once where the network takes it; the rest goes on the next write or flush
        if let Poll::Ready(Err(e)) = me.poll_send(cx) {
            return Poll::Ready(Err(e));
        }
        Poll::Ready(Ok(data.len()))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let me = &mut *self;
        ready!(me.poll_send(cx))?;
        ready!(Pin::new(&mut me.inner).poll_flush(cx))?;
        me.unflushed = false;
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(self.as_mut().poll_flush(cx))?;
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Deflate<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let me = &mut *self;
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        loop {
            if me.ended {
                return Poll::Ready(Ok(()));
            }
            if me.used < me.input.len() || me.more {
                let room = buf.initialize_unfilled();
                let (before_in, before_out) = (me.decompress.total_in(), me.decompress.total_out());
                let status =
                    me.decompress.decompress(&me.input[me.used..], room, FlushDecompress::None).map_err(corrupt)?;
                let taken = (me.decompress.total_in() - before_in) as usize;
                let given = (me.decompress.total_out() - before_out) as usize;
                me.more = given == room.len();
                me.used += taken;
                buf.advance(given);
                if status == Status::StreamEnd {
                    me.ended = true;
                }
                if given > 0 {
                    return Poll::Ready(Ok(()));
                }
                if taken > 0 {
                    // a block header or a flush marker: nothing to give yet, the rest of the input may
                    continue;
                }
            }
            // more from the server
            me.input.drain(..me.used);
            me.used = 0;
            let mut chunk = [0u8; CHUNK];
            let mut read = ReadBuf::new(&mut chunk);
            ready!(Pin::new(&mut me.inner).poll_read(cx, &mut read))?;
            if read.filled().is_empty() {
                // the server closed the connection
                return Poll::Ready(Ok(()));
            }
            me.input.extend_from_slice(read.filled());
        }
    }
}

/// A connection to the mail server: as it is, under TLS, or compressed (over either).
pub enum Conn {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
    Deflate(Box<Deflate<Conn>>),
}

impl Conn {
    /// Whether the bytes are compressed.
    pub fn compressed(&self) -> bool {
        matches!(self, Conn::Deflate(_))
    }
}

impl AsyncRead for Conn {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Conn::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Conn::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
            Conn::Deflate(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Conn {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Conn::Plain(s) => Pin::new(s).poll_write(cx, data),
            Conn::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, data),
            Conn::Deflate(s) => Pin::new(s.as_mut()).poll_write(cx, data),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Conn::Plain(s) => Pin::new(s).poll_flush(cx),
            Conn::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
            Conn::Deflate(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Conn::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Conn::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
            Conn::Deflate(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

/// Something went wrong while reading or writing (as imap-next's stream errors).
#[derive(Debug)]
pub enum Error<E> {
    /// The connection was closed.
    Closed,
    /// Reading or writing failed (TLS errors come as these too).
    Io(io::Error),
    /// The client's own error (an answer it couldn't read, one too long).
    State(E),
}

/// Drives imap-next's client over a [`Conn`], as imap-next's own stream does over TCP or TLS.
pub struct Wire {
    conn: Option<Conn>,
    /// From the client, not handed to the connection yet.
    waiting: Vec<u8>,
    /// Handed to the connection, not flushed yet.
    unflushed: bool,
    /// Where what the server sent is read into.
    chunk: Vec<u8>,
    /// Read from the server, not given to the client yet: while [`Wire::line_by_line`] is on, only up to the end of
    /// each line is given.
    held: Vec<u8>,
    line_by_line: bool,
}

impl Wire {
    pub fn new(conn: Conn) -> Wire {
        Wire {
            conn: Some(conn),
            waiting: Vec::new(),
            unflushed: false,
            chunk: vec![0; CHUNK],
            held: Vec::new(),
            line_by_line: false,
        }
    }

    fn conn(&mut self) -> &mut Conn {
        self.conn.as_mut().expect("a connection")
    }

    /// The TCP connection back, for STARTTLS: only before TLS or compression.
    pub fn into_tcp(mut self) -> Option<TcpStream> {
        match self.conn.take() {
            Some(Conn::Plain(tcp)) if self.waiting.is_empty() => Some(tcp),
            _ => None,
        }
    }

    /// Gives the client what the server sends one line at a time, keeping the rest back: for COMPRESS, whose OK may
    /// come in the same read as the first compressed bytes. Off again, what was kept back is given as it is.
    pub fn line_by_line(&mut self, on: bool) {
        self.line_by_line = on;
    }

    /// From now on both ways are compressed (after the server's OK to COMPRESS DEFLATE). What was read past the OK and
    /// kept back is compressed already.
    pub fn deflate(&mut self) {
        let already = std::mem::take(&mut self.held);
        if let Some(conn) = self.conn.take() {
            self.conn = Some(match conn {
                Conn::Deflate(d) => Conn::Deflate(d),
                other => Conn::Deflate(Box::new(Deflate::new(other, &already))),
            });
        }
    }

    /// What may go to the client from what was kept back: all of it, or one line (with its line end).
    fn release(&mut self) -> Vec<u8> {
        let end = if self.line_by_line { self.held.windows(2).position(|w| w == b"\r\n").map(|i| i + 2) } else { None };
        match end {
            Some(end) => self.held.drain(..end).collect(),
            None => std::mem::take(&mut self.held),
        }
    }

    pub fn compressed(&self) -> bool {
        self.conn.as_ref().is_some_and(Conn::compressed)
    }

    /// Bytes the app wrote and read, and bytes that went over the network for them, while compressed.
    pub fn totals(&self) -> Option<(u64, u64)> {
        match &self.conn {
            Some(Conn::Deflate(d)) => Some(d.totals()),
            _ => None,
        }
    }

    /// The client's next event, reading and writing as it needs.
    pub async fn next<F: State>(&mut self, state: &mut F) -> Result<F::Event, Error<F::Error>> {
        loop {
            match state.next() {
                Ok(event) => return Ok(event),
                Err(Interrupt::Error(e)) => return Err(Error::State(e)),
                Err(Interrupt::Io(Io::Output(bytes))) => self.waiting.extend(bytes),
                Err(Interrupt::Io(Io::NeedMoreInput)) => {}
            }
            if !self.held.is_empty() {
                let given = self.release();
                state.enqueue_input(&given);
                continue;
            }
            let mut chunk = std::mem::take(&mut self.chunk);
            // gone when a wait for the server was dropped (a timeout) in the middle
            chunk.resize(CHUNK, 0);
            let n = std::future::poll_fn(|cx| self.poll_io(cx, &mut chunk)).await;
            self.chunk = chunk;
            let n = n?;
            if n > 0 {
                self.held.extend_from_slice(&self.chunk[..n]);
            }
        }
    }

    /// Writes what waits and reads at the same time (a client and a server that both only wrote would wait on each
    /// other forever). Ready with 0 once all that waited is sent and flushed, so the client can go on (it counts a
    /// command as sent then); with n once n bytes came in.
    fn poll_io<E>(&mut self, cx: &mut Context<'_>, chunk: &mut [u8]) -> Poll<Result<usize, Error<E>>> {
        if !self.waiting.is_empty() || self.unflushed {
            while !self.waiting.is_empty() {
                let waiting = std::mem::take(&mut self.waiting);
                let r = Pin::new(self.conn()).poll_write(cx, &waiting);
                self.waiting = waiting;
                match r {
                    Poll::Ready(Ok(0)) => return Poll::Ready(Err(Error::Closed)),
                    Poll::Ready(Ok(n)) => {
                        self.waiting.drain(..n);
                        self.unflushed = true;
                    }
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(Error::Io(e))),
                    Poll::Pending => break,
                }
            }
            if self.waiting.is_empty() {
                match Pin::new(self.conn()).poll_flush(cx) {
                    Poll::Ready(Ok(())) => {
                        self.unflushed = false;
                        return Poll::Ready(Ok(0));
                    }
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(Error::Io(e))),
                    Poll::Pending => {}
                }
            }
        }
        let mut read = ReadBuf::new(chunk);
        match Pin::new(self.conn()).poll_read(cx, &mut read) {
            Poll::Ready(Ok(())) if read.filled().is_empty() => Poll::Ready(Err(Error::Closed)),
            Poll::Ready(Ok(())) => Poll::Ready(Ok(read.filled().len())),
            Poll::Ready(Err(e)) => Poll::Ready(Err(Error::Io(e))),
            Poll::Pending => Poll::Pending,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

    /// What one side deflates the other inflates, in pieces of any size, a sync flush making each write readable at
    /// once (a write followed by a read never waits on the compressor).
    #[tokio::test]
    async fn round_trip_with_flush_per_write() {
        let (a, b) = duplex(1 << 20);
        let mut a = Deflate::new(a, &[]);
        let mut b = Deflate::new(b, &[]);
        for line in ["a1 NOOP\r\n", "a2 IDLE\r\n", "DONE\r\n"] {
            a.write_all(line.as_bytes()).await.unwrap();
            let mut got = vec![0; line.len()];
            // no flush called: the write alone must have made it readable
            tokio::time::timeout(std::time::Duration::from_secs(2), b.read_exact(&mut got))
                .await
                .expect("not stalled")
                .unwrap();
            assert_eq!(got, line.as_bytes());
        }
        // a large message (over 1 MB, both well and badly compressible) arrives whole, read in small pieces
        let mut big: Vec<u8> = (0..1_200_000u32).map(|i| (i % 251) as u8).collect();
        let mut x = 0x2545_f491u32;
        big.extend((0..400_000).map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        }));
        let send = big.clone();
        let writer = tokio::spawn(async move {
            a.write_all(&send).await.unwrap();
            a.flush().await.unwrap();
            a
        });
        let mut got = vec![0; big.len()];
        let mut at = 0;
        while at < got.len() {
            let end = (at + 997).min(got.len());
            let n = b.read(&mut got[at..end]).await.unwrap();
            assert!(n > 0);
            at += n;
        }
        assert!(got == big);
        let a = writer.await.unwrap();
        let (app, net) = a.totals();
        assert!(net < app, "{net} < {app}");
    }

    /// The connection paths against a real Dovecot: the main session (folder list, counts, the commands of a first
    /// sync, a message of more than 1 MB saved and read back, the connection reset and used again as the pool does),
    /// the ACL client, and NOTIFY with IDLE (a change heard at once, a quiet wait ended with DONE). Against a server with
    /// COMPRESS=DEFLATE (BREVDUVA_COMPRESS_TEST) all of them are compressed; against one without (BREVDUVA_PLAIN_TEST)
    /// none is and all works as before. Each is host:port:user, password "test". See core/mail/tests/compress/run.sh.
    #[tokio::test]
    #[ignore = "needs core/mail/tests/compress/run.sh"]
    async fn compress_against_dovecot() {
        use crate::notify::{Change, Notifier, Waited};
        use crate::{Security, Server};
        use std::time::Duration;
        let mut ran = 0;
        for (var, compressed) in [("BREVDUVA_COMPRESS_TEST", true), ("BREVDUVA_PLAIN_TEST", false)] {
            let Ok(at) = std::env::var(var) else { continue };
            ran += 1;
            let mut parts = at.splitn(3, ':');
            let (host, port, user) =
                (parts.next().unwrap(), parts.next().unwrap().parse().unwrap(), parts.next().unwrap());
            let server = Server {
                host: host.into(),
                port,
                security: Security::None,
                username: user.into(),
                password: "test".into(),
            };

            let mut s = crate::imap::Session::open(&server).await.expect("signed in");
            assert_eq!(s.compressed(), compressed, "{var}: {:?}", s.capabilities);
            let folders = s.list().await.unwrap();
            let paths: Vec<String> = folders.iter().filter(|f| f.selectable).map(|f| f.path.clone()).collect();
            s.counts(&paths).await.unwrap();
            s.select("INBOX").await.unwrap();
            let mut big: Vec<u8> = b"From: a@example.test\r\nTo: b@example.test\r\nSubject: compress check\r\nMessage-ID: <compress-check@example.test>\r\n\r\n".to_vec();
            let mut x = 0x9e37_79b9u32;
            while big.len() < 1_300_000 {
                // half text that compresses, half that doesn't
                if big.len().is_multiple_of(2) {
                    big.extend_from_slice(b"The quick brown fox jumps over the lazy dog, again and again.\r\n");
                } else {
                    let line: Vec<u8> = (0..76)
                        .map(|_| {
                            x ^= x << 13;
                            x ^= x >> 17;
                            x ^= x << 5;
                            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"[(x % 64) as usize]
                        })
                        .collect();
                    big.extend_from_slice(&line);
                    big.extend_from_slice(b"\r\n");
                }
            }
            let uid = s.append("INBOX", &[], &big).await.unwrap().expect("UIDPLUS");
            s.select("INBOX").await.unwrap();
            let rows = s.fetch_rows(&[uid]).await.unwrap();
            assert_eq!(rows.len(), 1);
            let back = s.fetch_raw(uid).await.unwrap().expect("the message");
            assert!(back == big, "{var}: read back {} of {} bytes", back.len(), big.len());
            println!("{var}: saved and read back {} bytes, compressed: {}", big.len(), s.compressed());
            // as the pool hands it on: reset, checked, used again
            assert!(s.reset().await);
            assert!(s.alive().await);
            s.select("INBOX").await.unwrap();
            assert!(s.uids_from(1).await.unwrap().contains(&uid));

            let mut a = crate::acl::AclSession::open(&server).await.expect("ACL signed in");
            assert_eq!(a.compressed(), compressed, "{var}");
            let rights = a.my_rights("INBOX").await.unwrap();
            println!("{var}: MYRIGHTS INBOX {rights:?}");
            a.logout().await;

            let mut n = Notifier::open(&server).await.unwrap().expect("NOTIFY");
            let stop = tokio::sync::Notify::new();
            // a quiet wait: IDLE, nothing, DONE, the OK (no stall in either direction)
            let w = tokio::time::timeout(Duration::from_secs(10), n.wait(Duration::from_millis(700), &stop))
                .await
                .expect("not stalled")
                .unwrap();
            assert!(matches!(w, Waited::Quiet), "{var}: {w:?}");
            // a change heard while waiting
            let add = async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                s.append("INBOX", &[], b"From: a@example.test\r\nSubject: notify check\r\n\r\nhello\r\n")
                    .await
                    .unwrap()
                    .expect("UIDPLUS")
            };
            let (w, small) = tokio::join!(n.wait(Duration::from_secs(10), &stop), add);
            let w = w.unwrap();
            assert!(matches!(&w, Waited::Changed(c) if c.contains(&Change::Folder("INBOX".into()))), "{var}: {w:?}");
            println!("{var}: NOTIFY heard {w:?}");
            // NOTIFY set again (on a new connection): new mail is still heard, and promptly
            n.refresh().await.unwrap();
            let sent = std::cell::Cell::new(None);
            let add = async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                sent.set(Some(std::time::Instant::now()));
                s.append("INBOX", &[], b"From: a@example.test\r\nSubject: notify again\r\n\r\nhello\r\n")
                    .await
                    .unwrap()
                    .expect("UIDPLUS")
            };
            let (w, again) = tokio::join!(n.wait(Duration::from_secs(10), &stop), add);
            let took = sent.get().expect("sent").elapsed();
            assert!(matches!(&w.unwrap(), Waited::Changed(c) if c.contains(&Change::Folder("INBOX".into()))), "{var}");
            println!("{var}: after NOTIFY was set again, new mail heard {} ms after it was saved", took.as_millis());
            assert!(took < Duration::from_secs(3), "{var}: {took:?}");
            n.logout().await;

            // what was saved goes again
            s.select("INBOX").await.unwrap();
            s.delete_many(&[uid, small, again]).await.unwrap();
            s.logout().await;
        }
        assert!(ran > 0, "set BREVDUVA_COMPRESS_TEST and/or BREVDUVA_PLAIN_TEST");
    }
}
