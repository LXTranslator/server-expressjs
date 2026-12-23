//! What every response has in common.

mod common;

use common::{start, start_with};
use serde_json::json;

#[tokio::test]
async fn health_carries_the_security_headers() {
    let server = start().await;
    let reply = server.get("/health", "").await;
    for (name, value) in
        [("x-content-type-options", "nosniff"), ("x-frame-options", "SAMEORIGIN"), ("referrer-policy", "no-referrer")]
    {
        assert_eq!(reply.headers[name], value);
    }
    assert!(reply.headers["content-security-policy"].to_str().unwrap().contains("default-src 'none'"));
    assert!(reply.headers.contains_key("x-request-id"));
    assert_eq!(reply.expect(200)["status"], "ok");
}

#[tokio::test]
async fn only_known_origins_are_served() {
    let server = start().await;
    let from = |method: &str, origin: &str| server.request(method, "/health", "").header("origin", origin);
    let allowed = server.send(from("GET", "http://localhost:5173")).await;
    assert_eq!(allowed.headers["access-control-allow-origin"], "http://localhost:5173");
    server.send(from("GET", "https://evil.example")).await.refused(403, "FORBIDDEN");
    let preflight = server.send(from("OPTIONS", "http://localhost:5173")).await;
    assert_eq!((preflight.status, preflight.headers["access-control-max-age"].to_str().unwrap()), (204, "600"));
}

#[tokio::test]
async fn unknown_routes_and_unreadable_bodies_are_refused_plainly() {
    let server = start().await;
    let message = server.get("/nope?a=1", "").await.refused(404, "NOT_FOUND");
    assert_eq!(message, "No route matches GET /api/v1/nope?a=1.");
    server.get("/auth/login", "").await.refused(404, "NOT_FOUND");
    let post =
        |body: String| server.request("POST", "/auth/login", "").header("content-type", "application/json").body(body);
    server.send(post("{".into())).await.refused(400, "BAD_REQUEST");
    server.send(post(format!("\"{}\"", "a".repeat(1024 * 1024)))).await.refused(413, "PAYLOAD_TOO_LARGE");
    server.send(post("[]".into())).await.refused(422, "VALIDATION_FAILED");
}

#[tokio::test]
async fn sign_in_attempts_are_limited_and_say_when_to_return() {
    let server = start_with(&[("RATE_LIMIT_ENABLED", "true"), ("RATE_LIMIT_AUTH_MAX", "3")]).await;
    let attempt = || server.call("POST", "/auth/login", "", json!({ "identifier": "a", "password": "b" }));
    for remaining in ["2", "1", "0"] {
        let reply = attempt().await;
        assert_eq!(reply.headers["ratelimit-remaining"], remaining);
        reply.refused(401, "UNAUTHORIZED");
    }
    let refused = attempt().await;
    assert!(refused.headers.contains_key("retry-after"));
    refused.refused(429, "TOO_MANY_REQUESTS");
    // The other limits are counted apart.
    server.get("/health", "").await.expect(200);
}

#[tokio::test]
async fn a_forwarded_address_counts_only_when_the_proxy_is_trusted() {
    for (trusted, expected) in [("true", 401), ("false", 429)] {
        let server =
            start_with(&[("RATE_LIMIT_ENABLED", "true"), ("RATE_LIMIT_AUTH_MAX", "3"), ("TRUST_PROXY", trusted)]).await;
        let mut last = 0;
        for index in 0..4 {
            let request = server
                .request("POST", "/auth/login", "")
                .header("x-forwarded-for", format!("192.0.2.{index}"))
                .json(&json!({ "identifier": "a", "password": "b" }));
            last = server.send(request).await.status;
        }
        assert_eq!(last, expected, "trusted: {trusted}");
    }
}
