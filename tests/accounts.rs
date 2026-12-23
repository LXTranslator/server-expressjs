//! Accounts, sessions, the second factor, provider sign in and organizations.

mod common;

use common::{PASSWORD, Server, start, start_with, text};
use lxtranslator_server::core::totp;
use serde_json::{Value, json};

async fn login(server: &Server, identifier: &str, password: &str) -> common::Reply {
    server.call("POST", "/auth/login", "", json!({ "identifier": identifier, "password": password })).await
}

fn code(secret: &str, step: i64) -> String {
    let now = chrono::Utc::now().timestamp();
    totp::derive_code(&totp::base32_decode(secret).unwrap(), totp::counter_at(now) + step)
}

#[tokio::test]
async fn registers_signs_in_and_refuses_duplicates() {
    let server = start().await;
    server.register("alice").await;
    let taken = json!({
        "user_id": "alice", "email": "other@example.test", "password": PASSWORD, "confirm_password": PASSWORD,
    });
    assert_eq!(
        server.call("POST", "/auth/register", "", taken).await.refused(409, "CONFLICT"),
        "That user id is already registered."
    );
    let session = login(&server, " Alice@EXAMPLE.test ", PASSWORD).await.expect(200);
    assert_eq!(session["account"]["user_id"], "alice");
    assert!(!session.to_string().contains("password"));
    // A wrong password and an unknown account get the same answer.
    let wrong = login(&server, "alice", "nope").await.refused(401, "UNAUTHORIZED");
    assert_eq!(wrong, login(&server, "nobody", "nope").await.refused(401, "UNAUTHORIZED"));
}

#[tokio::test]
async fn repeated_failures_lock_the_account() {
    let server = start_with(&[("MAX_FAILED_LOGINS", "3")]).await;
    let token = server.register("alice").await;
    for _ in 0..3 {
        login(&server, "alice", "nope").await.refused(401, "UNAUTHORIZED");
    }
    assert!(login(&server, "alice", PASSWORD).await.refused(401, "UNAUTHORIZED").contains("temporarily locked"));
    server.get("/auth/me", &token).await.refused(401, "UNAUTHORIZED");
}

#[tokio::test]
async fn a_revoked_session_stops_working_and_others_cannot_revoke_it() {
    let server = start().await;
    let first = server.register("alice").await;
    let second = text(&login(&server, "alice", PASSWORD).await.expect(200)["access_token"]);
    let bob = server.register("bob").await;
    let sessions = server.get("/auth/sessions", &second).await.expect(200)["sessions"].clone();
    let other = sessions.as_array().unwrap().iter().find(|session| session["current"] == false).unwrap();
    let path = format!("/auth/sessions/{}", text(&other["id"]));
    server.call("DELETE", &path, &bob, Value::Null).await.refused(404, "NOT_FOUND");
    server.call("DELETE", &path, &second, Value::Null).await.expect(204);
    server.get("/auth/me", &first).await.refused(401, "UNAUTHORIZED");
    server.call("POST", "/auth/logout", &second, Value::Null).await.expect(204);
    server.get("/auth/me", &second).await.refused(401, "UNAUTHORIZED");
}

#[tokio::test]
async fn an_api_token_works_but_cannot_manage_tokens() {
    let server = start().await;
    let alice = server.register("alice").await;
    let made = server.call("POST", "/auth/api_tokens", &alice, json!({ "name": "ci" })).await.expect(201);
    let token = text(&made["token"]);
    assert!(token.starts_with("lxt_"));
    server.get("/auth/me", &token).await.expect(200);
    server.call("POST", "/auth/api_tokens", &token, json!({ "name": "x" })).await.refused(403, "FORBIDDEN");
    server.call("POST", "/auth/mfa/setup", &token, json!({})).await.refused(403, "FORBIDDEN");
    let list = server.get("/auth/api_tokens", &alice).await.expect(200);
    assert!(!list.to_string().contains(&token));
    let path = format!("/auth/api_tokens/{}", text(&made["api_token"]["id"]));
    server.call("DELETE", &path, &alice, Value::Null).await.expect(204);
    server.get("/auth/me", &token).await.refused(401, "UNAUTHORIZED");
}

