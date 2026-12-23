//! Stores what was asked and answered.
//!
//! An answer is not lost when the database is away: it waits in memory and is tried again.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::Owner;
use crate::infrastructure::db::{DbResult, Field, Id, Model};
use crate::infrastructure::models::ChatLog;
use crate::state::{App, State};

struct Entry {
    number: u64,
    row: ChatLog,
    /// Told the identifier of the row once it is written.
    written: oneshot::Sender<i64>,
}

#[derive(Default)]
struct Pending {
    entries: VecDeque<Entry>,
    next_number: u64,
    written: u64,
    dropped: u64,
    failures: u64,
}

#[derive(Default)]
pub struct ChatLogBuffer {
    pending: Mutex<Pending>,
    /// Held while writing, so two flushes never store one entry twice.
    writing: tokio::sync::Mutex<()>,
}

impl Pending {
    fn take(&mut self, number: u64) -> Option<Entry> {
        self.entries.pop_front_if(|entry| entry.number == number)
    }
}

impl ChatLogBuffer {
    fn lock(&self) -> MutexGuard<'_, Pending> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn state(&self) -> Value {
        let pending = self.lock();
        json!({
            "pending": pending.entries.len(),
            "written": pending.written,
            "dropped": pending.dropped,
            "failures": pending.failures,
        })
    }

    /// The total a conversation has used after `tokens` more, counting answers not stored yet.
    pub fn next_total(&self, session: Id, stored: i64, tokens: i64) -> i64 {
        let pending = self.lock();
        let waiting = pending.entries.iter().filter(|entry| entry.row.session_id == session);
        waiting.map(|entry| entry.row.total_token_usage).fold(stored, i64::max) + tokens
    }
}

/// Stores an answer, or keeps it for later. The receiver gets its identifier.
pub async fn record(app: &State, row: ChatLog) -> oneshot::Receiver<i64> {
    let (written, receiver) = oneshot::channel();
    {
        let mut pending = app.chat_log.lock();
        if pending.entries.len() >= app.config.chat.log_buffer_size {
            pending.entries.pop_front();
            pending.dropped += 1;
            crate::error!("The chat log buffer is full; the oldest entry was dropped.", { "dropped": pending.dropped });
        }
        let number = pending.next_number;
        pending.next_number += 1;
        pending.entries.push_back(Entry { number, row, written });
    }
    flush(app).await;
    receiver
}

/// Writes what is waiting, oldest first, until one cannot be written.
pub async fn flush(app: &State) {
    let _writing = app.chat_log.writing.lock().await;
    loop {
        let Some((number, row)) = app.chat_log.lock().entries.front().map(|entry| (entry.number, entry.row.clone()))
        else {
            return;
        };
        let result = row.insert_serial(&app.db).await;
        let mut pending = app.chat_log.lock();
        match result {
            Ok(id) => {
                pending.written += 1;
                if let Some(entry) = pending.take(number) {
                    entry.written.send(id).ok();
                }
            }
            // The conversation was deleted meanwhile, so no later try can succeed.
            Err(error) if error.as_database_error().is_some_and(|error| error.is_foreign_key_violation()) => {
                pending.dropped += 1;
                pending.take(number);
            }
            Err(error) => {
                pending.failures += 1;
                crate::error!("A chat log could not be written and stays buffered.", {
                    "session_id": row.session_id, "pending": pending.entries.len(), "message": error.to_string(),
                });
                return;
            }
        }
    }
}

pub async fn flush_forever(app: App) {
    let mut timer = tokio::time::interval(Duration::from_millis(app.config.chat.log_retry_ms));
    loop {
        timer.tick().await;
        flush(&app).await;
    }
}

/// The newest turns of a conversation, oldest first.
pub(super) async fn read(app: &State, owner: Owner, session: Id, limit: Option<i64>) -> DbResult<Vec<ChatLog>> {
    let limit = limit.unwrap_or(app.config.chat.history_turns);
    let mut values = owner.values();
    values.extend([session.to_val(), limit.to_val()]);
    let rest = format!("WHERE {} AND session_id = ? ORDER BY id DESC LIMIT ?", Owner::FILTER);
    let mut rows = ChatLog::find(&app.db, &rest, values).await?;
    rows.reverse();
    Ok(rows)
}
