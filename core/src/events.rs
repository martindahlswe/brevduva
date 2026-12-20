//! What the core tells the windows, as NCMail's service sends it on `/api/events` (its `ServerEvent`): the same JSON,
//! so the page doesn't change.

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Event {
    /// A sync of this account (and folder) finished: from IDLE, polling or something the user did.
    Sync {
        account_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        folder_id: Option<String>,
    },
    /// The account's outbox changed (sent, failed, scheduled).
    Outbox { account_id: String },
    /// The older-mail pull of this search is done: ask again for the added matches and its notes.
    Search {
        account_id: String,
        q: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        folder_id: Option<String>,
        text: bool,
    },
    /// The account's mail server asked for these words to be shown to the user (an IMAP [ALERT]): each once.
    Alert { account_id: String, text: String },
    /// A message was sent, but its copy couldn't go to the folder its sender address keeps sent mail in (`reason`:
    /// "missing", "rights" or "failed"): it went to your own Sent (`saved`), or nowhere. Not saved anywhere, `error`
    /// says why when the server or the connection failed, and `draft_kept` that its draft stays in Drafts.
    SentCopy {
        account_id: String,
        folder: String,
        reason: String,
        saved: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        draft_kept: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_same_json_as_ncmail() {
        let j = |e: Event| serde_json::to_value(e).unwrap();
        assert_eq!(
            j(Event::Sync { account_id: "1".into(), folder_id: None }),
            json!({ "type": "sync", "accountId": "1" })
        );
        assert_eq!(
            j(Event::Sync { account_id: "1".into(), folder_id: Some("9".into()) }),
            json!({ "type": "sync", "accountId": "1", "folderId": "9" })
        );
        assert_eq!(j(Event::Outbox { account_id: "2".into() }), json!({ "type": "outbox", "accountId": "2" }));
        assert_eq!(
            j(Event::Search { account_id: "3".into(), q: "from:ann".into(), folder_id: None, text: true }),
            json!({ "type": "search", "accountId": "3", "q": "from:ann", "text": true })
        );
        assert_eq!(
            j(Event::Alert { account_id: "4".into(), text: "Maintenance tonight".into() }),
            json!({ "type": "alert", "accountId": "4", "text": "Maintenance tonight" })
        );
        assert_eq!(
            j(Event::SentCopy {
                account_id: "5".into(),
                folder: "Shared/support/Sent".into(),
                reason: "rights".into(),
                saved: true,
                error: None,
                draft_kept: false
            }),
            json!({ "type": "sentCopy", "accountId": "5", "folder": "Shared/support/Sent", "reason": "rights", "saved": true })
        );
        assert_eq!(
            j(Event::SentCopy {
                account_id: "5".into(),
                folder: "Sent".into(),
                reason: "failed".into(),
                saved: false,
                error: Some("The connection was lost.".into()),
                draft_kept: true
            }),
            json!({ "type": "sentCopy", "accountId": "5", "folder": "Sent", "reason": "failed", "saved": false, "error": "The connection was lost.", "draftKept": true })
        );
    }
}
