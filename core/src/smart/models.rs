//! The models the smart features can use: a short list of open models the user downloads themselves (only when they
//! press Download) from the makers' own Hugging Face repositories, or a GGUF file they already have. A download goes
//! to `<data folder>/models/<file>.part`, can be paused and resumed (an HTTP range request picks up where it stopped),
//! cancelled (the part is deleted), and is checked against the file's SHA-256 before it's used.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use serde::Serialize;
use sha2::{Digest, Sha256};

/// One model on the list.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogModel {
    pub id: &'static str,
    pub name: &'static str,
    /// What it's good for, in a sentence.
    pub about: &'static str,
    pub file: &'static str,
    /// Bytes.
    pub size: u64,
    pub sha256: &'static str,
    pub licence: &'static str,
    /// The model's page (its repository on Hugging Face).
    pub page: &'static str,
    #[serde(skip)]
    pub url: &'static str,
    /// Qwen3 thinks aloud unless told not to ("/no_think").
    #[serde(skip)]
    pub thinks: bool,
    /// A model for search by meaning (it turns text into numbers; it writes nothing), not one to choose for answers.
    pub embeds: bool,
}

/// The models offered: Apache-2.0 multilingual instruct models from Qwen (they read and write Swedish and English),
/// quantised by Qwen themselves: to 4 bits (Q4_K_M), or for Qwen3 1.7B, of which Qwen publish no smaller file, to 8
/// bits (Q8_0). Each address names the repository's commit the file was checked
/// at (`resolve/<commit>/`, not `resolve/main/`), so the size and SHA-256 here stay the file's whatever the repository
/// does later.
pub const CATALOG: &[CatalogModel] = &[
    CatalogModel {
        id: "qwen2.5-1.5b",
        name: "Qwen2.5 1.5B Instruct",
        about: "Recommended. Good summaries in Swedish and English; quick on most computers.",
        file: "qwen2.5-1.5b-instruct-q4_k_m.gguf",
        size: 1_117_320_736,
        sha256: "6a1a2eb6d15622bf3c96857206351ba97e1af16c30d7a74ee38970e434e9407e",
        licence: "Apache-2.0",
        page: "https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF",
        url: "https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF/resolve/91cad51170dc346986eccefdc2dd33a9da36ead9/qwen2.5-1.5b-instruct-q4_k_m.gguf",
        thinks: false,
        embeds: false,
    },
    CatalogModel {
        id: "qwen3-1.7b",
        name: "Qwen3 1.7B",
        about: "Better Swedish and fewer mistakes, about half as fast. Best with 8 GB of memory or more.",
        file: "Qwen3-1.7B-Q8_0.gguf",
        size: 1_834_426_016,
        sha256: "061b54daade076b5d3362dac252678d17da8c68f07560be70818cace6590cb1a",
        licence: "Apache-2.0",
        page: "https://huggingface.co/Qwen/Qwen3-1.7B-GGUF",
        url: "https://huggingface.co/Qwen/Qwen3-1.7B-GGUF/resolve/90862c4b9d2787eaed51d12237eafdfe7c5f6077/Qwen3-1.7B-Q8_0.gguf",
        thinks: true,
        embeds: false,
    },
    CatalogModel {
        id: "qwen3-4b",
        name: "Qwen3 4B",
        about: "Better answers, slower. Best with 16 GB of memory or more.",
        file: "Qwen3-4B-Q4_K_M.gguf",
        size: 2_497_280_256,
        sha256: "7485fe6f11af29433bc51cab58009521f205840f5b4ae3a32fa7f92e8534fdf5",
        licence: "Apache-2.0",
        page: "https://huggingface.co/Qwen/Qwen3-4B-GGUF",
        url: "https://huggingface.co/Qwen/Qwen3-4B-GGUF/resolve/bc640142c66e1fdd12af0bd68f40445458f3869b/Qwen3-4B-Q4_K_M.gguf",
        thinks: true,
        embeds: false,
    },
    CatalogModel {
        id: "qwen2.5-0.5b",
        name: "Qwen2.5 0.5B Instruct",
        about: "The smallest and fastest; its summaries are rougher.",
        file: "qwen2.5-0.5b-instruct-q4_k_m.gguf",
        size: 491_400_032,
        sha256: "74a4da8c9fdbcd15bd1f6d01d621410d31c6fc00986f5eb687824e7b93d7a9db",
        licence: "Apache-2.0",
        page: "https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF",
        url: "https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF/resolve/9217f5db79a29953eb74d5343926648285ec7e67/qwen2.5-0.5b-instruct-q4_k_m.gguf",
        thinks: false,
        embeds: false,
    },
    CatalogModel {
        id: "qwen3-embedding-0.6b",
        name: "Qwen3 Embedding 0.6B",
        about: "For search by meaning: finds mail about what you ask for, in Swedish or English, without the same words.",
        file: "Qwen3-Embedding-0.6B-Q8_0.gguf",
        size: 639_150_592,
        sha256: "06507c7b42688469c4e7298b0a1e16deff06caf291cf0a5b278c308249c3e439",
        licence: "Apache-2.0",
        page: "https://huggingface.co/Qwen/Qwen3-Embedding-0.6B-GGUF",
        url: "https://huggingface.co/Qwen/Qwen3-Embedding-0.6B-GGUF/resolve/370f27d7550e0def9b39c1f16d3fbaa13aa67728/Qwen3-Embedding-0.6B-Q8_0.gguf",
        thinks: false,
        embeds: true,
    },
];

