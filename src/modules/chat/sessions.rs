//! Conversations: opening, naming, listing and removing them.

use serde_json::Value;

use super::Owner;
use crate::core::errors::{AppError, Result};
use crate::core::text::{length, truncate};
use crate::core::time::now;
use crate::infrastructure::db::{DbResult, Exec, Field, Id, Model, update};
use crate::infrastructure::models::ChatSession;
use crate::state::State;
use crate::vals;

pub const MAX_TITLE: usize = 120;
const DERIVED_TITLE: usize = 60;
const DEFAULT_LIMIT: i64 = 50;

/// Names a conversation after its first message.
fn derive_title(message: &str) -> Option<String> {
    let flat = message.split_whitespace().collect::<Vec<_>>().join(" ");
    if length(&flat) <= DERIVED_TITLE {
        return Some(flat).filter(|title| !title.is_empty());
    }
    let clipped = truncate(&flat, DERIVED_TITLE);
    let stem = match clipped.rfind(' ') {
        Some(space) if length(&clipped[..space]) > DERIVED_TITLE / 2 => &clipped[..space],
        _ => clipped,
    };
    Some(format!("{}…", stem.trim_end()))
}

pub async fn find(app: &State, owner: Owner, id: &str) -> Result<ChatSession> {
    let missing = || AppError::not_found("That conversation does not exist.");
    let mut values = owner.values();
    values.push(Id::parse_str(id).map_err(|_| missing())?.to_val());
    let rest = format!("WHERE {} AND id = ?", Owner::FILTER);
    ChatSession::first(&app.db, &rest, values).await?.ok_or_else(missing)
}

/// Continues a conversation, or starts one named after `message`.
pub async fn open(app: &State, owner: Owner, id: Option<&str>, message: &str) -> Result<ChatSession> {
    if let Some(id) = id {
        return find(app, owner, id).await;
    }
    let at = now();
    let session = ChatSession {
        id: Id::new_v4(),
        account_id: owner.namespace,
        user_id: owner.holder.person,
        title: derive_title(message),
        turn_count: 0,
        total_token_usage: 0,
        last_message_at: None,
        created_at: at,
        updated_at: at,
    };
    session.insert(&app.db).await?;
    crate::info!("Assistant conversation started.", { "account_id": owner.namespace, "session_id": session.id });
    Ok(session)
}

/// Counts one more turn. The answer is already on its way, so a failure is only logged.
pub async fn record_turn(app: &State, session: &mut ChatSession, total_tokens: i64) {
    session.turn_count += 1;
    session.total_token_usage = total_tokens;
    session.last_message_at = Some(now());
    let changes = vec![
        ("turn_count", session.turn_count.to_val()),
        ("total_token_usage", total_tokens.to_val()),
        ("last_message_at", session.last_message_at.to_val()),
    ];
    if let Err(error) = update(&app.db, ChatSession::TABLE, changes, "WHERE id = ?", vals![session.id]).await {
        crate::error!("A conversation counter could not be updated.", {
            "session_id": session.id, "message": error.to_string(),
        });
    }
}

pub async fn list(app: &State, owner: Owner, limit: Option<i64>) -> DbResult<Vec<Value>> {
    let mut values = owner.values();
    values.push(limit.unwrap_or(DEFAULT_LIMIT).to_val());
    let rest = format!("WHERE {} ORDER BY last_message_at DESC, created_at DESC LIMIT ?", Owner::FILTER);
    Ok(ChatSession::find(&app.db, &rest, values).await?.iter().map(ChatSession::public).collect())
}

/// An empty title removes the name.
pub async fn rename(app: &State, owner: Owner, id: &str, title: String) -> Result<Value> {
    let mut session = find(app, owner, id).await?;
    session.title = Some(title).filter(|title| !title.is_empty());
    let changes = vec![("title", session.title.to_val())];
    update(&app.db, ChatSession::TABLE, changes, "WHERE id = ?", vals![session.id]).await?;
    crate::info!("Assistant conversation renamed.", { "session_id": session.id });
    Ok(session.public())
}

pub async fn delete(app: &State, owner: Owner, id: &str) -> Result<()> {
    let session = find(app, owner, id).await?;
    (&app.db).run("DELETE FROM ai_chat_sessions WHERE id = ?", vals![session.id]).await?;
    crate::info!("Assistant conversation deleted.", { "session_id": session.id });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::derive_title;

    #[test]
    fn a_title_is_the_first_words_of_the_message() {
        assert_eq!(derive_title(" \n "), None);
        assert_eq!(derive_title("  Add \n Thai ").unwrap(), "Add Thai");
        assert_eq!(derive_title(&"word ".repeat(20)).unwrap(), format!("{}…", ["word"; 12].join(" ")));
        assert_eq!(derive_title(&"x".repeat(70)).unwrap(), format!("{}…", "x".repeat(60)));
        assert_eq!(derive_title(&format!("a {}", "x".repeat(70))).unwrap(), format!("a {}…", "x".repeat(58)));
    }
}
