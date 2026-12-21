//! Search by meaning (smart features): each message's meaning as a few hundred numbers, made on this computer by a
//! small embedding model (Qwen3 Embedding 0.6B, downloaded only when the user presses Download), so a search finds mail
//! about what was asked for without the same words ("the heating at the summer house" finds "heat pump … cottage").
//!
//! - Off until turned on, and only with the smart features on; off again deletes every vector (`meaning` table).
//! - The index is made in the background, newest mail first, a small batch at a time, and each batch waits for the
//!   model's turn, so an answer asked for meanwhile goes first. Junk and Trash are left out.
//! - A message is read as its subject, its sender and the start of its own words (from the local text index, "Search
//!   inside messages", when the account has it on; else the subject and sender only).
//! - A search compares the question's numbers with the account's messages' and gives the closest few above a floor.
//!   It's another way to search: the word search stays as it is.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use brevduva_llm::Model;
use serde_json::{Value, json};

use super::{Loaded, lock, models, prompts, refuse};
use crate::search::{HIT_COLUMNS, Hit, hit_of};
use crate::store::rusqlite::{self, params};
use crate::threads::READABLE;
use crate::{Core, Error, Refusal};

/// The embedding model on the list (models.rs).
pub const EMBED_MODEL: &str = "qwen3-embedding-0.6b";
/// On or off (and the smart features on).
const SETTING: &str = "smart_meaning";
/// How many numbers are kept of each vector (the model keeps its meaning in the first ones).
pub const DIMS: usize = 512;
/// Messages read in one go (one turn of the model).
const BATCH: i64 = 16;
/// A run of the indexer stops after this long; the next tick goes on.
const SLICE: Duration = Duration::from_secs(90);
/// A pause between batches.
const PAUSE: Duration = Duration::from_millis(200);
/// How much of a message's own words is read (characters).
const TEXT_CHARS: usize = 1_200;
/// Matches closer than this may be shown (cosine similarity; with Qwen3 Embedding 0.6B, a message about the question
/// scores about 0.43–0.65 and one about something else 0.2–0.43).
pub const MIN_SCORE: f32 = 0.40;
/// …and only those this close to the best one (what scores are high depends on the question). Tuned on the live
/// test's 11 messages and 9 questions: at 0.08, three messages about something else were shown (a budget mail for
/// "christmas party venue" 0.073 under the best, and for "dentist appointment" 0.078 under); at 0.06 one is (a heat
/// pump quote for "electricity costs", which does speak of cost), and one right second match is missed (0.072 under).
pub const NEAR_BEST: f32 = 0.06;
/// The most matches a search gives.
pub const MAX_HITS: usize = 10;
/// The embedding model is let go after this long unused.
const IDLE: Duration = Duration::from_secs(5 * 60);
/// What the question is asked as (Qwen3 Embedding reads a question with an instruction; the mail without).
const QUERY: &str = "Instruct: Given a question about the user's email, find the emails it is about\nQuery: ";

/// What one turn reads: messages from this time on (ms), in at most this many batches. Plugged in: all of it, for as
/// long as a turn lasts; on the battery: one batch of the last two days' mail, the older mail waiting for the charger.
pub fn reading_window(battery: bool, now_ms: i64) -> (i64, usize) {
    if battery { (now_ms - 2 * 86_400_000, 1) } else { (0, usize::MAX) }
}

fn scope() -> String {
    format!("f.selectable and (f.special_use is null or f.special_use not in ('\\Trash', '\\Junk')) and {READABLE}")
}

/// A vector as stored: its scale (f32, little-endian) and each number as a signed byte of it.
pub fn pack(v: &[f32]) -> Vec<u8> {
    let top = v.iter().fold(0f32, |m, x| m.max(x.abs()));
    if v.is_empty() || top == 0.0 {
        return Vec::new();
    }
    let scale = top / 127.0;
    let mut out = Vec::with_capacity(4 + v.len());
    out.extend(scale.to_le_bytes());
    out.extend(v.iter().map(|x| (x / scale).round().clamp(-127.0, 127.0) as i8 as u8));
    out
}

