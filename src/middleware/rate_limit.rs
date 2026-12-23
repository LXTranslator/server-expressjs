//! Counts requests by address in a fixed window, in memory.
//!
//! shortcut: each process counts alone, move the counts to a shared store when the server
//! runs on more than one machine.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::extract::FromRequestParts;
use axum::http::HeaderMap;
use axum::http::request::Parts;

use super::context::Context;
use crate::config::RateLimits;
use crate::core::errors::{AppError, Result};
use crate::state::App;

/// What a response tells the client about its remaining allowance.
#[derive(Clone, Copy)]
pub struct Allowance {
    limit: u64,
    remaining: u64,
    reset_seconds: u64,
    window_seconds: u64,
    refused: bool,
}

impl Allowance {
    pub fn write(&self, headers: &mut HeaderMap) {
        headers.insert(
            "ratelimit-policy",
            format!("{};w={}", self.limit, self.window_seconds).parse().expect("digits are a valid header"),
        );
        headers.insert("ratelimit-limit", self.limit.into());
        headers.insert("ratelimit-remaining", self.remaining.into());
        headers.insert("ratelimit-reset", self.reset_seconds.into());
        if self.refused {
            headers.insert("retry-after", self.reset_seconds.into());
        }
    }
}

struct Limiter {
    max: u64,
    window: Duration,
    message: &'static str,
    hits: Mutex<HashMap<IpAddr, (u64, Instant)>>,
}

/// Addresses remembered before the expired ones are cleared out.
const SWEEP_AT: usize = 10_000;

impl Limiter {
    fn hit(&self, address: IpAddr) -> Allowance {
        let now = Instant::now();
        let mut hits = self.hits.lock().unwrap_or_else(PoisonError::into_inner);
        if hits.len() >= SWEEP_AT {
            hits.retain(|_, (_, reset)| *reset > now);
        }
        let entry = hits.entry(address).or_insert((0, now + self.window));
        if entry.1 <= now {
            *entry = (0, now + self.window);
        }
        entry.0 += 1;
        Allowance {
            limit: self.max,
            remaining: self.max.saturating_sub(entry.0),
            reset_seconds: (entry.1 - now).as_millis().div_ceil(1000) as u64,
            window_seconds: self.window.as_millis().div_ceil(1000) as u64,
            refused: entry.0 > self.max,
        }
    }
}

pub const GLOBAL: usize = 0;
pub const AUTH: usize = 1;
pub const AVAILABILITY: usize = 2;
pub const UPLOAD: usize = 3;
pub const CHAT: usize = 4;

/// `None` when limits are switched off.
pub struct Limiters(Option<[Limiter; 5]>);

impl Limiters {
    pub fn new(config: &RateLimits) -> Self {
        let build = |max, message| Limiter {
            max,
            window: Duration::from_millis(config.window_ms),
            message,
            hits: Mutex::default(),
        };
        Self(config.enabled.then(|| {
            [
                build(config.global, "Too many requests. Slow down and try again shortly."),
                build(config.auth, "Too many authentication attempts. Try again in a few minutes."),
                build(config.availability, "Too many availability checks. Try again shortly."),
                build(config.upload, "Too many uploads. Wait for the current files to finish processing."),
                build(config.chat, "Too many assistant requests. Wait a moment before asking again."),
            ]
        }))
    }

    /// Counts one request and refuses it when the address is over the limit.
    pub fn check(&self, which: usize, context: &Context) -> Result<()> {
        let Some(limiters) = &self.0 else { return Ok(()) };
        let limiter = &limiters[which];
        let allowance = limiter.hit(group(context.address));
        context.set_allowance(allowance);
        if allowance.refused { Err(AppError::too_many_requests(limiter.message)) } else { Ok(()) }
    }
}

/// One IPv6 customer usually holds a whole network, so its first 56 bits count as one.
fn group(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(v6) => IpAddr::V6((v6.to_bits() & (u128::MAX << 72)).into()),
        v4 => v4,
    }
}

/// Counts the request against one limiter: `_: Limit<AUTH>`.
pub struct Limit<const WHICH: usize>;

impl<const WHICH: usize> FromRequestParts<App> for Limit<WHICH> {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        app.limiters.check(WHICH, Context::of(parts))?;
        Ok(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_past_the_limit_and_recovers_after_the_window() {
        let limiter = Limiter { max: 2, window: Duration::from_millis(40), message: "", hits: Mutex::default() };
        let address = "192.0.2.1".parse().unwrap();
        let refused: Vec<bool> = (0..3).map(|_| limiter.hit(address).refused).collect();
        assert_eq!(refused, [false, false, true]);
        assert!(!limiter.hit("192.0.2.2".parse().unwrap()).refused);
        std::thread::sleep(Duration::from_millis(50));
        assert!(!limiter.hit(address).refused);
    }

    #[test]
    fn one_ipv6_network_counts_as_one_address() {
        let parse = |text: &str| group(text.parse().unwrap());
        assert_eq!(parse("2001:db8:0:1::1"), parse("2001:db8:0:2::9"));
        assert_ne!(parse("2001:db8:0:100::1"), parse("2001:db8:0:200::1"));
        assert_eq!(parse("::ffff:192.0.2.1"), parse("192.0.2.1"));
    }
}
