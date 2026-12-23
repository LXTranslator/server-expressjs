//! Timestamps at the millisecond precision the API and the database share.

use chrono::{DateTime, Duration, SubsecRound, Utc};
use serde_json::Value;

pub type Time = DateTime<Utc>;

pub fn now() -> Time {
    Utc::now().trunc_subsecs(3)
}

pub fn seconds_from_now(seconds: i64) -> Time {
    now() + Duration::seconds(seconds)
}

/// The form every timestamp takes in a response, such as `2026-12-23T15:00:00.000Z`.
pub fn iso(time: Time) -> String {
    time.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

pub fn now_json() -> Value {
    iso(now()).into()
}
