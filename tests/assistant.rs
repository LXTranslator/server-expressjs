//! The assistant: conversations, its tools, and the search through past answers.

mod common;

use common::{Server, start, start_with, text};
use reqwest::multipart::{Form, Part};
use serde_json::{Value, json};

const CHAT: &str = "/namespaces/alice/chat";

async fn say(server: &Server, token: &str, path: &str, message: &str) -> Value {
    server.call("POST", path, token, json!({ "message": message })).await.expect(200)
}

/// Makes the built in model call one tool, and gives what came of it.
async fn tool(server: &Server, token: &str, path: &str, name: &str, arguments: Value) -> Value {
    let turn = say(server, token, path, &format!("#call:{name} {arguments}")).await;
    assert_eq!(turn["tool_calls"][0]["name"], name, "{turn}");
    turn
}

#[track_caller]
fn succeeded(turn: &Value) {
    assert_eq!(turn["tool_calls"][0]["ok"], true, "{turn}");
}

#[track_caller]
fn refused(turn: &Value) -> String {
    assert_eq!(turn["tool_calls"][0]["ok"], false, "{turn}");
    text(&turn["tool_calls"][0]["error"])
}

#[tokio::test]
async fn a_conversation_is_kept_renamed_and_deleted() {
    let server = start().await;
    let (token, other) = (server.register("alice").await, server.register("bobby").await);
    let first = say(&server, &token, CHAT, "Hello there").await;
    assert_eq!((&first["answer"], &first["session"]["title"]), (&json!("[mock] Hello there"), &json!("Hello there")));
    let id = text(&first["session_id"]);
    let more = json!({ "message": "Again", "session_id": id });
    let second = server.call("POST", CHAT, &token, more.clone()).await.expect(200);
    assert_eq!(second["session"]["turn_count"], 2);
    let used = |turn: &Value, name: &str| turn[name].as_i64().unwrap();
    assert_eq!(used(&second, "total_token_usage"), used(&first, "token_usage") + used(&second, "token_usage"));

    let one = format!("{CHAT}/sessions/{id}");
    let history = server.get(&one, &token).await.expect(200);
    assert_eq!((&history["turn_count"], &history["turns"][0]["user_prompt"]), (&json!(2), &json!("Hello there")));
    server.get(&one, &other).await.refused(404, "NOT_FOUND");
    server.call("POST", "/namespaces/bobby/chat", &other, more).await.refused(404, "NOT_FOUND");

    let renamed = server.call("PATCH", &one, &token, json!({ "title": " Greeting " })).await.expect(200);
    assert_eq!(renamed["session"]["title"], "Greeting");
    server.call("DELETE", &one, &token, Value::Null).await.expect(204);
    server.get(&one, &token).await.refused(404, "NOT_FOUND");
    let buffer = server.get(&format!("{CHAT}/log_buffer"), &token).await.expect(200);
    assert_eq!(buffer, json!({ "pending": 0, "written": 2, "dropped": 0, "failures": 0 }));
}

#[tokio::test]
async fn every_tool_the_model_is_told_about_exists() {
    let server = start().await;
    let token = server.register("alice").await;
    let tools: Value = serde_json::from_str(include_str!("../src/modules/chat/tools/tools.json")).unwrap();
    for name in tools.as_array().unwrap().iter().map(|tool| text(&tool["name"])) {
        let turn = tool(&server, &token, CHAT, &name, json!({ "surprise": 1 })).await;
        assert_eq!(refused(&turn), "The arguments for that tool were not usable.", "{name}");
    }
}

