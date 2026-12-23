//! "Before this meeting": which mail a meeting's brief is made from. Ordinary rules, not the model: recent mail with
//! the meeting's people (yourself left out) whose subject shares a word with the meeting's name, the newest message of
//! each conversation. An event with no people: mail whose subject has the name's words.

use crate::store::rusqlite::{params_from_iter, types::Value};
use crate::threads::READABLE;
use crate::{Core, Error};

/// The most messages a brief is made from.
pub const MAX_PREP: usize = 4;
/// How far back the mail is looked for.
const PREP_DAYS: i64 = 90;
/// The most people looked for (a big meeting's first ones).
const MAX_PEOPLE: usize = 12;
/// Rows looked at before choosing.
const CANDIDATES: i64 = 400;
/// The most messages opened to find ones whose sender isn't doubtful.
const MAX_LOOKS: usize = 3 * MAX_PREP;

/// Words of a meeting's name that say nothing of what it's about.
const PLAIN: &[&str] = &[
    "the",
    "and",
    "for",
    "with",
    "about",
    "meeting",
    "call",
    "sync",
    "weekly",
    "daily",
    "monthly",
    "catch",
    "chat",
    "och",
    "med",
    "för",
    "om",
    "möte",
    "mötet",
    "möten",
    "samtal",
    "avstämning",
    "träff",
    "veckomöte",
    "inför",
    "re",
    "fwd",
    "sv",
    "vb",
    "aw",
];

/// The words of a meeting's name that tell what it's about: lower case, three letters or more (or with a digit, as
/// "Q1"), the plain meeting words left out.
pub fn name_words(title: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in title.to_lowercase().split(|c: char| !c.is_alphanumeric()) {
        let long = w.chars().count() >= 3 || (w.chars().count() == 2 && w.chars().any(|c| c.is_ascii_digit()));
        if long && !PLAIN.contains(&w) && !out.iter().any(|o| o == w) {
            out.push(w.to_string());
        }
    }
    out
}

/// How many of the name's words a subject has (whole words; "planning" also finds "planning-review").
pub fn shared_words(subject: &str, words: &[String]) -> usize {
    let s: Vec<String> = subject.to_lowercase().split(|c: char| !c.is_alphanumeric()).map(str::to_string).collect();
    words.iter().filter(|w| s.iter().any(|x| x == *w)).count()
}

/// A row looked at: id, its conversation, subject, when.
type Row = (i64, Option<i64>, String, i64);

/// The messages to choose from: the most that share a word come first, then the newest; one for each conversation;
/// with people, any shared word does; without, all of them must be there (or two, for a long name).
pub fn choose(rows: &[Row], words: &[String], with_people: bool) -> Vec<String> {
    if words.is_empty() {
        return Vec::new();
    }
    let need = if with_people { 1 } else { words.len().min(2) };
    let mut scored: Vec<(usize, &Row)> =
        rows.iter().map(|r| (shared_words(&r.2, words), r)).filter(|(n, _)| *n >= need).collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.3.cmp(&a.1.3)).then(b.1.0.cmp(&a.1.0)));
    let mut seen: Vec<i64> = Vec::new();
    let mut picked: Vec<&Row> = Vec::new();
    for (_, r) in scored {
        if let Some(t) = r.1 {
            if seen.contains(&t) {
                continue;
            }
            seen.push(t);
        }
        picked.push(r);
        if picked.len() == MAX_PREP {
            break;
        }
    }
    // oldest first, as a conversation is read
    picked.sort_by(|a, b| a.3.cmp(&b.3).then(a.0.cmp(&b.0)));
    picked.iter().map(|r| r.0.to_string()).collect()
}

/// The mail that may be about a meeting, to choose a brief's from.
#[derive(Debug, Clone, Default)]
pub struct MeetingMail {
    rows: Vec<Row>,
    words: Vec<String>,
    with_people: bool,
}

impl MeetingMail {
    /// The messages the brief is made from (ids, oldest first; none when nothing fits).
    pub fn chosen(&self) -> Vec<String> {
        choose(&self.rows, &self.words, self.with_people)
    }

    /// Takes a message out, so another one may be chosen.
    fn without(&mut self, id: &str) {
        self.rows.retain(|r| r.0.to_string() != id);
    }
}