/// How close a stored vector is to a question's (both of length 1: their cosine); `None` for an empty or bad one.
pub fn similarity(query: &[f32], stored: &[u8]) -> Option<f32> {
    let (scale, nums) = stored.split_at_checked(4)?;
    if nums.len() != query.len() || nums.is_empty() {
        return None;
    }
    let scale = f32::from_le_bytes(scale.try_into().ok()?);
    let dot: f32 = nums.iter().zip(query).map(|(b, q)| (*b as i8) as f32 * q).sum();
    Some(dot * scale)
}

/// The closest few above the floor and within `near` of the best one, closest first.
pub fn closest(query: &[f32], rows: &[(i64, Vec<u8>)], floor: f32, near: f32, max: usize) -> Vec<(i64, f32)> {
    let mut scored: Vec<(i64, f32)> =
        rows.iter().filter_map(|(id, v)| similarity(query, v).map(|s| (*id, s))).filter(|(_, s)| *s >= floor).collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(b.0.cmp(&a.0)));
    if let Some(best) = scored.first().map(|b| b.1) {
        scored.retain(|(_, s)| *s >= best - near);
    }
    scored.truncate(max);
    scored
}

/// A message as the model reads it.
pub fn message_text(subject: &str, from: &str, body: &str) -> String {
    let own = prompts::clip(prompts::own_words(body).trim(), TEXT_CHARS);
    let mut t = format!("Subject: {}\nFrom: {}", subject.trim(), from.trim());
    if !own.is_empty() {
        t.push_str("\n\n");
        t.push_str(&own);
    }
    t
}

