//! "Before this meeting": the files in your Nextcloud whose names share words with a meeting's name, found with
//! Nextcloud's own search (the unified search's "files" provider), not the model. Shown under the meeting's mail.

use serde_json::{Value, json};

use crate::nextcloud::text;
use crate::smart::prep::{name_words, shared_words};
use crate::{Core, Error};

/// The most files shown.
const MAX_FILES: usize = 3;
/// The name's words searched for (the longest ones: they say most).
const MAX_TERMS: usize = 2;
/// What each search brings back.
const PER_SEARCH: usize = 10;

/// The files to show of what the searches found: those whose names have the meeting's words (both of them, of a name
/// with two or more), most words first, each once.
pub fn choose_files(found: &[Value], words: &[String]) -> Vec<Value> {
    let need = words.len().min(2);
    let mut seen: Vec<String> = Vec::new();
    let mut scored: Vec<(usize, Value)> = Vec::new();
    for e in found {
        let title = e["title"].as_str().unwrap_or("").trim();
        let url = e["resourceUrl"].as_str().unwrap_or("");
        if title.is_empty()
            || !(url.starts_with("https://") || url.starts_with("http://"))
            || seen.iter().any(|s| s == url)
        {
            continue;
        }
        seen.push(url.to_string());
        // "Q1-plan_v2.xlsx" has the words "q1", "plan", "v2", "xlsx"
        let n = shared_words(title, words);
        if need == 0 || n < need {
            continue;
        }
        let path = e["attributes"]["path"].as_str().map(str::to_string).unwrap_or_default();
        scored.push((
            n,
            json!({ "name": title, "path": path, "url": url, "where": e["subline"].as_str().unwrap_or("") }),
        ));
    }
    scored.sort_by_key(|x| std::cmp::Reverse(x.0));
    scored.into_iter().map(|x| x.1).take(MAX_FILES).collect()
}

impl Core {
    /// `GET /api/nextcloud/meeting-files?title=`: files in the main Nextcloud named like the meeting. Without a
    /// Nextcloud, none.
    pub async fn nextcloud_meeting_files(&self, title: Option<&str>) -> Result<Value, Error> {
        let title = title.unwrap_or("").trim();
        let mut words = name_words(title);
        let Some(l) = self.nc_link().await? else { return Ok(json!({ "connected": false, "files": [] })) };
        if words.is_empty() || title.chars().count() > 300 {
            return Ok(json!({ "connected": true, "files": [] }));
        }
        // the longest words, searched for one at a time (Nextcloud looks for the whole term in a name)
        let mut terms = words.clone();
        terms.sort_by_key(|w| std::cmp::Reverse(w.chars().count()));
        terms.truncate(MAX_TERMS);
        let mut found = Vec::new();
        for term in terms {
            let path =
                format!("/ocs/v2.php/search/providers/files/search?term={}&limit={PER_SEARCH}", text::enc(&term));
            let data = self.ocs(&l, "GET", &path, None).await?;
            found.extend(data["entries"].as_array().cloned().unwrap_or_default());
        }
        words.truncate(8);
        Ok(json!({ "connected": true, "files": choose_files(&found, &words) }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn entry(title: &str, url: &str) -> Value {
        json!({ "title": title, "subline": "in Documents", "resourceUrl": url, "attributes": { "fileId": "1", "path": format!("/Documents/{title}") } })
    }

    #[test]
    fn files_named_like_the_meeting_most_words_first() {
        let words = name_words("Q1 planning review");
        let found = [
            entry("Q1-planning.xlsx", "https://nc.example.test/f/1"),
            entry("Q1 planning review notes.md", "https://nc.example.test/f/2"),
            entry("Q1 holiday.jpg", "https://nc.example.test/f/3"),
            entry("Q1 planning review notes.md", "https://nc.example.test/f/2"),
            entry("Planning.pdf", "javascript:alert(1)"),
        ];
        let chosen = choose_files(&found, &words);
        let names: Vec<&str> = chosen.iter().map(|f| f["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            ["Q1 planning review notes.md", "Q1-planning.xlsx"],
            "two words needed; once each; web links only"
        );
        assert_eq!(chosen[0]["path"], "/Documents/Q1 planning review notes.md");
        assert!(choose_files(&found, &[]).is_empty());
    }

    /// A Nextcloud whose file search finds two files for "planning" and none for anything else.
    async fn nextcloud() -> (String, Arc<Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (log, b) = (asked.clone(), base.clone());
        tokio::spawn(async move {
            while let Ok((mut tcp, _)) = listener.accept().await {
                let (log, b) = (log.clone(), b.clone());
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = tcp.read(&mut buf).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let target = head.split(' ').nth(1).unwrap_or("").to_string();
                    log.lock().unwrap().push(target.clone());
                    let entries = if target.contains("term=planning") {
                        json!([
                            entry("Q1 planning.xlsx", &format!("{b}/f/1")),
                            entry("Planning 2025.pdf", &format!("{b}/f/2"))
                        ])
                    } else {
                        json!([])
                    };
                    let out = json!({ "ocs": { "meta": { "status": "ok", "statuscode": 200 }, "data": { "name": "Files", "entries": entries } } }).to_string();
                    let answer = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
                        out.len()
                    );
                    let _ = tcp.write_all(answer.as_bytes()).await;
                });
            }
        });
        (base, asked)
    }

    #[tokio::test]
    async fn the_meeting_s_files_are_searched_by_its_longest_words() {
        use crate::store::rusqlite::params;
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        assert_eq!(
            core.nextcloud_meeting_files(Some("Q1 planning")).await.unwrap(),
            json!({ "connected": false, "files": [] })
        );
        let (base, asked) = nextcloud().await;
        core.set_setting(crate::settings::NEXTCLOUD_URL, Some(&base)).await.unwrap();
        let (b, enc) = (base.clone(), core.secrets.seal("app-pw").unwrap());
        core.read(move |c| {
            c.execute(
                "insert into nextcloud_links (id, base_url, username, password_enc) values (?1, ?1, 'me', ?2)",
                params![b, enc],
            )
        })
        .await
        .unwrap();
        let r = core.nextcloud_meeting_files(Some("Q1 planning meeting")).await.unwrap();
        assert_eq!(r["files"].as_array().unwrap().len(), 1, "{r}");
        assert_eq!(r["files"][0]["name"], "Q1 planning.xlsx");
        let asked = asked.lock().unwrap().clone();
        assert_eq!(asked.len(), 2, "{asked:?}");
        assert!(asked[0].starts_with("/ocs/v2.php/search/providers/files/search?term=planning&limit=10"), "{asked:?}");
        // nothing to search for
        assert_eq!(core.nextcloud_meeting_files(Some("Weekly meeting")).await.unwrap()["files"], json!([]));
    }
}
