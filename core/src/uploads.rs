//! Attachments waiting to be sent (NCMail's uploads.ts): uploaded once, as they are added, and referenced by id when a
//! draft is saved or a message is sent, so autosaving never uploads them again.
//!  - kept in a folder of their own (`BREVDUVA_UPLOAD_DIR`, else the system's temp folder), removed after a day
//!  - each encrypted with its own random key, kept only in memory (like the list itself): what is on disk can't be read,
//!    not even after a restart

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use aes_gcm::aead::{AeadInOut, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce, Tag};
use serde::Serialize;

use crate::{Core, Error, Refusal};

/// What may wait at the same time (`BREVDUVA_UPLOAD_QUOTA_MB`, 500 MB).
pub(crate) fn max_staged_bytes() -> usize {
    std::env::var("BREVDUVA_UPLOAD_QUOTA_MB").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(500) * 1024 * 1024
}
/// One file.
pub const MAX_FILE_BYTES: usize = 100 * 1024 * 1024;
/// All attachments of one message together.
pub(crate) fn max_message_bytes() -> usize {
    max_staged_bytes().min(MAX_FILE_BYTES)
}
pub const MAX_ATTACHMENTS: usize = 100;
const TTL: Duration = Duration::from_secs(24 * 60 * 60);

struct Upload {
    filename: String,
    content_type: String,
    size: usize,
    path: PathBuf,
    created: SystemTime,
    key: [u8; 32],
    iv: [u8; 12],
    tag: [u8; 16],
}

/// What the page is told about an upload.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadInfo {
    pub id: String,
    pub filename: String,
    pub content_type: String,
    pub size: usize,
}

#[derive(Default)]
pub(crate) struct Uploads {
    files: Mutex<HashMap<String, Upload>>,
}

fn dir() -> PathBuf {
    std::env::var_os("BREVDUVA_UPLOAD_DIR").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("brevduva-uploads"))
}

fn quota() -> Error {
    Error::Refused(Refusal::TooLarge, "Too many attachments are waiting. Send or remove some first.".into())
}

impl Uploads {
    fn staged(&self) -> usize {
        self.files.lock().unwrap_or_else(|p| p.into_inner()).values().map(|u| u.size).sum()
    }
}

impl Core {
    /// Keeps a file until it is sent (or a day has passed).
    pub async fn stage_upload(&self, filename: &str, content_type: &str, content: Vec<u8>) -> Result<UploadInfo, Error> {
        if content.len() > MAX_FILE_BYTES {
            return Err(Error::Refused(Refusal::TooLarge, format!("Files can be at most {} MB", MAX_FILE_BYTES / 1024 / 1024)));
        }
        if self.uploads.staged() + content.len() > max_staged_bytes() {
            return Err(quota());
        }
        let id = crate::store::new_id();
        let mut key = [0u8; 32];
        let mut iv = [0u8; 12];
        getrandom::fill(&mut key).map_err(|_| Error::Stopped("no randomness from the system".into()))?;
        getrandom::fill(&mut iv).map_err(|_| Error::Stopped("no randomness from the system".into()))?;
        let size = content.len();
        let path = dir().join(&id);
        let p = path.clone();
        let tag = crate::blocking(move || -> std::io::Result<[u8; 16]> {
            let mut data = content;
            let tag = Aes256Gcm::new_from_slice(&key)
                .expect("a 32-byte key")
                .encrypt_inout_detached(&Nonce::from(iv), b"", data.as_mut_slice().into())
                .map_err(|_| std::io::Error::other("encryption failed"))?;
            let d = dir();
            std::fs::create_dir_all(&d)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
                let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700));
                use std::io::Write;
                std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&p)?.write_all(&data)?;
            }
            #[cfg(not(unix))]
            std::fs::write(&p, &data)?;
            Ok(tag.into())
        })
        .await?
        .map_err(|e| Error::Stopped(format!("the attachment could not be kept: {e}")))?;
        let filename = if filename.is_empty() { "attachment".to_string() } else { filename.to_string() };
        let content_type = if content_type.is_empty() { "application/octet-stream".to_string() } else { content_type.to_string() };
        let info = UploadInfo { id: id.clone(), filename: filename.clone(), content_type: content_type.clone(), size };
        let mut files = self.uploads.files.lock().unwrap_or_else(|p| p.into_inner());
        // two uploads finishing at once can't pass the quota together
        if files.values().map(|u| u.size).sum::<usize>() + size > max_staged_bytes() {
            drop(files);
            let _ = std::fs::remove_file(&path);
            return Err(quota());
        }
        files.insert(id, Upload { filename, content_type, size, path, created: SystemTime::now(), key, iv, tag });
        Ok(info)
    }

    /// An upload's name, type and content; None when it's gone (or was never there).
    pub async fn upload(&self, id: &str) -> Result<Option<(UploadInfo, Vec<u8>)>, Error> {
        let found = {
            let files = self.uploads.files.lock().unwrap_or_else(|p| p.into_inner());
            files.get(id).map(|u| (UploadInfo { id: id.to_string(), filename: u.filename.clone(), content_type: u.content_type.clone(), size: u.size }, u.path.clone(), u.key, u.iv, u.tag))
        };
        let Some((info, path, key, iv, tag)) = found else { return Ok(None) };
        let content = crate::blocking(move || -> Option<Vec<u8>> {
            let mut data = std::fs::read(&path).ok()?;
            Aes256Gcm::new_from_slice(&key)
                .expect("a 32-byte key")
                .decrypt_inout_detached(&Nonce::from(iv), b"", data.as_mut_slice().into(), &Tag::from(tag))
                .ok()?;
            Some(data)
        })
        .await?;
        Ok(content.map(|c| (info, c)))
    }

    pub fn drop_upload(&self, id: &str) {
        if let Some(u) = self.uploads.files.lock().unwrap_or_else(|p| p.into_inner()).remove(id) {
            let _ = std::fs::remove_file(u.path);
        }
    }

    /// Forgets uploads older than a day, and files left by an earlier run (from the background cycle, hourly).
    pub(crate) fn sweep_uploads(&self) {
        let mut files = self.uploads.files.lock().unwrap_or_else(|p| p.into_inner());
        files.retain(|_, u| {
            let keep = u.created.elapsed().map(|e| e < TTL).unwrap_or(true);
            if !keep {
                let _ = std::fs::remove_file(&u.path);
            }
            keep
        });
        if let Ok(entries) = std::fs::read_dir(dir()) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a > TTL);
                if !files.contains_key(&name) && old {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
}