#[tokio::test]
async fn a_reset_link_works_once_and_ends_every_session() {
    let server = start().await;
    let token = server.register("alice").await;
    let forgot = json!({ "email": "alice@example.test" });
    let link = text(&server.call("POST", "/auth/password/forgot", "", forgot).await.expect(200)["development_token"]);
    let unknown = json!({ "email": "nobody@example.test" });
    let silent = server.call("POST", "/auth/password/forgot", "", unknown).await.expect(200);
    assert!(silent.get("development_token").is_none());
    // The link is no session, and it is not good for another purpose.
    server.get("/auth/me", &link).await.refused(401, "UNAUTHORIZED");
    let change = json!({ "token": link, "user_id": "mallory" });
    server.call("PATCH", "/settings/identifier", &token, change).await.refused(401, "UNAUTHORIZED");
    let reset = json!({ "token": link, "password": "Another-Horse-9", "confirm_password": "Another-Horse-9" });
    server.call("POST", "/auth/password/reset", "", reset.clone()).await.expect(200);
    server.call("POST", "/auth/password/reset", "", reset).await.refused(401, "UNAUTHORIZED");
    server.get("/auth/me", &token).await.refused(401, "UNAUTHORIZED");
    login(&server, "alice", "Another-Horse-9").await.expect(200);
}

#[tokio::test]
async fn a_forged_or_unsigned_token_is_refused() {
    let server = start().await;
    let token = server.register("alice").await;
    let parts: Vec<&str> = token.split('.').collect();
    // {"alg":"none","typ":"JWT"}
    let unsigned = format!("eyJhbGciOiJub25lIiwidHlwIjoiSldUIn0.{}.", parts[1]);
    let other = start_with(&[("JWT_SECRET", "a different secret")]).await;
    let foreign = other.register("alice").await;
    for bad in [unsigned, foreign, format!("{}.{}.AAAA", parts[0], parts[1])] {
        server.get("/auth/me", &bad).await.refused(401, "UNAUTHORIZED");
    }
}

#[tokio::test]
async fn sensitive_changes_need_the_password_again() {
    let server = start().await;
    let alice = server.register("alice").await;
    let bob = server.register("bob").await;
    let change = |token: String| json!({ "token": token, "user_id": "alice_two" });
    server.call("PATCH", "/settings/identifier", &alice, change("junk".into())).await.refused(401, "UNAUTHORIZED");
    let bobs = server.settings_token(&bob).await;
    server.call("PATCH", "/settings/identifier", &alice, change(bobs)).await.refused(401, "UNAUTHORIZED");
    let own = server.settings_token(&alice).await;
    server.call("PATCH", "/settings/identifier", &alice, change(own.clone())).await.expect(200);
    server.call("PATCH", "/settings/identifier", &alice, change(own)).await.refused(401, "UNAUTHORIZED");
}

#[tokio::test]
async fn the_second_factor_is_asked_for_and_codes_work_once() {
    let server = start().await;
    let alice = server.register("alice").await;
    let confirm = server.settings_token(&alice).await;
    let setup = server.call("POST", "/auth/mfa/setup", &alice, json!({ "settings_token": confirm })).await.expect(201);
    let secret = text(&setup["secret"]);
    // Not asked for until it is confirmed.
    login(&server, "alice", PASSWORD).await.expect(200)["access_token"].as_str().unwrap();
    let confirm = server.settings_token(&alice).await;
    let enable = json!({ "settings_token": confirm, "code": code(&secret, -1) });
    let enabled = server.call("POST", "/auth/mfa/enable", &alice, enable).await.expect(200);
    let recovery = text(&enabled["recovery_codes"][0]);

    let challenge = || async { text(&login(&server, "alice", PASSWORD).await.expect(200)["challenge_token"]) };
    let answer = |token: String, code: String| {
        server.call("POST", "/auth/login/mfa", "", json!({ "challenge_token": token, "code": code }))
    };
    let first = challenge().await;
    answer(first.clone(), code(&secret, -1)).await.refused(401, "UNAUTHORIZED");
    answer(first.clone(), code(&secret, 0)).await.expect(200);
    answer(first, recovery.clone()).await.refused(401, "UNAUTHORIZED");
    answer(challenge().await, recovery.to_lowercase()).await.expect(200);
    answer(challenge().await, recovery).await.refused(401, "UNAUTHORIZED");
    let status = server.get("/auth/mfa", &alice).await.expect(200);
    assert_eq!((&status["enabled"], &status["recovery_codes_remaining"]), (&json!(true), &json!(9)));
}

