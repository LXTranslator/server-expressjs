//! Records which credential made each request, and summarises it for the owner.
//!
//! Entries wait in memory and are written in batches, so a request never waits for its log.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use chrono::TimeDelta;
use serde_json::{Value, json};

use crate::core::time::now;
use crate::infrastructure::db::{DbResult, Field, Id, Model};
use crate::infrastructure::models::UsageLog;
use crate::state::{App, State};
use crate::vals;

const MAX_BUFFERED: usize = 2000;
const BATCH_SIZE: usize = 200;
const FLUSH_INTERVAL: Duration = Duration::from_secs(5);
const DEFAULT_LIMIT: i64 = 100;
const DEFAULT_DAYS: i64 = 7;
/// Most rows one summary reads.
const MAX_SUMMARISED: i64 = 10_000;

#[derive(Default)]
struct Pending {
    entries: VecDeque<UsageLog>,
    dropped: u64,
}

#[derive(Default)]
pub struct UsageBuffer {
    pending: Mutex<Pending>,
    /// Held while writing, so two flushes never overlap.
    writing: tokio::sync::Mutex<()>,
}

impl UsageBuffer {
    fn lock(&self) -> MutexGuard<'_, Pending> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Queues one entry. When the queue is full the oldest entry is dropped.
    pub fn record(&self, entry: UsageLog) {
        let mut pending = self.lock();
        if pending.entries.len() >= MAX_BUFFERED {
            pending.entries.pop_front();
            pending.dropped += 1;
            if pending.dropped % 1000 == 1 {
                crate::error!("The API usage buffer is full; the oldest entries are being dropped.", {
                    "bufferSize": MAX_BUFFERED, "dropped": pending.dropped,
                });
            }
        }
        pending.entries.push_back(entry);
    }

    fn next_batch(&self) -> Vec<UsageLog> {
        let mut pending = self.lock();
        let size = pending.entries.len().min(BATCH_SIZE);
        pending.entries.drain(..size).collect()
    }
}

/// Writes everything queued. A batch that fails is dropped, because usage is not worth a retry.
pub async fn flush(app: &State) {
    let _writing = app.usage.writing.lock().await;
    loop {
        let batch = app.usage.next_batch();
        if batch.is_empty() {
            return;
        }
        if let Err(error) = UsageLog::insert_all(&batch, &app.db).await {
            crate::error!("A batch of API usage entries could not be written.", {
                "count": batch.len(), "message": error.to_string(),
            });
        }
    }
}

pub async fn flush_forever(app: App) {
    let mut timer = tokio::time::interval(FLUSH_INTERVAL);
    loop {
        timer.tick().await;
        flush(&app).await;
    }
}

pub async fn list(app: &State, account_id: Id, session_id: Option<Id>, limit: Option<i64>) -> DbResult<Vec<Value>> {
    let mut values = vals![account_id];
    let mut filter = "";
    if let Some(session_id) = &session_id {
        filter = "AND session_id = ?";
        values.push(session_id.to_val());
    }
    values.push(limit.unwrap_or(DEFAULT_LIMIT).to_val());
    let rows =
        UsageLog::find(&app.db, &format!("WHERE account_id = ? {filter} ORDER BY id DESC LIMIT ?"), values).await?;
    Ok(rows.iter().map(UsageLog::public).collect())
}

pub async fn summarise(app: &State, account_id: Id, days: Option<i64>) -> DbResult<Value> {
    struct Total<'a> {
        newest: &'a UsageLog,
        requests: u64,
        failed: u64,
    }

    let days = days.unwrap_or(DEFAULT_DAYS);
    let since = now() - TimeDelta::days(days);
    let rows = UsageLog::find(
        &app.db,
        "WHERE account_id = ? AND created_at >= ? ORDER BY id DESC LIMIT ?",
        vals![account_id, since, MAX_SUMMARISED],
    )
    .await?;

    let mut totals: Vec<Total> = Vec::new();
    for row in &rows {
        let index = totals.iter().position(|total| total.newest.session_id == row.session_id).unwrap_or_else(|| {
            totals.push(Total { newest: row, requests: 0, failed: 0 });
            totals.len() - 1
        });
        totals[index].requests += 1;
        totals[index].failed += u64::from(row.status_code >= 400);
    }
    Ok(json!({
        "window_days": days,
        "total_requests": rows.len(),
        "failed_requests": totals.iter().map(|total| total.failed).sum::<u64>(),
        "by_credential": totals.iter().map(|total| json!({
            "session_id": total.newest.session_id.json(),
            "credential_kind": total.newest.credential_kind,
            "requests": total.requests,
            "failed": total.failed,
            "last_used_at": total.newest.created_at.json(),
        })).collect::<Vec<_>>(),
    }))
}
