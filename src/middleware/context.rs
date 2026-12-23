//! Wraps every request: security headers, CORS, the global limit, logging and usage.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Instant;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN, ACCESS_CONTROL_MAX_AGE,
    HeaderName, ORIGIN, VARY,
};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use super::rate_limit::{Allowance, GLOBAL};
use crate::core::errors::AppError;
use crate::core::text::truncate;
use crate::core::time::now;
use crate::infrastructure::db::Id;
use crate::infrastructure::models::{SessionKind, UsageLog};
use crate::state::App;

/// Who made the request, once a credential has been accepted.
#[derive(Clone, Copy)]
pub struct Caller {
    pub account_id: Id,
    pub session_id: Id,
    pub kind: SessionKind,
}

/// Facts about one request that the wrapper reads after the handler has finished.
pub struct Context {
    pub address: IpAddr,
    caller: OnceLock<Caller>,
    allowance: Mutex<Option<Allowance>>,
}

impl Context {
    pub fn of(parts: &Parts) -> &Self {
        parts.extensions.get::<Arc<Self>>().expect("every request is wrapped")
    }

    pub fn set_caller(&self, caller: Caller) {
        self.caller.set(caller).ok();
    }

    pub fn set_allowance(&self, allowance: Allowance) {
        *self.allowance.lock().unwrap_or_else(PoisonError::into_inner) = Some(allowance);
    }
}

const SECURITY_HEADERS: [(&str, &str); 11] = [
    (
        "content-security-policy",
        "default-src 'none';base-uri 'none';font-src 'self' https: data:;form-action 'none';\
         frame-ancestors 'none';img-src 'self' data:;object-src 'none';script-src 'self';script-src-attr 'none';\
         style-src 'self' https: 'unsafe-inline';upgrade-insecure-requests",
    ),
    ("cross-origin-opener-policy", "same-origin"),
    ("cross-origin-resource-policy", "same-site"),
    ("origin-agent-cluster", "?1"),
    ("referrer-policy", "no-referrer"),
    ("x-content-type-options", "nosniff"),
    ("x-dns-prefetch-control", "off"),
    ("x-download-options", "noopen"),
    ("x-frame-options", "SAMEORIGIN"),
    ("x-permitted-cross-domain-policies", "none"),
    ("x-xss-protection", "0"),
];

const HEALTH_PATH: &str = "/api/v1/health";
const MAX_STORED_PATH: usize = 300;

/// The address limits count against. A proxy's word is taken only when it is trusted.
fn client_address(request: &Request, trust_proxy: bool) -> IpAddr {
    let forwarded = || {
        let list = request.headers().get("x-forwarded-for")?.to_str().ok()?;
        list.split(',').next()?.trim().parse().ok()
    };
    let peer = request.extensions().get::<ConnectInfo<SocketAddr>>();
    trust_proxy
        .then(forwarded)
        .flatten()
        .or_else(|| peer.map(|info| info.0.ip()))
        .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
}

pub async fn wrap(State(app): State<App>, mut request: Request, next: Next) -> Response {
    let started = Instant::now();
    let method = request.method().clone();
    let target = request.uri().path_and_query().map_or_else(|| "/".to_owned(), ToString::to_string);
    let request_id = Id::new_v4().to_string();
    let origin = request.headers().get(ORIGIN).cloned();
    let context = Arc::new(Context {
        address: client_address(&request, app.config.trust_proxy),
        caller: OnceLock::new(),
        allowance: Mutex::default(),
    });
    request.extensions_mut().insert(context.clone());

    let allowed_origin = |value: &HeaderValue| {
        value.to_str().is_ok_and(|text| app.config.security.cors_origins.iter().any(|known| known == text))
    };
    let mut response = if origin.as_ref().is_some_and(|value| !allowed_origin(value)) {
        AppError::forbidden("This origin is not permitted to call the API.").into_response()
    } else {
        let mut response = if method == Method::OPTIONS {
            preflight()
        } else if let Err(error) = app.limiters.check(GLOBAL, &context) {
            error.into_response()
        } else {
            next.run(request).await
        };
        if let Some(origin) = origin {
            response.headers_mut().insert(ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        }
        response
    };

    let headers = response.headers_mut();
    write_security_headers(headers, app.config.is_production);
    headers.append(VARY, HeaderValue::from_static("Origin"));
    headers.insert("x-request-id", request_id.parse().expect("an identifier is a valid header"));
    if let Some(allowance) = *context.allowance.lock().unwrap_or_else(PoisonError::into_inner) {
        allowance.write(headers);
    }

    let status = response.status();
    let elapsed = started.elapsed().as_millis() as i64;
    let caller = context.caller.get();
    if let Some(error) = response.extensions().get::<AppError>() {
        let context = serde_json::json!({
            "method": method.as_str(),
            "path": target,
            "accountId": caller.map(|caller| caller.account_id.to_string()),
            "requestId": request_id,
            "code": error.code,
            "statusCode": status.as_u16(),
            "message": error.message,
        });
        if status.is_server_error() {
            crate::core::logger::write(1, "error", "Request failed.", context);
        } else {
            crate::core::logger::write(2, "warn", "Request failed.", context);
        }
    }
    crate::debug!("Request completed.", {
        "requestId": request_id, "method": method.as_str(), "path": target,
        "status": status.as_u16(), "durationMs": elapsed,
    });

    let path = target.split('?').next().unwrap_or_default();
    if let Some(caller) = caller
        && app.config.usage_enabled
        && path != HEALTH_PATH
    {
        app.usage.record(UsageLog {
            id: 0,
            account_id: caller.account_id,
            session_id: Some(caller.session_id),
            credential_kind: Some(caller.kind.label().to_owned()),
            method: method.to_string(),
            path: truncate(path, MAX_STORED_PATH).to_owned(),
            status_code: status.as_u16().into(),
            duration_ms: elapsed,
            created_at: now(),
        });
    }
    response
}

fn preflight() -> Response {
    let headers = [
        (ACCESS_CONTROL_ALLOW_METHODS, "GET,POST,PATCH,PUT,DELETE,OPTIONS"),
        (ACCESS_CONTROL_ALLOW_HEADERS, "Content-Type,Authorization"),
        (ACCESS_CONTROL_MAX_AGE, "600"),
    ];
    (StatusCode::NO_CONTENT, headers).into_response()
}

fn write_security_headers(headers: &mut HeaderMap, production: bool) {
    for (name, value) in SECURITY_HEADERS {
        headers.insert(HeaderName::from_static(name), HeaderValue::from_static(value));
    }
    if production {
        headers.insert("strict-transport-security", HeaderValue::from_static("max-age=31536000; includeSubDomains"));
    }
}
