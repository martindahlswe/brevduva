//! The desktop app's own words (its menus, the tray, notifications and their buttons, dialogs) in the language the page
//! speaks: Settings → Language in the page (ui/src/i18n.ts), sent with `set_language` whenever it changes and kept in
//! config.json, so the next start has the menus in it before the page is up. English is written in the code; `tr` gives
//! its Swedish. Words the system itself names (the macOS app menu's Services, the Edit menu's standard items on a Mac
//! in English) may stay the system's.

use std::sync::atomic::{AtomicBool, Ordering};

static SWEDISH: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
thread_local! {
    /// Tests: this thread's language, so a test in Swedish never changes another's.
    static ON_THIS_THREAD: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether the app speaks Swedish now.
pub fn swedish() -> bool {
    #[cfg(test)]
    if let Some(on) = ON_THIS_THREAD.with(|c| c.get()) {
        return on;
    }
    SWEDISH.load(Ordering::Relaxed)
}

/// Speak Swedish (true) or English; whether that changed anything.
pub fn set_swedish(on: bool) -> bool {
    SWEDISH.swap(on, Ordering::Relaxed) != on
}

/// The language as the page names it ("sv", "en"), as kept in config.json.
pub fn is_swedish(code: &str) -> bool {
    code == "sv"
}

/// The text in the language now: the English as written, or its Swedish (the English when there is none).
pub fn tr(en: &'static str) -> &'static str {
    if swedish() {
        sv(en).unwrap_or(en)
    } else {
        en
    }
}

/// As `tr`, with `{0}`, `{1}`… filled in.
pub fn trf(en: &'static str, args: &[&str]) -> String {
    fill(tr(en), args)
}

/// In one pass over `s`: a value that itself contains "{1}" is not filled again.
fn fill(s: &str, args: &[&str]) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let arg = after
            .find('}')
            .and_then(|end| Some((after[..end].parse::<usize>().ok()?, end)))
            .and_then(|(i, end)| Some((*args.get(i)?, end)));
        match arg {
            Some((a, end)) => {
                out.push_str(a);
                rest = &after[end + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// For a standard menu item (Undo, Quit…): its Swedish name in Swedish, otherwise the system's (None).
pub fn system(en: &'static str) -> Option<&'static str> {
    swedish().then(|| sv(en)).flatten()
}

/// The core's line under a reminder's title ("in 10 min · 13:00–14:00 · Room 4", alarms.rs `describe`): its first part,
/// the one with words, in Swedish, and the day and month names of a date in it ("Wed 9 Dec": "ons 9 dec"). The times
/// and the place are kept.
pub fn reminder_line(body: &str) -> String {
    if !swedish() {
        return body.to_string();
    }
    let mut parts: Vec<String> = body.split(" · ").map(str::to_string).collect();
    let word = |w: &str| -> Option<String> {
        Some(match w {
            "now" => "nu".into(),
            "today" => "idag".into(),
            "tomorrow" => "imorgon".into(),
            "yesterday" => "igår".into(),
            "all day" => "heldag".into(),
            _ => return None,
        })
    };
    for p in parts.iter_mut().take(2) {
        let new = if let Some(w) = word(p) {
            Some(w)
        } else if let Some(rest) = p.strip_prefix("in ") {
            Some(format!("om {rest}"))
        } else if let Some(rest) = p.strip_prefix("started ").and_then(|r| r.strip_suffix(" ago")) {
            Some(format!("började för {rest} sedan"))
        } else {
            p.strip_prefix("started ").map(|rest| format!("började {}", word(rest).unwrap_or_else(|| rest.to_string())))
        };
        if let Some(n) = new {
            *p = n;
        }
        *p = p.split(' ').map(|w| date_word(w).unwrap_or(w)).collect::<Vec<_>>().join(" ");
    }
    parts.join(" · ")
}

/// A day or month as strftime writes it in English (%a, %b), as Swedish writes it.
fn date_word(w: &str) -> Option<&'static str> {
    Some(match w {
        "Mon" => "mån",
        "Tue" => "tis",
        "Wed" => "ons",
        "Thu" => "tor",
        "Fri" => "fre",
        "Sat" => "lör",
        "Sun" => "sön",
        "Jan" => "jan",
        "Feb" => "feb",
        "Mar" => "mar",
        "Apr" => "apr",
        "May" => "maj",
        "Jun" => "jun",
        "Jul" => "jul",
        "Aug" => "aug",
        "Sep" => "sep",
        "Oct" => "okt",
        "Nov" => "nov",
        "Dec" => "dec",
        _ => return None,
    })
}

fn sv(en: &str) -> Option<&'static str> {
    Some(match en {
        // the app menu
        "Settings…" => "Inställningar…",
        "Settings" => "Inställningar",
        "New Message" => "Nytt meddelande",
        "New Event" => "Ny händelse",
        "New Contact" => "Ny kontakt",
        "New Task" => "Ny uppgift",
        "Keyboard Shortcuts" => "Kortkommandon",
        "File" => "Arkiv",
        "Edit" => "Redigera",
        "View" => "Visa",
        "Window" => "Fönster",
        "Help" => "Hjälp",
        "Mail" => "E-post",
        "Calendar" => "Kalender",
        "Contacts" => "Kontakter",
        "Tasks" => "Uppgifter",
        "Reload" => "Läs in igen",
        "Reload Window" => "Läs in fönstret igen",
        "Toggle Developer Tools" => "Utvecklarverktyg",
        "Show in Menu Bar" => "Visa i menyraden",
        "Show in System Tray" => "Visa i systemfältet",
        "Open Logs Folder" => "Öppna loggmappen",
        "Show Data Folder" => "Visa datamappen",
        "Brevduva on GitHub" => "Brevduva på GitHub",
        "Make Brevduva the Default Mail App" => "Gör Brevduva till standardapp för e-post",
        // the standard items (muda's names, which the system does not translate for the app)
        "About Brevduva" => "Om Brevduva",
        "Hide Brevduva" => "Göm Brevduva",
        "Hide Others" => "Göm övriga",
        "Show All" => "Visa alla",
        "Quit Brevduva" => "Avsluta Brevduva",
        "Quit" => "Avsluta",
        "Close Window" => "Stäng fönster",
        "Undo" => "Ångra",
        "Redo" => "Gör om",
        "Cut" => "Klipp ut",
        "Copy" => "Kopiera",
        "Paste" => "Klistra in",
        "Select All" => "Markera allt",
        "Toggle Full Screen" => "Helskärm",
        "Minimize" => "Minimera",
        "Maximize" => "Maximera",
        // the updater
        "Check for Updates…" => "Sök efter uppdateringar…",
        "Check for Updates Automatically" => "Sök efter uppdateringar automatiskt",
        "Checking for Updates…" => "Söker efter uppdateringar…",
        "Download Brevduva {0}…" => "Ladda ner Brevduva {0}…",
        "Downloading Brevduva {0}…" => "Laddar ner Brevduva {0}…",
        "Restart to Install Brevduva {0}" => "Starta om och installera Brevduva {0}",
        "Could not check for updates." => "Det gick inte att söka efter uppdateringar.",
        "Brevduva is up to date." => "Brevduva är uppdaterad.",
        "You have version {0}, the latest." => "Du har version {0}, den senaste.",
        "Brevduva {0} is available" => "Brevduva {0} finns",
        "Click to download it." => "Klicka för att ladda ner den.",
        "Brevduva {0} is ready" => "Brevduva {0} är klar",
        "It is installed when you quit. Click to restart now." => "Den installeras när du avslutar. Klicka för att starta om nu.",
        "Could not download the update." => "Det gick inte att ladda ner uppdateringen.",
        "Development builds do not update." => "Utvecklingsversioner uppdateras inte.",
        "Build from the latest source instead, or set BREVDUVA_UPDATE_ENDPOINT to try the checking." => "Bygg från den senaste källkoden i stället, eller ange BREVDUVA_UPDATE_ENDPOINT för att prova sökningen.",
        "Test builds do not update." => "Testversioner uppdateras inte.",
        "Build a new test app from the source instead." => "Bygg en ny testapp från källkoden i stället.",
        // the tray (menubar.rs, tray.rs)
        "Open Brevduva" => "Öppna Brevduva",
        "Now · until {0}" => "Nu · till {0}",
        "In {0} min · {1}" => "Om {0} min · {1}",
        "Today · {0}" => "Idag · {0}",
        "Tomorrow · {0}" => "Imorgon · {0}",
        "{0} now" => "{0} nu",
        "{0} in {1} min" => "{0} om {1} min",
        "{0} at {1}" => "{0} kl. {1}",
        "Join Meeting" => "Anslut till mötet",
        "Later Today" => "Senare idag",
        "Later Tomorrow" => "Senare imorgon",
        "No more meetings today" => "Inga fler möten idag",
        "{0} — {1} unread" => "{0} — {1} olästa",
        "{0} unread" => "{0} olästa",
        // notifications (notify.rs)
        "Reply" => "Svara",
        "Archive" => "Arkivera",
        "Mark as Read" => "Markera som läst",
        "Join" => "Anslut",
        "Snooze 5 min" => "Snooza 5 min",
        "Send" => "Skicka",
        "Open" => "Öppna",
        "New mail" => "Ny e-post",
        "(no subject)" => "(inget ämne)",
        "(No title)" => "(ingen titel)",
        "{0} more new messages" => "{0} nya meddelanden till",
        "Missed: " => "Missad: ",
        "Missed reminders" => "Missade påminnelser",
        "{0} and {1} more" => "{0} och {1} till",
        "{0} and {1}" => "{0} och {1}",
        "Event" => "Händelse",
        "Your reply was not sent" => "Ditt svar skickades inte",
        "Click to finish it in Brevduva." => "Klicka för att göra klart det i Brevduva.",
        // dialogs and the start
        "Starting Mail…" => "Startar E-post…",
        "Brevduva now opens mail links." => "Brevduva öppnar nu e-postlänkar.",
        "Clicking an email address in a browser or another app starts a new message here." => "När du klickar på en e-postadress i en webbläsare eller en annan app börjar ett nytt meddelande här.",
        "Choose Brevduva in Settings." => "Välj Brevduva i Inställningar.",
        "Windows lets only you choose it: in the Settings window that opened, choose Brevduva for MAILTO." => "Bara du kan välja det i Windows: välj Brevduva för MAILTO i fönstret Inställningar som öppnades.",
        "Brevduva could not be made the default mail app." => "Brevduva kunde inte bli standardapp för e-post.",
        "Choose it in your system's default apps settings instead." => "Välj den i systemets inställningar för standardappar i stället.",
        "Brevduva is already open (its database in {0} is running). Quit the other Brevduva, then open this one again." => "Brevduva är redan öppen (dess databas i {0} körs). Avsluta den andra Brevduva och öppna sedan den här igen.",
        "Brevduva could not start: {0}" => "Brevduva kunde inte starta: {0}",
        "The key to your stored passwords is kept in this computer's keychain, and it can't be read right now. Unlock the keychain (on Linux, start the keyring or secret service), then open Brevduva again. If you kept a copy of this data folder's key file (secret-key), you can put it back in the folder instead. A data folder copied from another computer can't be opened without that computer's keychain or its key file." => "Nyckeln till dina sparade lösenord finns i den här datorns nyckelring och kan inte läsas just nu. Lås upp nyckelringen (på Linux: starta nyckelringen eller tjänsten för hemligheter) och öppna sedan Brevduva igen. Om du har sparat en kopia av datamappens nyckelfil (secret-key) kan du i stället lägga tillbaka den i mappen. En datamapp som har kopierats från en annan dator kan inte öppnas utan den datorns nyckelring eller nyckelfil.",
        "Moving your settings to the new storage…" => "Flyttar dina inställningar till den nya lagringen…",
        "Your settings could not be moved to the new storage, and nothing was changed: {0}" => "Dina inställningar kunde inte flyttas till den nya lagringen, och inget ändrades: {0}",
        "Choose a model file" => "Välj en modellfil",
        "GGUF model" => "GGUF-modell",
        "Download" => "Hämtning",
        "Save" => "Spara",
        "Brevduva could not download this: {0}" => "Brevduva kunde inte ladda ner det här: {0}",
        "Brevduva could not save {0}: {1}" => "Brevduva kunde inte spara {0}: {1}",
        "The system did not accept this shortcut. Another app may be using it: choose another." => "Systemet godtog inte kortkommandot. En annan app kanske använder det: välj ett annat.",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_has_the_same_places_to_fill_in() {
        let en = [
            "In {0} min · {1}",
            "{0} in {1} min",
            "Brevduva could not save {0}: {1}",
            "{0} — {1} unread",
            "Download Brevduva {0}…",
        ];
        for e in en {
            let s = sv(e).unwrap();
            for i in 0..2 {
                let p = format!("{{{i}}}");
                assert_eq!(e.contains(&p), s.contains(&p), "{e} / {s}");
            }
        }
        assert_eq!(fill(sv("{0} in {1} min").unwrap(), &["Standup", "12"]), "Standup om 12 min");
        assert_eq!(fill("You have version {0}, the latest.", &["1.2.0"]), "You have version 1.2.0, the latest.");
    }

    #[test]
    fn a_value_is_never_filled_in_again() {
        // a subject that says "{1}" stays as it is
        assert_eq!(fill("{0} in {1} min", &["Plan {1} and {0}", "12"]), "Plan {1} and {0} in 12 min");
        assert_eq!(fill("{0} — {1} unread", &["{x}", "3"]), "{x} — 3 unread");
        assert_eq!(fill("{} {9} {0", &["a"]), "{} {9} {0");
        assert_eq!(fill("å {0} ö", &["ä"]), "å ä ö");
        assert!(sv("Nothing like this").is_none());
    }

    #[test]
    fn english_until_told_otherwise_and_the_reminder_line() {
        assert_eq!(tr("New Message"), "New Message");
        assert_eq!(system("Undo"), None);
        assert_eq!(reminder_line("in 10 min · 13:00–14:00 · Room 4"), "in 10 min · 13:00–14:00 · Room 4");
        ON_THIS_THREAD.with(|c| c.set(Some(true)));
        assert_eq!(tr("New Message"), "Nytt meddelande");
        assert_eq!(system("Undo"), Some("Ångra"));
        assert_eq!(tr("Not translated"), "Not translated");
        assert_eq!(reminder_line("in 10 min · 13:00–14:00 · Room 4"), "om 10 min · 13:00–14:00 · Room 4");
        assert_eq!(reminder_line("tomorrow · all day"), "imorgon · heldag");
        assert_eq!(reminder_line("started 5 min ago · 13:00–14:00"), "började för 5 min sedan · 13:00–14:00");
        assert_eq!(
            reminder_line("started yesterday · 13:00 – Wed 9 Dec 10:00"),
            "började igår · 13:00 – ons 9 dec 10:00"
        );
        assert_eq!(
            reminder_line("started Mon 7 Dec · all day · May Street 3"),
            "började mån 7 dec · heldag · May Street 3"
        );
        ON_THIS_THREAD.with(|c| c.set(None));
    }
}