/// The question's own words: the search's operators ("from:anna", "-word", "is:unread") left out.
pub fn plain_question(q: &str) -> String {
    q.split_whitespace()
        .filter(|w| !w.starts_with('-') && !w.contains(':'))
        .map(|w| w.trim_matches('"'))
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

impl Core {
    fn embed_path(&self) -> std::path::PathBuf {
        let m = models::find(EMBED_MODEL).expect("the embedding model is on the list");
        self.models_dir().join(m.file)
    }

    /// Whether search by meaning is on (it needs the smart features on and its model downloaded to work).
    pub(crate) async fn meaning_on(&self) -> Result<bool, Error> {
        Ok(self.smart_on().await? && self.setting(SETTING).await?.as_deref() == Some("1"))
    }

    async fn meaning_ready(&self) -> Result<bool, Error> {
        Ok(self.meaning_on().await? && self.embed_path().is_file())
    }

    /// The embedding model, loaded if it isn't (off the async threads); let go after [`IDLE`] unused.
    async fn embedder(&self) -> Result<Arc<Model>, Error> {
        let path = self.embed_path();
        let n = self.smart().embed_uses.fetch_add(1, Ordering::SeqCst) + 1;
        let smart = self.smart().clone();
        tokio::spawn(async move {
            tokio::time::sleep(IDLE).await;
            if smart.embed_uses.load(Ordering::SeqCst) == n {
                lock(&smart.embedder).take();
            }
        });
        if let Some(l) = lock(&self.smart().embedder).as_ref() {
            return Ok(l.model.clone());
        }
        let p = path.clone();
        let model = crate::blocking(move || Model::load(&p))
            .await?
            .map_err(|e| refuse(Refusal::Unavailable, &format!("The search model could not be loaded: {e}")))?;
        let model = Arc::new(model);
        *lock(&self.smart().embedder) = Some(Loaded { path, model: model.clone() });
        Ok(model)
    }

    /// `GET /api/smart/meaning`: on or off, the model downloaded or not, and how much of the mail is read.
    pub async fn meaning_status(&self) -> Result<Value, Error> {
        let on = self.meaning_on().await?;
        let s = scope();
        let (total, done): (i64, i64) = self
            .read(move |c| {
                c.query_row(
                    &format!(
                        "select count(*), count(v.message_id) from messages m join folders f on f.id = m.folder_id
                         left join meaning v on v.message_id = m.id where {s}"
                    ),
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
            })
            .await?;
        Ok(json!({
            "enabled": on,
            "model": EMBED_MODEL,
            "downloaded": self.embed_path().is_file(),
            "indexed": done,
            "total": total,
            "running": self.smart().meaning_running.load(Ordering::SeqCst),
            // the older mail waits for the charger
            "onBattery": crate::power::on_battery(),
        }))
    }

    /// `PATCH /api/smart/meaning`: turns search by meaning on (`enabled`; the smart features must be on) or off (every
    /// vector is deleted, and the model let go).
    pub async fn set_meaning(&self, input: Value) -> Result<Value, Error> {
        let mut i = crate::compose::In::new(&input);
        let enabled = i.bool("enabled");
        i.done()?;
        match enabled {
            Some(true) => {
                if !self.smart_on().await? {
                    return Err(refuse(Refusal::Forbidden, "Turn on smart features first."));
                }
                self.set_setting(SETTING, Some("1")).await?;
            }
            Some(false) => {
                self.set_setting(SETTING, None).await?;
                self.smart().meaning_stop.store(true, Ordering::SeqCst);
                // the batch being read finishes first (it holds the model's turn)
                let _turn = self.smart().turn.lock().await;
                lock(&self.smart().embedder).take();
                self.read(|c| c.execute("delete from meaning", [])).await?;
            }
            None => {}
        }
        self.meaning_status().await
    }

    /// Reads the next messages into the index, for a while (from the background, every half minute or so).
    pub async fn meaning_tick(&self) {
        if !self.meaning_ready().await.unwrap_or(false) || !self.cpu_ok() {
            return;
        }
        if self.smart().meaning_running.swap(true, Ordering::SeqCst) {
            return;
        }
        self.smart().meaning_stop.store(false, Ordering::SeqCst);
        let started = Instant::now();
        let mut read = 0usize;
        // on the battery: only the new mail (a batch of the last two days), the older mail when it's plugged in
        let (since, most) = reading_window(crate::power::on_battery(), brevduva_time::now_ms());
        let r: Result<(), Error> = async {
            let mut batches = 0;
            while started.elapsed() < SLICE && batches < most {
                batches += 1;
                let s = scope();
                let rows: Vec<(i64, String, String, String, Option<String>)> = self
                    .read(move |c| {
                        let mut st = c.prepare(&format!(
                            "select m.id, m.subject, m.from_name, m.from_addr, (select t.text from message_text t where t.rowid = m.id)
                             from messages m join folders f on f.id = m.folder_id left join meaning v on v.message_id = m.id
                             where v.message_id is null and {s} and m.date >= ?2 order by m.date desc, m.id desc limit ?1"
                        ))?;
                        st.query_map([BATCH, since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect()
                    })
                    .await?;
                if rows.is_empty() {
                    break;
                }
                // the model's turn: an answer asked for meanwhile goes first
                let _turn = self.smart().turn.lock().await;
                if !self.meaning_ready().await? || self.smart().meaning_stop.load(Ordering::SeqCst) {
                    break;
                }
                let model = self.embedder().await?;
                let texts: Vec<String> = rows
                    .iter()
                    .map(|(_, subject, name, addr, body)| {
                        let from = if name.is_empty() { addr.clone() } else { format!("{name} <{addr}>") };
                        message_text(subject, &from, body.as_deref().unwrap_or(""))
                    })
                    .collect();
                let smart = self.smart().clone();
                let vecs = crate::blocking(move || {
                    let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
                    model.embed(&refs, DIMS, &smart.meaning_stop)
                })
                .await?
                .map_err(|e| refuse(Refusal::Unavailable, &format!("The search model stopped: {e}")))?;
                let model_id = EMBED_MODEL.to_string();
                let packed: Vec<(i64, Vec<u8>)> = rows.iter().zip(vecs).map(|(r, v)| (r.0, pack(&v))).collect();
                read += packed.len();
                self.read(move |c| {
                    let tx = c.unchecked_transaction()?;
                    for (id, v) in &packed {
                        // (a message gone meanwhile is left out: its row would have nothing to belong to)
                        tx.execute(
                            "insert or replace into meaning (message_id, model, vec) select ?1, ?2, ?3 where exists (select 1 from messages where id = ?1)",
                            params![id, model_id, v],
                        )?;
                    }
                    tx.commit()
                })
                .await?;
                drop(_turn);
                tokio::time::sleep(PAUSE).await;
            }
            Ok(())
        }
        .await;
        self.smart().meaning_running.store(false, Ordering::SeqCst);
        match r {
            Err(e) => crate::note!("search by meaning: stopped after {read} messages: {e}"),
            Ok(()) if read > 0 => {
                crate::note!("search by meaning: read {read} messages in {:.1} s", started.elapsed().as_secs_f32())
            }
            Ok(()) => {}
        }
    }

    /// `GET /api/accounts/:id/search/meaning?q=`: the account's messages closest in meaning to the question, closest
    /// first, each with its `score`. `{ available: false }` when search by meaning is off or its model isn't there.
    pub async fn search_meaning(&self, account_id: &str, q: &str) -> Result<Value, Error> {
        let question = plain_question(q);
        if q.chars().count() > crate::search::MAX_SEARCH_CHARS {
            return Err(refuse(Refusal::BadInput, "The search is too long."));
        }
        if !self.meaning_ready().await? || question.is_empty() {
            return Ok(json!({ "available": false, "items": [] }));
        }
        let model = self.embedder().await?;
        let ask = format!("{QUERY}{question}");
        let never = AtomicBool::new(false);
        let qv = crate::blocking(move || model.embed(&[ask.as_str()], DIMS, &never))
            .await?
            .map_err(|e| refuse(Refusal::Unavailable, &format!("The search model stopped: {e}")))?
            .pop()
            .unwrap_or_default();
        if qv.is_empty() {
            return Ok(json!({ "available": true, "items": [] }));
        }
        let (acct, s) = (account_id.to_string(), scope());
        let rows: Vec<(i64, Vec<u8>)> = self
            .read(move |c| {
                let mut st = c.prepare(&format!(
                    "select v.message_id, v.vec from meaning v join messages m on m.id = v.message_id
                     join folders f on f.id = m.folder_id where f.account_id = ?1 and {s}"
                ))?;
                st.query_map([acct], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
            })
            .await?;
        let best = closest(&qv, &rows, MIN_SCORE, NEAR_BEST, MAX_HITS);
        let ids: Vec<i64> = best.iter().map(|b| b.0).collect();
        let hits: Vec<Hit> = self
            .read(move |c| {
                let mut out = Vec::new();
                let mut st = c.prepare(&format!(
                    "select {HIT_COLUMNS} from messages m join folders f on f.id = m.folder_id where m.id = ?1"
                ))?;
                for id in ids {
                    if let Some(h) = st.query_map([id], hit_of)?.next() {
                        out.push(h?);
                    }
                }
                Ok::<_, rusqlite::Error>(out)
            })
            .await?;
        let items: Vec<Value> = hits
            .into_iter()
            .zip(best)
            .map(|(h, (_, score))| {
                let mut v = serde_json::to_value(h).unwrap_or_default();
                v["score"] = json!((score * 100.0).round() / 100.0);
                v
            })
            .collect();
        Ok(json!({ "available": true, "items": items, "indexed": rows.len() }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(v: &[f32]) -> Vec<f32> {
        brevduva_llm::normalized(v, v.len())
    }

    #[test]
    fn a_stored_vector_keeps_its_direction() {
        let a = unit(&[0.3, -0.2, 0.9, 0.1]);
        let packed = pack(&a);
        assert_eq!(packed.len(), 4 + 4);
        let s = similarity(&a, &packed).unwrap();
        assert!((s - 1.0).abs() < 0.01, "{s}");
        let b = unit(&[-0.3, 0.2, -0.9, -0.1]);
        assert!((similarity(&b, &packed).unwrap() + 1.0).abs() < 0.01);
        assert!(pack(&[]).is_empty() && pack(&[0.0, 0.0]).is_empty());
        assert_eq!(similarity(&a, &[]), None);
        assert_eq!(similarity(&a[..3], &packed), None, "another length");
    }

    #[test]
    fn the_closest_above_the_floor_come_first() {
        let q = unit(&[1.0, 0.0, 0.0]);
        let rows = vec![
            (1, pack(&unit(&[0.9, 0.1, 0.0]))),
            (2, pack(&unit(&[0.0, 1.0, 0.0]))),
            (3, pack(&unit(&[1.0, 0.0, 0.05]))),
            (4, Vec::new()),
        ];
        let c = closest(&q, &rows, 0.5, 1.0, 10);
        assert_eq!(c.iter().map(|x| x.0).collect::<Vec<_>>(), [3, 1]);
        assert_eq!(closest(&q, &rows, 0.5, 1.0, 1).len(), 1);
        // only those near the best one
        assert_eq!(closest(&q, &rows, 0.5, 0.001, 10).iter().map(|x| x.0).collect::<Vec<_>>(), [3]);
    }

    #[test]
    fn a_message_is_read_as_its_subject_sender_and_own_words() {
        let t = message_text(" Quote ", "Erik <erik@x>", "Here is the quote.\n\nOn Mon, Anna wrote:\n> old text");
        assert!(t.starts_with("Subject: Quote\nFrom: Erik <erik@x>\n\nHere is the quote."), "{t}");
        assert!(!t.contains("old text"));
        assert_eq!(message_text("Hi", "a@x", ""), "Subject: Hi\nFrom: a@x");
    }

    #[test]
    fn the_question_without_the_search_s_operators() {
        assert_eq!(plain_question("heating at the cottage from:erik -newsletter is:unread"), "heating at the cottage");
        assert_eq!(plain_question(r#""heat pump" quote"#), "heat pump quote");
        assert_eq!(plain_question("from:anna"), "");
    }

    #[test]
    fn on_the_battery_only_the_new_mail_is_read() {
        let now = 10 * 86_400_000;
        assert_eq!(reading_window(false, now), (0, usize::MAX));
        assert_eq!(reading_window(true, now), (8 * 86_400_000, 1));
    }

    #[tokio::test]
    async fn off_until_turned_on_with_the_smart_features_and_off_forgets() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let e = core.set_meaning(json!({ "enabled": true })).await.unwrap_err();
        assert!(e.to_string().contains("smart features"), "{e}");
        assert_eq!(core.search_meaning("a", "heating").await.unwrap()["available"], false);
        core.set_smart(json!({ "enabled": true, "model": "qwen2.5-1.5b" })).await.unwrap();
        let s = core.set_meaning(json!({ "enabled": true })).await.unwrap();
        assert_eq!(s["enabled"], true);
        assert_eq!(s["downloaded"], false);
        // the model isn't downloaded: nothing is read, nothing searched
        core.meaning_tick().await;
        assert_eq!(core.search_meaning("a", "heating").await.unwrap()["available"], false);
        core.read(|c| {
            c.execute_batch(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc, smtp_host, smtp_port,
                   smtp_security, smtp_username, smtp_password_enc, created_at) values ('a', 'A', 'a@x', 'h', 1, 'none', 'u', 'p', 'h', 1, 'none', 'u', 'p', 0);
                 insert into folders (id, account_id, path, name, selectable) values (1, 'a', 'INBOX', 'Inbox', 1);
                 insert into messages (id, folder_id, uid, subject, date) values (1, 1, 1, 'Quote', 1);
                 insert into meaning (message_id, model, vec) values (1, 'qwen3-embedding-0.6b', x'00');",
            )
        })
        .await
        .unwrap();
        let s = core.meaning_status().await.unwrap();
        assert_eq!((s["indexed"].as_i64(), s["total"].as_i64()), (Some(1), Some(1)));
        assert!(s["onBattery"].is_boolean());
        // off: every vector gone
        let s = core.set_meaning(json!({ "enabled": false })).await.unwrap();
        assert_eq!((s["enabled"].as_bool(), s["indexed"].as_i64()), (Some(false), Some(0)));
        // and gone with its message
        core.read(|c| {
            c.execute_batch(
                "insert into meaning (message_id, model, vec) values (1, 'm', x'00'); delete from messages where id = 1;",
            )
        })
        .await
        .unwrap();
        let n: i64 = core.read(|c| c.query_row("select count(*) from meaning", [], |r| r.get(0))).await.unwrap();
        assert_eq!(n, 0);
    }

    /// With `BREVDUVA_TEST_EMBED` (the embedding model's GGUF file): a few made-up messages and questions, the scores
    /// printed (for setting [`MIN_SCORE`]) and the right message first for each question.
    #[test]
    #[ignore = "needs an embedding model file (BREVDUVA_TEST_EMBED)"]
    fn live_with_a_real_embedding_model() {
        let model =
            Model::load(std::path::Path::new(&std::env::var("BREVDUVA_TEST_EMBED").expect("BREVDUVA_TEST_EMBED")))
                .unwrap();
        let mails = [
            message_text(
                "Quote: heat pump, Storgatan 4",
                "Erik Holm",
                "Attached is our quote for the heat pump at your cottage: 148,500 SEK including installation.",
            ),
            message_text(
                "Budget 2027",
                "Anna Lind",
                "Could you send me the budget draft before Friday? The board meets on the 21st.",
            ),
            message_text(
                "Julfesten",
                "Bo Ek",
                "Kan du boka lokalen till julfesten den 19 december? Vi blir ungefär 30 personer.",
            ),
            message_text("Your parcel is on its way", "Shop", "Your order 1234 has shipped and arrives on Tuesday."),
            message_text(
                "Pannan i stugan",
                "Rörmokaren",
                "Vi kan byta pannan i sommarstugan i januari. Offerten kommer på måndag.",
            ),
            message_text(
                "Your electricity bill for November",
                "Kraft AB",
                "Your invoice of 1,245 SEK is due on 30 December.",
            ),
            message_text(
                "Påminnelse: tandläkartid",
                "Folktandvården",
                "Välkommen på undersökning tisdag 13 januari kl 08.40.",
            ),
            message_text(
                "Hiking this weekend?",
                "Lisa Ek",
                "Shall we walk the mountain trail on Saturday if the weather holds?",
            ),
            message_text(
                "Incident: website unavailable",
                "Ops",
                "The web server was down for 40 minutes last night. Root cause: full disk.",
            ),
            message_text("Nyhetsbrev december", "Bokhandeln", "Veckans boktips och julklappar för hela familjen."),
            message_text(
                "Re: Budget 2027",
                "Anna Lind",
                "Thanks for the draft. The board approved it with one change to travel costs.",
            ),
        ];
        let never = AtomicBool::new(false);
        let t = Instant::now();
        let refs: Vec<&str> = mails.iter().map(String::as_str).collect();
        let vecs = model.embed(&refs, DIMS, &never).unwrap();
        eprintln!("--- {} messages in {:.2} s", mails.len(), t.elapsed().as_secs_f32());
        let rows: Vec<(i64, Vec<u8>)> = vecs.iter().enumerate().map(|(i, v)| (i as i64, pack(v))).collect();
        // each question, and the messages that are about it (the rest are not)
        let cases: [(&str, &[i64]); 9] = [
            ("the heating at the summer house", &[0, 4]),
            ("christmas party venue", &[2]),
            ("when does my delivery come", &[3]),
            ("money plan for next year", &[1, 10]),
            ("electricity costs", &[5]),
            ("dentist appointment", &[6]),
            ("mountain walk with friends", &[7]),
            ("the site was offline", &[8]),
            ("book tips", &[9]),
        ];
        let (mut right, mut wrong, mut missed) = (0, 0, 0);
        for (q, about) in cases {
            let qv = model.embed(&[format!("{QUERY}{q}").as_str()], DIMS, &never).unwrap().pop().unwrap();
            let all = closest(&qv, &rows, -1.0, 2.0, 20);
            let shown = closest(&qv, &rows, MIN_SCORE, NEAR_BEST, MAX_HITS);
            eprintln!("{q:?}\n  shown: {shown:?}\n  all: {:?}", &all[..5]);
            assert!(about.contains(&all[0].0), "{q}: {all:?}");
            for (id, _) in &shown {
                if about.contains(id) { right += 1 } else { wrong += 1 }
            }
            missed += about.iter().filter(|a| !shown.iter().any(|(id, _)| id == *a)).count();
        }
        eprintln!("--- shown right {right}, wrong {wrong}, missed {missed}");
        assert!(wrong <= 1 && missed <= 1, "right {right}, wrong {wrong}, missed {missed}");
    }

    #[test]
    fn the_embedding_model_is_on_the_list_and_never_chosen_for_answers() {
        let m = models::find(EMBED_MODEL).unwrap();
        assert!(m.embeds);
        assert!(super::super::CATALOG.iter().filter(|m| m.embeds).count() == 1);
    }
}