#[tokio::test]
async fn a_provider_account_signs_in_only_after_it_is_linked() {
    let server = start().await;
    let alice = server.register("alice").await;
    let bob = server.register("bob").await;
    let begin = |path: &'static str, token: String| {
        let server = server.clone();
        async move {
            let url = text(&server.call("POST", path, &token, json!({})).await.expect(200)["authorize_url"]);
            let url = url::Url::parse(&url).unwrap();
            url.query_pairs().find(|(name, _)| name == "state").unwrap().1.into_owned()
        }
    };
    let callback = |state: String| json!({ "state": state, "code": "77|octo|octo@example.test" });
    let sign_in = "/auth/oauth/login/callback";
    let link = "/auth/oauth/link/callback";

    let state = begin("/auth/oauth/mock/login/start", String::new()).await;
    server.call("POST", sign_in, "", callback(state)).await.refused(401, "UNAUTHORIZED");
    // Bob cannot finish what Alice began.
    let state = begin("/auth/oauth/mock/link/start", alice.clone()).await;
    server.call("POST", link, &bob, callback(state.clone())).await.refused(401, "UNAUTHORIZED");
    let state = begin("/auth/oauth/mock/link/start", alice.clone()).await;
    server.call("POST", link, &alice, callback(state.clone())).await.expect(201);
    server.call("POST", link, &alice, callback(state)).await.refused(401, "UNAUTHORIZED");
    let state = begin("/auth/oauth/mock/link/start", bob.clone()).await;
    server.call("POST", link, &bob, callback(state)).await.refused(409, "CONFLICT");
    let state = begin("/auth/oauth/mock/login/start", String::new()).await;
    let session = server.call("POST", sign_in, "", callback(state)).await.expect(200);
    assert_eq!(session["account"]["user_id"], "alice");
}

#[tokio::test]
async fn organizations_respect_roles_and_keep_an_owner() {
    let server = start().await;
    let alice = server.register("alice").await;
    let bob = server.register("bob").await;
    let carol = server.register("carol").await;
    let organization = json!({ "user_id": "acme", "email": "acme@example.test" });
    server.call("POST", "/namespaces/organizations", &alice, organization).await.expect(201);
    // Outsiders get the answer they would get for a name nobody has.
    let hidden = server.get("/namespaces/acme", &bob).await.refused(404, "NOT_FOUND");
    assert_eq!(hidden, server.get("/namespaces/nothing", &bob).await.refused(404, "NOT_FOUND"));
    assert_eq!(hidden, server.get("/namespaces/alice", &bob).await.refused(404, "NOT_FOUND"));

    let members = "/namespaces/acme/settings/members";
    let invite = |who: &str, role: &str| json!({ "identifier": who, "role": role });
    let bobs = server.call("POST", members, &alice, invite("bob", "ADMIN")).await.expect(201);
    server.call("POST", members, &bob, invite("carol", "OWNER")).await.refused(403, "FORBIDDEN");
    server.call("POST", members, &bob, invite("carol", "MEMBER")).await.expect(201);
    server.call("POST", members, &carol, invite("bob", "MEMBER")).await.refused(403, "FORBIDDEN");
    let bobs = format!("{members}/{}", text(&bobs["member"]["id"]));
    server.call("PATCH", &bobs, &bob, json!({ "role": "OWNER" })).await.refused(403, "FORBIDDEN");

    let list = server.get(members, &alice).await.expect(200);
    let owner = format!("{members}/{}", text(&list["members"][0]["id"]));
    server.call("DELETE", &owner, &alice, Value::Null).await.refused(403, "FORBIDDEN");
    let confirm = json!({ "confirm_user_id": "acme" });
    server.call("DELETE", "/namespaces/acme", &bob, confirm.clone()).await.refused(403, "FORBIDDEN");
    server.call("DELETE", "/namespaces/acme", &alice, confirm).await.expect(204);
    server.get("/namespaces/acme", &alice).await.refused(404, "NOT_FOUND");
}

#[tokio::test]
async fn usage_is_recorded_for_its_owner_only() {
    let server = start().await;
    let alice = server.register("alice").await;
    let bob = server.register("bob").await;
    server.get("/auth/me?secret=1", &alice).await.expect(200);
    server.get("/namespaces/bob", &alice).await.refused(404, "NOT_FOUND");
    lxtranslator_server::modules::usage::service::flush(&server.app).await;
    let summary = server.get("/auth/usage/summary", &alice).await.expect(200);
    assert_eq!((&summary["total_requests"], &summary["failed_requests"]), (&json!(2), &json!(1)));
    let usage = server.get("/auth/usage", &alice).await.expect(200);
    assert_eq!(usage["usage"][1]["path"], "/api/v1/auth/me");
    assert_eq!(server.get("/auth/usage/summary", &bob).await.expect(200)["total_requests"], 0);
}
