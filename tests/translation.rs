//! Credentials, projects, files, translations and exports.

mod common;

use std::time::Duration;

use common::{Reply, Server, start, start_with, text};
use lxtranslator_server::infrastructure::db::Model;
use lxtranslator_server::infrastructure::models::ApiKey;
use reqwest::multipart::{Form, Part};
use serde_json::{Value, json};

async fn project(server: &Server, token: &str, namespace: &str) -> i64 {
    let path = format!("/namespaces/{namespace}/projects");
    let created = server.call("POST", &path, token, json!({ "name": "App", "ai_provider": "mock" })).await.expect(201);
    created["project"]["id"].as_i64().unwrap()
}

async fn send(server: &Server, path: &str, token: &str, name: &str, document: &str, targets: &str) -> Reply {
    let file = Part::text(document.to_owned()).file_name(name.to_owned()).mime_str("application/json").unwrap();
    let mut form = Form::new().part("file", file);
    if !targets.is_empty() {
        form = form.text("target_langs", targets.to_owned());
    }
    server.send(server.request("POST", path, token).multipart(form)).await
}

/// Waits for the translation to end and gives the file.
async fn finished(server: &Server, token: &str, id: &str) -> Value {
    for _ in 0..200 {
        let file = server.get(&format!("/files/{id}"), token).await.expect(200)["file"].clone();
        if file["status"] == "READY" || file["status"] == "FAILED" {
            return file;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the translation did not end");
}

/// A server with one translated file. Gives the token and the identifier of the file.
async fn with_file(server: &Server, document: &Value) -> (String, String) {
    let token = server.register("alice").await;
    let path = format!("/projects/{}/files", project(server, &token, "alice").await);
    let reply = send(server, &path, &token, "app.json", &document.to_string(), "th_th").await.expect(202);
    assert_eq!(reply["file"]["status"], "PROCESSING");
    let id = text(&reply["file"]["id"]);
    assert_eq!(finished(server, &token, &id).await["status"], "READY");
    (token, id)
}

#[tokio::test]
async fn a_file_is_translated_and_exported() {
    let server = start().await;
    let (token, id) = with_file(&server, &json!({ "menu": { "open": "Open {name}" }, "title": "Hello" })).await;

    let editor = server.get(&format!("/files/{id}/translations"), &token).await.expect(200);
    assert_eq!(editor["available_locales"], json!(["en_us", "th_th"]));
    let key = &editor["keys"][0];
    assert_eq!((key["key_name"].as_str(), key["original_text"].as_str()), (Some("menu.open"), Some("Open {name}")));
    assert!(text(&key["translations"][0]["translated_text"]).starts_with("[th:"));

    let one = server.get(&format!("/files/{id}/download?lang=en_us&export_format=key_value"), &token).await;
    assert_eq!(one.headers["content-disposition"], "attachment; filename=\"en_us.json\"");
    assert_eq!(one.body, json!({ "menu": { "open": "Open {name}" }, "title": "Hello" }));
    let all = server.get(&format!("/files/{id}/download"), &token).await.expect(200);
    assert_eq!(all["files"]["en_us.json"]["title"]["value"], "Hello");
    let zip = server.get(&format!("/files/{id}/download?format=zip"), &token).await;
    assert_eq!(zip.headers["content-type"], "application/zip");
    assert!(zip.bytes.starts_with(b"PK"));

    server.call("DELETE", &format!("/files/{id}"), &token, Value::Null).await.expect(204);
    server.get(&format!("/files/{id}"), &token).await.refused(404, "NOT_FOUND");
}

#[tokio::test]
async fn a_manual_translation_survives_until_its_source_changes() {
    let server = start().await;
    let (token, id) = with_file(&server, &json!({ "a": "One", "b": "Two" })).await;
    let translations = format!("/files/{id}/translations");
    let editor = server.get(&translations, &token).await.expect(200);
    let (key, translation) = (text(&editor["keys"][0]["id"]), text(&editor["keys"][0]["translations"][0]["id"]));
    let edit = json!({ "translated_text": "By hand" });
    server.call("PATCH", &format!("{translations}/{translation}"), &token, edit).await.expect(200);

    let current = async || {
        server.call("POST", &format!("/files/{id}/reprocess"), &token, Value::Null).await.expect(202);
        finished(&server, &token, &id).await;
        let editor = server.get(&translations, &token).await.expect(200);
        text(&editor["keys"][0]["translations"][0]["translated_text"])
    };
    assert_eq!(current().await, "By hand");
    let edit = json!({ "original_text": "One more" });
    let changed = server.call("PATCH", &format!("/files/{id}/keys/{key}"), &token, edit).await.expect(200);
    assert_eq!(changed["stale_lang_codes"], json!(["th_th"]));
    let report = server.get(&format!("/files/{id}/consistency"), &token).await.expect(200);
    assert_eq!(report["issues"][0]["kind"], "STALE_TRANSLATION");
    assert!(current().await.ends_with("One more"));
}

#[tokio::test]
async fn languages_and_keys_are_added_without_touching_the_rest() {
    let server = start().await;
    let (token, id) = with_file(&server, &json!({ "a": "One" })).await;
    let more = json!({ "target_langs": ["th_th", "FR_fr"] });
    let reply = server.call("POST", &format!("/files/{id}/languages"), &token, more).await.expect(202);
    assert_eq!(reply["added"], json!(["fr_fr"]));
    finished(&server, &token, &id).await;
    let document = r#"{"a":"Changed","b":"Two"}"#;
    let reply = send(&server, &format!("/files/{id}/keys"), &token, "more.json", document, "").await.expect(202);
    assert_eq!(reply["existing_key_count"], 1);
    assert_eq!(finished(&server, &token, &id).await["key_count"], 2);
    let all = server.get(&format!("/files/{id}/download?export_format=key_value"), &token).await.expect(200);
    assert_eq!(all["files"]["en_us.json"], json!({ "a": "One", "b": "Two" }));
    assert!(text(&all["files"]["fr_fr.json"]["b"]).starts_with("[fr:"));
}

#[tokio::test]
async fn unsafe_uploads_are_refused() {
    let server = start_with(&[("UPLOAD_MAX_BYTES", "2048")]).await;
    let token = server.register("alice").await;
    let path = format!("/projects/{}/files", project(&server, &token, "alice").await);
    let good = r#"{"a":"b"}"#;
    for (name, document, targets, status) in [
        ("a.txt", good, "th_th", 400),
        ("../a..json", good, "th_th", 400),
        ("con.json", good, "th_th", 400),
        ("a.json", "", "th_th", 400),
        ("a.json", "[1]", "th_th", 400),
        ("a.json", "{", "th_th", 400),
        ("a.json", good, "en_us", 400),
        ("a.json", good, "", 422),
        ("a.json", good, "no!", 422),
        ("a.json", &"x".repeat(2049), "th_th", 413),
    ] {
        let reply = send(&server, &path, &token, name, document, targets).await;
        assert_eq!(reply.status, status, "{name} {targets}: {}", reply.body);
    }
    server.call("POST", &path, &token, json!({})).await.refused(400, "BAD_REQUEST");
    assert_eq!(server.get(&path, &token).await.expect(200)["files"], json!([]));
}

#[tokio::test]
async fn a_failing_key_is_noted_and_the_next_one_is_used() {
    let server = start().await;
    let token = server.register("alice").await;
    let keys = "/namespaces/alice/settings/ai_keys";
    for secret in ["mock_key_quota_exceeded", "mock_key_that_works"] {
        let key = server.call("POST", keys, &token, json!({ "provider": "mock", "api_key": secret })).await;
        assert!(!key.expect(201).to_string().contains(secret));
    }
    let stored = ApiKey::find(&server.app.db, "", vec![]).await.unwrap();
    assert!(stored.len() == 2 && stored.iter().all(|key| key.api_key.starts_with("v1:")));
    let path = format!("/projects/{}/files", project(&server, &token, "alice").await);
    let reply = send(&server, &path, &token, "app.json", r#"{"a":"b"}"#, "th_th").await.expect(202);
    assert_eq!(finished(&server, &token, &text(&reply["file"]["id"])).await["status"], "READY");
    server.app.jobs.stop().await;
    let held = server.get(keys, &token).await.expect(200);
    assert_eq!(held["keys"][0]["last_error_reason"], "QUOTA");
    assert!(held["keys"][1]["last_used_at"].is_string());
}

#[tokio::test]
async fn members_work_on_files_and_only_admins_change_projects() {
    let server = start().await;
    let (owner, member, stranger) =
        (server.register("owner").await, server.register("member").await, server.register("stranger").await);
    let organization = json!({ "user_id": "acme", "email": "acme@example.test" });
    server.call("POST", "/namespaces/organizations", &owner, organization).await.expect(201);
    let invite = json!({ "identifier": "member" });
    server.call("POST", "/namespaces/acme/settings/members", &owner, invite).await.expect(201);
    let id = project(&server, &owner, "acme").await;
    let path = format!("/projects/{id}/files");
    let file = send(&server, &path, &member, "app.json", r#"{"a":"b"}"#, "th_th").await.expect(202);
    let file = format!("/files/{}", text(&file["file"]["id"]));
    server.call("DELETE", &file, &member, Value::Null).await.refused(403, "FORBIDDEN");
    server.call("DELETE", &format!("/projects/{id}"), &member, Value::Null).await.refused(403, "FORBIDDEN");
    server.get("/namespaces/acme/settings/ai_keys", &member).await.refused(403, "FORBIDDEN");
    server.get(&file, &stranger).await.refused(404, "NOT_FOUND");
    server.get(&path, &stranger).await.refused(404, "NOT_FOUND");
}

#[tokio::test]
async fn stopping_marks_unfinished_files_as_failed() {
    // The only key fails for a passing reason, so the job is still waiting to try again.
    let server = start_with(&[("AI_MAX_ATTEMPTS_PER_KEY", "5")]).await;
    let token = server.register("alice").await;
    let key = json!({ "provider": "mock", "api_key": "mock_key_server_error" });
    server.call("POST", "/namespaces/alice/settings/ai_keys", &token, key).await.expect(201);
    let path = format!("/projects/{}/files", project(&server, &token, "alice").await);
    let reply = send(&server, &path, &token, "app.json", r#"{"a":"b"}"#, "th_th").await.expect(202);
    server.app.jobs.stop().await;
    let file = finished(&server, &token, &text(&reply["file"]["id"])).await;
    assert_eq!((&file["status"], &file["error_message"]), (&json!("FAILED"), &json!("The server is shutting down.")));
}

#[tokio::test]
async fn a_namespace_defines_its_own_export_format() {
    let server = start().await;
    let (token, id) = with_file(&server, &json!({ "a": { "b": "One" } })).await;
    let formats = "/namespaces/alice/export_formats";
    let format =
        json!({ "format_id": "mine", "name": "Mine", "value_field": "text", "hash_field": null, "nested": false });
    server.call("POST", formats, &token, format.clone()).await.expect(201);
    server.call("POST", formats, &token, format).await.refused(409, "CONFLICT");
    let one = server.get(&format!("/files/{id}/download?lang=en_us&export_format=mine"), &token).await;
    assert_eq!(one.body, json!({ "a.b": { "text": "One" } }));
    let same = json!({ "hash_field": "text" });
    server.call("PATCH", &format!("{formats}/mine"), &token, same).await.refused(400, "BAD_REQUEST");
    server.call("DELETE", &format!("{formats}/default"), &token, Value::Null).await.refused(409, "CONFLICT");
}