#[tokio::test]
async fn tools_build_a_project_and_offer_its_download() {
    let server = start().await;
    let token = server.register("alice").await;
    let project = json!({ "name": "App", "ai_provider": "mock", "target_langs": ["th_th"] });
    assert_eq!(
        refused(&tool(&server, &token, CHAT, "create_project", project.clone()).await),
        "No file is attached to this message."
    );
    let file = Part::text("{\"menu\":{\"open\":\"Open\"}}").file_name("app.json").mime_str("application/json").unwrap();
    let form = Form::new().part("file", file).text("message", format!("#call:create_project {project}"));
    succeeded(&server.send(server.request("POST", CHAT, &token).multipart(form)).await.expect(200));

    let projects = server.get("/namespaces/alice/projects", &token).await.expect(200);
    let id = projects["projects"][0]["id"].as_i64().unwrap();
    let written = json!({
        "project_id": id, "filename": "corp", "keys": { "hello.owner": "Hello" }, "target_langs": ["ja_jp"],
    });
    succeeded(&tool(&server, &token, CHAT, "create_file", written).await);
    let files = server.get(&format!("/projects/{id}/files"), &token).await.expect(200)["files"].clone();
    let corp = files.as_array().unwrap().iter().find(|file| file["filename"] == "corp.json").unwrap();
    let mut turn = Value::Null;
    for _ in 0..100 {
        turn = tool(&server, &token, CHAT, "export_file", json!({ "file_id": corp["id"], "lang": "ja_jp" })).await;
        if turn["tool_calls"][0]["ok"] == true {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let download = &turn["downloads"][0];
    assert_eq!((&download["filename"], &download["langs"]), (&json!("ja_jp.json"), &json!(["ja_jp"])), "{turn}");

    let change = json!({ "all_projects": true, "ai_model": "mock-large" });
    succeeded(&tool(&server, &token, CHAT, "update_project_ai", change).await);
    let changed = server.get(&format!("/projects/{id}"), &token).await.expect(200);
    assert_eq!(changed["project"]["ai_model"], "mock-large");
}

#[tokio::test]
async fn tools_keep_to_what_the_person_may_do() {
    let server = start().await;
    let (owner, member) = (server.register("alice").await, server.register("bobby").await);
    let organization = json!({ "user_id": "acme", "email": "acme@example.test" });
    server.call("POST", "/namespaces/organizations", &owner, organization).await.expect(201);
    let joined = json!({ "identifier": "bobby" });
    server.call("POST", "/namespaces/acme/settings/members", &owner, joined).await.expect(201);
    let project = |name: &str| json!({ "name": name, "ai_provider": "mock" });
    let made = async |namespace: &str| {
        let path = format!("/namespaces/{namespace}/projects");
        server.call("POST", &path, &owner, project("Kept")).await.expect(201)["project"]["id"].clone()
    };
    let (shared, private) = (made("acme").await, made("alice").await);

    let chat = "/namespaces/acme/chat";
    let needs_admin = "This action requires the ADMIN role.";
    assert_eq!(refused(&tool(&server, &member, chat, "create_project", project("New")).await), needs_admin);
    let describe = |id: &Value| json!({ "project_id": id, "description": "Taken" });
    let denied = tool(&server, &member, chat, "update_project_description", describe(&shared)).await;
    assert_eq!(refused(&denied), needs_admin);
    succeeded(&tool(&server, &member, chat, "list_files", json!({ "project_id": shared })).await);
    let hidden = tool(&server, &member, chat, "list_files", json!({ "project_id": private })).await;
    assert_eq!(refused(&hidden), "That namespace does not exist.");
    refused(&tool(&server, &member, chat, "switch_namespace", json!({ "namespace": "alice" })).await);
    let moved = tool(&server, &member, chat, "switch_namespace", json!({ "namespace": "bobby" })).await;
    assert_eq!(moved["namespace"], "bobby");
}

#[tokio::test]
async fn past_answers_are_found_by_text_and_by_meaning() {
    let server = start().await;
    let token = server.register("alice").await;
    say(&server, &token, CHAT, "About apples").await;
    say(&server, &token, CHAT, "About pears").await;
    let search = async || server.get(&format!("{CHAT}/search?q=pears"), &token).await.expect(200);
    let found = search().await;
    assert_eq!((&found["method"], &found["matches"][0]["user_prompt"]), (&json!("TEXT"), &json!("About pears")));

    let embeddings = format!("{CHAT}/embeddings");
    let backfill = async || server.call("POST", &embeddings, &token, json!({})).await.expect(200);
    assert_eq!(backfill().await["configured"], false);
    let key = json!({ "provider": "mock", "api_key": "mock_key_good", "embedding_model": "mock-embedding" });
    server.call("POST", "/namespaces/alice/settings/ai_keys", &token, key).await.expect(201);
    assert_eq!(backfill().await["embedded"], 2);
    assert_eq!(backfill().await["remaining"], 0);
    let found = search().await;
    assert_eq!(found["method"], "EMBEDDING");
    assert!(found["matches"][0]["score"].as_f64().unwrap() > 0.0);
}

#[tokio::test]
async fn a_turn_ends_when_steps_or_keys_run_out() {
    let server = start_with(&[("AGENTS_CHAT_REPEAT", "1")]).await;
    let token = server.register("alice").await;
    let turn = say(&server, &token, CHAT, "#call:list_projects").await;
    assert!(text(&turn["answer"]).starts_with("I stopped after 1 steps"), "{turn}");
    assert_eq!(tool(&server, &token, CHAT, "stop", json!({ "summary": "Done" })).await["answer"], "Done");

    let key = json!({ "provider": "mock", "api_key": "mock_key_invalid" });
    server.call("POST", "/namespaces/alice/settings/ai_keys", &token, key).await.expect(201);
    server.call("POST", CHAT, &token, json!({ "message": "Hi" })).await.refused(503, "SERVICE_UNAVAILABLE");
    let keys = server.get("/namespaces/alice/settings/ai_keys", &token).await.expect(200);
    assert_eq!(keys["keys"][0]["last_error_reason"], "AUTH");
}