impl Core {
    /// The messages a brief is made from, without the ones whose sender may be forged; the next ones that fit take
    /// their place.
    pub(crate) async fn sound_mail(&self, mut mail: MeetingMail) -> Result<Vec<String>, Error> {
        let mut sound: Vec<String> = Vec::new();
        let mut looks = 0;
        loop {
            let chosen = mail.chosen();
            let Some(id) = chosen.iter().find(|id| !sound.contains(id)) else { return Ok(chosen) };
            if looks == MAX_LOOKS {
                return Ok(chosen.into_iter().filter(|id| sound.contains(id)).collect());
            }
            looks += 1;
            if super::may_be_forged(&self.message(id).await?) {
                mail.without(id);
            } else {
                sound.push(id.clone());
            }
        }
    }

    /// The mail that may be about a meeting: recent, with its people or its name's words.
    pub(crate) async fn meeting_mail(&self, title: &str, people: &[String]) -> Result<MeetingMail, Error> {
        let words = name_words(title);
        if words.is_empty() {
            return Ok(MeetingMail::default());
        }
        let me = self.my_addresses(Vec::new()).await.unwrap_or_default();
        let people: Vec<String> = people
            .iter()
            .map(|p| p.trim().to_lowercase())
            .filter(|p| p.contains('@') && !me.contains(p))
            .fold(Vec::new(), |mut v, p| {
                if !v.contains(&p) {
                    v.push(p);
                }
                v
            })
            .into_iter()
            .take(MAX_PEOPLE)
            .collect();
        let with_people = !people.is_empty();
        let since = brevduva_time::now_ms() - PREP_DAYS * 86_400_000;
        let mut args: Vec<Value> = vec![Value::Integer(since)];
        let mut wh = vec![
            "m.date >= ?1".to_string(),
            READABLE.to_string(),
            "(f.special_use is null or f.special_use not in ('\\Trash', '\\Junk', '\\Drafts'))".to_string(),
        ];
        if people.is_empty() {
            // no people: subjects with one of the name's words, at least (choose wants more)
            let mut any = Vec::new();
            for word in words.iter().take(4) {
                args.push(Value::Text(format!("%{word}%")));
                any.push(format!("lower(m.subject) like ?{}", args.len()));
            }
            wh.push(format!("({})", any.join(" or ")));
        } else {
            let mut any = Vec::new();
            for p in &people {
                args.push(Value::Text(p.clone()));
                let n = args.len();
                any.push(format!(
                    "(lower(m.from_addr) = ?{n} or instr(lower(m.to_addrs), '\"' || ?{n} || '\"') > 0 or instr(lower(m.cc_addrs), '\"' || ?{n} || '\"') > 0)"
                ));
            }
            wh.push(format!("({})", any.join(" or ")));
        }
        let sql = format!(
            "select m.id, m.thread_id, m.subject, m.date from messages m join folders f on f.id = m.folder_id
             where {} order by m.date desc, m.id desc limit {CANDIDATES}",
            wh.join(" and ")
        );
        let rows: Vec<Row> = self
            .read(move |c| {
                let mut st = c.prepare(&sql)?;
                st.query_map(params_from_iter(args), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect()
            })
            .await?;
        Ok(MeetingMail { rows, words, with_people })
    }
}

/// The brief's lines that come from the mail: each has a word of four letters or more that the mail has too (a line
/// with none is the model's own).
pub fn fit_prep(lines: Vec<String>, mail_words: &str) -> Vec<String> {
    lines.into_iter().filter(|l| super::line_fits(l, mail_words)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(t: &str) -> Vec<String> {
        name_words(t)
    }

    #[test]
    fn a_meeting_s_name_gives_the_words_that_say_what_it_is_about() {
        assert_eq!(w("Q1 planning review"), ["q1", "planning", "review"]);
        assert_eq!(w("Möte om budget 2027"), ["budget", "2027"]);
        assert_eq!(w("Weekly sync"), Vec::<String>::new());
        assert_eq!(w("Heat pump: heat pump"), ["heat", "pump"]);
    }

    #[test]
    fn a_subject_shares_whole_words_only() {
        let words = w("Q1 planning review");
        assert_eq!(shared_words("Planning review next week?", &words), 2);
        assert_eq!(shared_words("Re: Q1-plan", &words), 1);
        assert_eq!(shared_words("Replanning the garden", &words), 0);
    }

    #[test]
    fn the_mail_chosen_shares_words_one_per_conversation_oldest_first() {
        let words = w("Q1 planning review");
        let rows: Vec<Row> = vec![
            (1, Some(10), "Planning review next week?".into(), 100),
            (2, Some(10), "Re: Planning review next week?".into(), 300),
            (3, Some(20), "Lunch on Friday".into(), 400),
            (4, Some(30), "Q1 figures".into(), 200),
            (5, None, "Q1 planning review: agenda".into(), 50),
        ];
        // 5 shares three words, 2 (the newest of its conversation) two, 4 one; 3 shares none
        assert_eq!(choose(&rows, &words, true), ["5", "4", "2"]);
        // without people, two words at least
        assert_eq!(choose(&rows, &words, false), ["5", "2"]);
        assert!(choose(&rows, &[], true).is_empty());
    }

    #[test]
    fn at_most_four_messages() {
        let words = w("Budget");
        let rows: Vec<Row> = (1..=9).map(|i| (i, Some(i), format!("Budget {i}"), i)).collect();
        assert_eq!(choose(&rows, &words, true), ["6", "7", "8", "9"]);
    }

    #[test]
    fn a_line_the_mail_says_nothing_of_is_left_out() {
        let mail = "sara wants to go through the q1 plan. erik: bring the heating numbers.";
        let lines = vec!["Erik brings the heating numbers.".to_string(), "Prepare a great attitude.".to_string()];
        assert_eq!(fit_prep(lines, mail), ["Erik brings the heating numbers."]);
    }

    #[tokio::test]
    async fn finds_the_mail_with_the_meeting_s_people_about_it() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path(), [7; 32]).await.unwrap();
        let now = brevduva_time::now_ms();
        core.read(move |c| {
            c.execute(
                "insert into accounts (id, name, email, imap_host, imap_port, imap_security, imap_username, imap_password_enc, smtp_host, smtp_port,
                   smtp_security, smtp_username, smtp_password_enc, created_at) values ('a', 'A', 'me@x.test', 'h', 1, 'none', 'u', 'p', 'h', 1, 'none', 'u', 'p', 0)",
                [],
            )?;
            c.execute_batch(
                "insert into folders (id, account_id, path, name, special_use) values (1, 'a', 'INBOX', 'Inbox', '\\Inbox');
                 insert into folders (id, account_id, path, name, special_use) values (2, 'a', 'Trash', 'Trash', '\\Trash');",
            )?;
            let add = |id: i64, folder: i64, subject: &str, from: &str, to: &str, age_days: i64| {
                c.execute(
                    "insert into messages (id, folder_id, uid, subject, from_addr, to_addrs, date) values (?1, ?2, ?1, ?3, ?4, ?5, ?6)",
                    crate::store::rusqlite::params![id, folder, subject, from, to, now - age_days * 86_400_000],
                )
            };
            add(1, 1, "Planning review next week?", "sara@x.test", r#"[{"name":"","address":"me@x.test"}]"#, 3)?;
            add(2, 1, "Quote: heat pump", "erik@x.test", r#"[{"name":"","address":"me@x.test"}]"#, 5)?;
            add(3, 1, "Q1 numbers", "me@x.test", r#"[{"name":"Erik","address":"Erik@x.test"}]"#, 6)?;
            add(4, 1, "Q1 planning", "olle@x.test", "[]", 2)?; // not one of the meeting's people
            add(5, 2, "Q1 planning review", "sara@x.test", "[]", 1)?; // in the trash
            add(6, 1, "Q1 planning, last year", "sara@x.test", "[]", 400)?; // too old
            Ok(())
        })
        .await
        .unwrap();
        let people = ["Sara@x.test".to_string(), "erik@x.test".to_string(), "me@x.test".to_string()];
        assert_eq!(core.meeting_mail("Q1 planning review", &people).await.unwrap().chosen(), ["3", "1"]);
        // no people: the subjects with the name's words
        assert_eq!(core.meeting_mail("Q1 planning review", &[]).await.unwrap().chosen(), ["1", "4"]);
        // a name that says nothing: no mail
        assert!(core.meeting_mail("Weekly sync", &people).await.unwrap().chosen().is_empty());
    }
}