/// Apple's on-device model, chosen as `model` like the list's ids (nothing to download: brevduva-llm's `apple`).
pub const APPLE: &str = "apple";

pub fn find(id: &str) -> Option<&'static CatalogModel> {
    CATALOG.iter().find(|m| m.id == id)
}

/// What a download is doing.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadState {
    pub model: String,
    /// "downloading", "verifying", "paused", "failed" or "done"
    pub status: &'static str,
    pub received: u64,
    pub total: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Asked of a running download (checked between pieces).
pub const GO: u8 = 0;
pub const PAUSE: u8 = 1;
pub const CANCEL: u8 = 2;

/// How a download ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Fetched {
    /// Complete and checked: the file is in place.
    Done,
    /// Stopped; the part stays for a resume.
    Paused,
    /// Stopped; the part is deleted.
    Cancelled,
}

pub fn part_of(file: &Path) -> PathBuf {
    let mut p = file.as_os_str().to_owned();
    p.push(".part");
    PathBuf::from(p)
}

fn len(p: &Path) -> u64 {
    std::fs::metadata(p).map_or(0, |m| m.len())
}

/// The SHA-256 of a file, in lower-case hex.
pub fn sha256_of(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Free space where `dir` is, in bytes, for this user (`None` when it can't be told: then nothing is refused for it).
/// A system call (statvfs, GetDiskFreeSpaceExW): quick.
pub fn free_space(dir: &Path) -> Option<u64> {
    fs2::available_space(dir).ok()
}

/// This computer's memory, in bytes (`None` where it isn't told cheaply: Windows).
pub fn memory() -> Option<u64> {
    #[cfg(unix)]
    {
        // SAFETY: sysconf only reads system values
        let (pages, size) = unsafe { (libc::sysconf(libc::_SC_PHYS_PAGES), libc::sysconf(libc::_SC_PAGESIZE)) };
        (pages > 0 && size > 0).then(|| pages as u64 * size as u64)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// Whether a model file of `size` bytes fits in `memory` (at most three quarters of it: the app and the system
/// need the rest), in words when it doesn't.
pub fn fits_memory(size: u64, memory: Option<u64>) -> Result<(), String> {
    match memory {
        Some(m) if size > m / 4 * 3 => Err(format!(
            "That model file is too large for this computer's memory: the file is {} and the computer has {}.",
            gb(size),
            gb(m)
        )),
        _ => Ok(()),
    }
}

/// Room kept free on the disk beyond the model itself.
pub const SPARE: u64 = 500 * 1024 * 1024;

/// Whether `need` more bytes fit in `dir` (with room to spare), in words when they don't.
pub fn room_for(dir: &Path, need: u64) -> Result<(), String> {
    match free_space(dir) {
        Some(free) if free < need + SPARE => Err(format!(
            "There is not enough free space on this computer: the model needs {} and {} is free (with {} kept free).",
            gb(need),
            gb(free),
            gb(SPARE)
        )),
        _ => Ok(()),
    }
}

pub fn gb(n: u64) -> String {
    format!("{:.1} GB", n as f64 / 1e9)
}

/// Where a 206 answer's piece starts (`Content-Range: bytes START-END/TOTAL`).
fn range_start(header: Option<&str>) -> Option<u64> {
    header?.trim().strip_prefix("bytes ")?.split('-').next()?.trim().parse().ok()
}

/// Runs `f` off the async threads (the disk: opening, writing, hashing, renaming, deleting).
async fn off<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> Result<R, String> {
    tokio::task::spawn_blocking(f).await.map_err(|e| e.to_string())
}

fn write_failed(e: std::io::Error) -> String {
    format!("Could not write the model file: {e}")
}

/// Bytes kept before they're written: the part is written off the async threads, a few MB at a time.
const WRITE_AT: usize = 4 << 20;

/// The part being written.
struct PartFile {
    /// Away while a write is going on (and gone if one never came back).
    file: Option<std::fs::File>,
    held: Vec<u8>,
}

impl PartFile {
    async fn open(path: PathBuf, append: bool) -> Result<PartFile, String> {
        let file = off(move || {
            std::fs::OpenOptions::new().create(true).write(true).append(append).truncate(!append).open(&path)
        })
        .await?
        .map_err(write_failed)?;
        Ok(PartFile { file: Some(file), held: Vec::with_capacity(WRITE_AT) })
    }

    async fn push(&mut self, chunk: &[u8]) -> Result<(), String> {
        self.held.extend_from_slice(chunk);
        if self.held.len() >= WRITE_AT { self.write_out().await } else { Ok(()) }
    }

    /// Writes what's held to the file, flushed.
    async fn write_out(&mut self) -> Result<(), String> {
        let mut f = self.file.take().ok_or_else(|| "Could not write the model file.".to_string())?;
        let mut held = std::mem::take(&mut self.held);
        let (f, held, r) = off(move || {
            let r = f.write_all(&held).and_then(|()| f.flush());
            held.clear();
            (f, held, r)
        })
        .await?;
        self.file = Some(f);
        self.held = held;
        r.map_err(write_failed)
    }
}

/// Deletes the part (off the async threads: a large file can take a moment).
async fn remove(part: &Path) {
    let p = part.to_path_buf();
    let _ = off(move || std::fs::remove_file(p)).await;
}

/// Downloads `url` to `dest` (through `dest.part`, picking up a part already there), expecting `size` bytes with the
/// SHA-256 `sha256`. `progress` hears the bytes received so far (`size` when the file is being checked); `stop` is
/// asked between pieces ([`PAUSE`], [`CANCEL`]). A damaged download is deleted. The disk is used off the async
/// threads.
pub async fn fetch(
    url: &str,
    dest: &Path,
    size: u64,
    sha256: &str,
    stop: &AtomicU8,
    progress: &(dyn Fn(u64) + Send + Sync),
) -> Result<Fetched, String> {
    let part = part_of(dest);
    let (p, dir) = (part.clone(), dest.parent().map(Path::to_path_buf));
    let mut have = off(move || {
        if let Some(dir) = dir {
            std::fs::create_dir_all(dir).map_err(|e| format!("Could not make the models folder: {e}"))?;
        }
        let have = len(&p);
        if have > size {
            let _ = std::fs::remove_file(&p);
            return Ok(0);
        }
        Ok::<u64, String>(have)
    })
    .await??;
    progress(have);
    if have < size {
        crate::dav::use_ring();
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(Duration::from_secs(60))
            .user_agent("Brevduva")
            .build()
            .map_err(|e| e.to_string())?;
        let get = |from: u64| {
            let mut req = client.get(url);
            if from > 0 {
                req = req.header("Range", format!("bytes={from}-"));
            }
            req.send()
        };
        let mut resp = get(have).await.map_err(|e| format!("Could not reach the download server: {e}"))?;
        if resp.status().as_u16() == 206
            && range_start(resp.headers().get("content-range").and_then(|v| v.to_str().ok())) != Some(have)
        {
            // a piece from somewhere else than where the part ends: the part can't be trusted to go on; start over
            drop(resp);
            remove(&part).await;
            have = 0;
            progress(0);
            resp = get(0).await.map_err(|e| format!("Could not reach the download server: {e}"))?;
        }
        let status = resp.status().as_u16();
        let append = match status {
            206 if have > 0 => true,
            200 => false, // the server sent the whole file: start over
            416 if have > 0 => {
                // nothing more to send from where the part ends: the part may already be whole; the checksum says
                have = size;
                progress(have);
                true
            }
            s => return Err(format!("The download server answered {s}.")),
        };
        if have < size {
            if !append {
                have = 0;
            }
            let mut f = PartFile::open(part.clone(), append).await?;
            loop {
                match stop.load(Ordering::Relaxed) {
                    PAUSE => {
                        f.write_out().await?;
                        return Ok(Fetched::Paused);
                    }
                    CANCEL => {
                        drop(f);
                        remove(&part).await;
                        return Ok(Fetched::Cancelled);
                    }
                    _ => {}
                }
                let chunk = match resp.chunk().await {
                    Ok(Some(c)) => c,
                    Ok(None) => break,
                    Err(e) => {
                        // what came is kept, for Download to go on from
                        f.write_out().await?;
                        return Err(format!(
                            "The download stopped: {e}. Press Download to go on from where it stopped."
                        ));
                    }
                };
                have += chunk.len() as u64;
                if have > size {
                    drop(f);
                    remove(&part).await;
                    return Err("The download server sent more than the model's size; it was deleted.".into());
                }
                f.push(&chunk).await?;
                progress(have);
            }
            f.write_out().await?;
        }
        if have < size {
            return Err("The download stopped early. Press Download to go on from where it stopped.".into());
        }
    }
    let (p, dest, want) = (part, dest.to_path_buf(), sha256.to_string());
    off(move || {
        let sum = sha256_of(&p).map_err(|e| e.to_string())?;
        if !sum.eq_ignore_ascii_case(&want) {
            let _ = std::fs::remove_file(&p);
            return Err(
                "The downloaded file was damaged (its checksum did not match) and was deleted. Try again.".to_string()
            );
        }
        std::fs::rename(&p, &dest).map_err(|e| format!("Could not put the model file in place: {e}"))
    })
    .await??;
    Ok(Fetched::Done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A file server on loopback for `body`: it honours `Range: bytes=N-` (or answers from `skew` bytes further on,
    /// saying so in its Content-Range), can cut the first answer short after `cut` bytes (the connection dropped), or
    /// ignore ranges. Counts the requests.
    async fn server(
        body: Vec<u8>,
        cut: Option<usize>,
        ranges: bool,
    ) -> (String, Arc<AtomicUsize>, Arc<std::sync::Mutex<Vec<String>>>) {
        skewed(body, cut, ranges, 0).await
    }

    async fn skewed(
        body: Vec<u8>,
        cut: Option<usize>,
        ranges: bool,
        skew: usize,
    ) -> (String, Arc<AtomicUsize>, Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (c, s) = (count.clone(), seen.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { return };
                let n = c.fetch_add(1, Ordering::SeqCst);
                let mut buf = vec![0u8; 4096];
                let mut got = 0;
                while !buf[..got].windows(4).any(|w| w == b"\r\n\r\n") {
                    let r = sock.read(&mut buf[got..]).await.unwrap();
                    if r == 0 {
                        break;
                    }
                    got += r;
                }
                let head = String::from_utf8_lossy(&buf[..got]).to_string();
                let range = head.lines().find_map(|l| {
                    l.to_lowercase()
                        .strip_prefix("range: bytes=")
                        .map(|r| r.trim_end_matches('-').trim().parse::<usize>().unwrap())
                });
                s.lock().unwrap().push(range.map_or("whole".to_string(), |r| format!("from {r}")));
                let from = if ranges { range.map_or(0, |r| (r + skew).min(body.len())) } else { 0 };
                if from >= body.len() && from > 0 {
                    let _ = sock.write_all(b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\n\r\n").await;
                    continue;
                }
                let rest = &body[from..];
                let status = if from > 0 { "206 Partial Content" } else { "200 OK" };
                let range = if from > 0 {
                    format!("Content-Range: bytes {from}-{}/{}\r\n", body.len() - 1, body.len())
                } else {
                    String::new()
                };
                let head =
                    format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n{range}Connection: close\r\n\r\n", rest.len());
                sock.write_all(head.as_bytes()).await.unwrap();
                let send = if n == 0 { cut.map_or(rest.len(), |c| c.min(rest.len())) } else { rest.len() };
                let _ = sock.write_all(&rest[..send]).await;
                let _ = sock.shutdown().await;
            }
        });
        (format!("http://{addr}/model.gguf"), count, seen)
    }

    fn body() -> (Vec<u8>, String) {
        let b: Vec<u8> = (0..300_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let sum = Sha256::digest(&b).iter().map(|x| format!("{x:02x}")).collect();
        (b, sum)
    }

    #[tokio::test]
    async fn downloads_and_checks_the_file() {
        let (b, sum) = body();
        let (url, _, _) = server(b.clone(), None, true).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("models/m.gguf");
        let last = Arc::new(AtomicUsize::new(0));
        let l = last.clone();
        let got = fetch(&url, &dest, b.len() as u64, &sum, &AtomicU8::new(GO), &move |n| {
            l.store(n as usize, Ordering::SeqCst)
        })
        .await
        .unwrap();
        assert_eq!(got, Fetched::Done);
        assert_eq!(std::fs::read(&dest).unwrap(), b);
        assert!(!part_of(&dest).exists());
        assert_eq!(last.load(Ordering::SeqCst), b.len());
    }

    /// A file larger than what's held before writing: written in several goes, in order.
    #[tokio::test]
    async fn a_large_file_is_written_in_pieces() {
        let b: Vec<u8> = (0..(2 * WRITE_AT + 12_345) as u32).map(|i| (i * 13 % 251) as u8).collect();
        let sum: String = Sha256::digest(&b).iter().map(|x| format!("{x:02x}")).collect();
        let (url, _, _) = server(b.clone(), None, true).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("m.gguf");
        assert_eq!(fetch(&url, &dest, b.len() as u64, &sum, &AtomicU8::new(GO), &|_| {}).await.unwrap(), Fetched::Done);
        assert_eq!(std::fs::read(&dest).unwrap(), b);
    }

    #[tokio::test]
    async fn resumes_where_the_connection_dropped() {
        let (b, sum) = body();
        let (url, count, seen) = server(b.clone(), Some(100_000), true).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("m.gguf");
        let first = fetch(&url, &dest, b.len() as u64, &sum, &AtomicU8::new(GO), &|_| {}).await;
        assert!(first.unwrap_err().contains("Press Download to go on"));
        assert_eq!(len(&part_of(&dest)), 100_000, "the part is kept");
        assert_eq!(fetch(&url, &dest, b.len() as u64, &sum, &AtomicU8::new(GO), &|_| {}).await.unwrap(), Fetched::Done);
        assert_eq!(std::fs::read(&dest).unwrap(), b);
        assert_eq!(count.load(Ordering::SeqCst), 2);
        assert_eq!(*seen.lock().unwrap(), vec!["whole".to_string(), "from 100000".to_string()]);
    }

    #[tokio::test]
    async fn starts_over_when_the_server_answers_from_elsewhere() {
        let (b, sum) = body();
        let (url, count, seen) = skewed(b.clone(), None, true, 1000).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("m.gguf");
        std::fs::write(part_of(&dest), &b[..50_000]).unwrap();
        assert_eq!(fetch(&url, &dest, b.len() as u64, &sum, &AtomicU8::new(GO), &|_| {}).await.unwrap(), Fetched::Done);
        assert_eq!(std::fs::read(&dest).unwrap(), b, "not a part with a hole in it");
        assert_eq!(count.load(Ordering::SeqCst), 2);
        assert_eq!(*seen.lock().unwrap(), vec!["from 50000".to_string(), "whole".to_string()]);
        assert_eq!(range_start(Some("bytes 50000-299999/300000")), Some(50_000));
        assert_eq!(range_start(Some("bytes */300000")), None);
        assert_eq!(range_start(None), None);
    }

    #[test]
    fn a_model_must_fit_in_memory() {
        assert!(fits_memory(5_000_000_000, Some(16_000_000_000)).is_ok());
        let e = fits_memory(13_000_000_000, Some(16_000_000_000)).unwrap_err();
        assert_eq!(
            e,
            "That model file is too large for this computer's memory: the file is 13.0 GB and the computer has 16.0 GB."
        );
        assert!(fits_memory(u64::MAX, None).is_ok(), "not known: not refused");
        if cfg!(unix) {
            assert!(memory().is_some_and(|m| m > 100_000_000));
        }
    }

    #[tokio::test]
    async fn starts_over_when_the_server_ignores_the_range() {
        let (b, sum) = body();
        let (url, _, _) = server(b.clone(), None, false).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("m.gguf");
        std::fs::write(part_of(&dest), &b[..50_000]).unwrap();
        assert_eq!(fetch(&url, &dest, b.len() as u64, &sum, &AtomicU8::new(GO), &|_| {}).await.unwrap(), Fetched::Done);
        assert_eq!(std::fs::read(&dest).unwrap(), b, "not the part twice");
    }

    #[tokio::test]
    async fn a_whole_part_is_only_checked() {
        let (b, sum) = body();
        let (url, count, _) = server(b.clone(), None, true).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("m.gguf");
        std::fs::write(part_of(&dest), &b).unwrap();
        assert_eq!(fetch(&url, &dest, b.len() as u64, &sum, &AtomicU8::new(GO), &|_| {}).await.unwrap(), Fetched::Done);
        assert_eq!(count.load(Ordering::SeqCst), 0, "nothing downloaded");
    }

    /// The server has nothing past where the part ends (416): the part goes to being checked (the page shows
    /// "verifying"), and a whole one is put in place.
    #[tokio::test]
    async fn nothing_more_to_send_means_the_part_is_checked() {
        let (b, sum) = body();
        let (url, count, seen) = server(b.clone(), None, true).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("m.gguf");
        std::fs::write(part_of(&dest), &b).unwrap();
        let heard = Arc::new(std::sync::Mutex::new(Vec::new()));
        let h = heard.clone();
        // a size a little off (the list's, say), so the part looks short and the rest is asked for
        let size = b.len() as u64 + 10;
        let e = fetch(&url, &dest, size, &sum, &AtomicU8::new(GO), &move |n| h.lock().unwrap().push(n)).await;
        assert_eq!(e, Ok(Fetched::Done));
        assert_eq!(*heard.lock().unwrap(), vec![b.len() as u64, size], "on to checking");
        assert_eq!(
            (count.load(Ordering::SeqCst), seen.lock().unwrap().clone()),
            (1, vec![format!("from {}", b.len())])
        );
        assert_eq!(std::fs::read(&dest).unwrap(), b);
    }

    #[tokio::test]
    async fn a_damaged_download_is_deleted() {
        let (b, _) = body();
        let (url, _, _) = server(b.clone(), None, true).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("m.gguf");
        let wrong = "0".repeat(64);
        let e = fetch(&url, &dest, b.len() as u64, &wrong, &AtomicU8::new(GO), &|_| {}).await.unwrap_err();
        assert!(e.contains("checksum"), "{e}");
        assert!(!dest.exists() && !part_of(&dest).exists());
        // and a server sending more than the size given
        let e = fetch(&url, &dest, 1000, &wrong, &AtomicU8::new(GO), &|_| {}).await.unwrap_err();
        assert!(e.contains("more than"), "{e}");
        assert!(!part_of(&dest).exists());
    }

    #[tokio::test]
    async fn pauses_and_cancels() {
        let (b, sum) = body();
        let (url, _, _) = server(b.clone(), None, true).await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("m.gguf");
        let stop = AtomicU8::new(PAUSE);
        assert_eq!(fetch(&url, &dest, b.len() as u64, &sum, &stop, &|_| {}).await.unwrap(), Fetched::Paused);
        assert!(part_of(&dest).exists() && !dest.exists());
        stop.store(CANCEL, Ordering::SeqCst);
        assert_eq!(fetch(&url, &dest, b.len() as u64, &sum, &stop, &|_| {}).await.unwrap(), Fetched::Cancelled);
        assert!(!part_of(&dest).exists() && !dest.exists());
    }

    #[test]
    fn checks_free_space() {
        let dir = tempfile::tempdir().unwrap();
        assert!(free_space(dir.path()).is_some_and(|f| f > 0));
        assert!(room_for(dir.path(), u64::MAX / 4).unwrap_err().contains("not enough free space"));
        assert!(room_for(dir.path(), 1).is_ok());
    }

    #[test]
    fn the_list_is_well_formed() {
        for m in CATALOG {
            assert_eq!(m.sha256.len(), 64, "{}", m.id);
            assert!(m.url.starts_with("https://huggingface.co/Qwen/") && m.url.ends_with(m.file), "{}", m.id);
            // pinned to a commit (40 hex digits), not a branch that can move
            let commit = m
                .url
                .strip_prefix(m.page)
                .and_then(|r| r.strip_prefix("/resolve/"))
                .and_then(|r| r.split('/').next())
                .unwrap_or("");
            assert!(commit.len() == 40 && commit.chars().all(|c| c.is_ascii_hexdigit()), "{}: {commit}", m.id);
            assert!(m.page.starts_with("https://huggingface.co/Qwen/") && m.url.starts_with(m.page));
            assert_eq!(m.licence, "Apache-2.0");
            assert!(m.file.ends_with(".gguf"));
        }
        assert!(find("qwen2.5-1.5b").is_some() && find("nope").is_none());
    }
}
