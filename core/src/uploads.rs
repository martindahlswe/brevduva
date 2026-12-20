//! Attachments waiting to be sent (NCMail's uploads.ts): uploaded once, as they are added, and referenced by id when a
//! draft is saved or a message is sent, so autosaving never uploads them again.
//!  - kept in a folder of their own (`BREVDUVA_UPLOAD_DIR`, else `brevduva-uploads-<user id>` in the system's temp
//!    folder), removed after a day. On Linux the temp folder is shared by every user, so the folder is used (and swept)
//!    only when it is a real folder of this user's that only they can open: see [`ready`]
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
    std::env::var_os("BREVDUVA_UPLOAD_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join(default_name()))
}

/// One name per user, so two people on one computer don't share (or block) a folder.
#[cfg(unix)]
fn default_name() -> String {
    // SAFETY: geteuid has no preconditions and can't fail.
    format!("brevduva-uploads-{}", unsafe { libc::geteuid() })
}

#[cfg(not(unix))]
fn default_name() -> String {
    "brevduva-uploads".into()
}

/// Makes the folder if it isn't there, and says whether it may be used: on unix only a real folder (not a link to
/// one) owned by this user, which no one else can open. In a shared temp folder anyone may have made that name first,
/// as a folder of their own (where they could swap or remove what is kept) or as a link to one of this user's folders
/// (which the hourly sweep would then empty). A folder of this user's that others can open is closed to them first.
#[cfg(unix)]
pub(crate) fn ready(d: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    if let Some(parent) = d.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::DirBuilder::new().mode(0o700).create(d) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let refused = || std::io::Error::other(format!("the folder {} is not yours alone", d.display()));
    let meta = std::fs::symlink_metadata(d)?;
    // SAFETY: geteuid has no preconditions and can't fail.
    if !meta.file_type().is_dir() || meta.uid() != unsafe { libc::geteuid() } {
        return Err(refused());
    }
    if meta.mode() & 0o077 != 0 {
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700))?;
        if std::fs::symlink_metadata(d)?.mode() & 0o077 != 0 {
            return Err(refused());
        }
    }
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn ready(d: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(d)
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
    pub async fn stage_upload(
        &self,
        filename: &str,
        content_type: &str,
        content: Vec<u8>,
    ) -> Result<UploadInfo, Error> {
        if content.len() > MAX_FILE_BYTES {
            return Err(Error::Refused(
                Refusal::TooLarge,
                format!("Files can be at most {} MB", MAX_FILE_BYTES / 1024 / 1024),
            ));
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
            ready(&dir())?;
            #[cfg(unix)]
            {
                use std::io::Write;
                use std::os::unix::fs::OpenOptionsExt;
                std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&p)?.write_all(&data)?;
            }
            #[cfg(not(unix))]
            std::fs::write(&p, &data)?;
            Ok(tag.into())
        })
        .await?
        .map_err(|e| Error::Stopped(format!("the attachment could not be kept: {e}")))?;
        let filename = if filename.is_empty() { "attachment".to_string() } else { filename.to_string() };
        let content_type =
            if content_type.is_empty() { "application/octet-stream".to_string() } else { content_type.to_string() };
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
            files.get(id).map(|u| {
                (
                    UploadInfo {
                        id: id.to_string(),
                        filename: u.filename.clone(),
                        content_type: u.content_type.clone(),
                        size: u.size,
                    },
                    u.path.clone(),
                    u.key,
                    u.iv,
                    u.tag,
                )
            })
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
        self.sweep_in(&dir());
    }

    fn sweep_in(&self, d: &std::path::Path) {
        let mut files = self.uploads.files.lock().unwrap_or_else(|p| p.into_inner());
        files.retain(|_, u| {
            let keep = u.created.elapsed().map(|e| e < TTL).unwrap_or(true);
            if !keep {
                let _ = std::fs::remove_file(&u.path);
            }
            keep
        });
        // never in a folder that isn't this user's own: it could be anyone's, or a link to another of theirs
        if ready(d).is_err() {
            return;
        }
        if let Ok(entries) = std::fs::read_dir(d) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let old = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|a| a > TTL);
                if !files.contains_key(&name) && old {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    fn mode(p: &Path) -> u32 {
        std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o777
    }

    fn old_file(p: &Path) {
        let f = std::fs::File::create(p).unwrap();
        f.set_modified(SystemTime::now() - TTL - Duration::from_secs(60)).unwrap();
    }

    #[test]
    fn the_upload_folder_is_made_for_this_user_only() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("brevduva-uploads-test");
        ready(&d).unwrap();
        assert_eq!(mode(&d), 0o700);
        // one of this user's that others can open is closed to them
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        ready(&d).unwrap();
        assert_eq!(mode(&d), 0o700);
    }

    #[test]
    fn a_link_or_someone_elses_folder_is_refused() {
        let t = tempfile::tempdir().unwrap();
        let target = t.path().join("documents");
        std::fs::create_dir(&target).unwrap();
        let link = t.path().join("brevduva-uploads-test");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(ready(&link).is_err());
        let file = t.path().join("a-file");
        std::fs::write(&file, b"").unwrap();
        assert!(ready(&file).is_err());
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } != 0 {
            assert!(ready(Path::new("/")).is_err(), "the root folder is root's, not this user's");
        }
    }

    #[tokio::test]
    async fn the_sweep_leaves_a_folder_that_is_not_this_users_own_alone() {
        let data = tempfile::tempdir().unwrap();
        let core = Core::open(data.path(), [7; 32]).await.unwrap();
        let t = tempfile::tempdir().unwrap();
        let target = t.path().join("documents");
        std::fs::create_dir(&target).unwrap();
        old_file(&target.join("report.pdf"));
        let link = t.path().join("brevduva-uploads-test");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        core.sweep_in(&link);
        assert!(target.join("report.pdf").exists(), "nothing is removed through a link");

        // its own folder is swept as before
        let own = t.path().join("own");
        ready(&own).unwrap();
        old_file(&own.join("left-over"));
        core.sweep_in(&own);
        assert!(!own.join("left-over").exists());
    }
}
