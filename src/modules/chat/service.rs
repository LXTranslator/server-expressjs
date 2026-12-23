//! Holds a conversation: asks the model, runs the tools it calls, and asks again.

use std::time::Duration;

use serde_json::{Value, json};

use super::tools::{self, Turn};
use super::{Owner, embeddings, log, sessions};
use crate::core::errors::{AppError, Result};
use crate::core::time::now;
use crate::infrastructure::ai::fallback::{Key, with_keys};
use crate::infrastructure::ai::{Answer, FailureKind, Link, Message, Provider, ProviderError};
use crate::infrastructure::db::Id;
use crate::infrastructure::models::ChatLog;
use crate::modules::account_keys::credentials;
use crate::modules::files::upload::Upload;
use crate::modules::namespaces::service::Access;
use crate::state::{App, State};

const SYSTEM: &str = include_str!("system.txt");

fn system_prompt(turn: &Turn<'_>, steps_left: usize) -> String {
    let access = &turn.access;
    SYSTEM
        .trim_end()
        .replace("{{NAMESPACE}}", &access.namespace.user_id)
        .replace("{{TYPE}}", access.namespace.kind.label())
        .replace("{{ROLE}}", access.role.label())
        .replace("{{ATTACHED}}", if turn.file.is_some() { "attached" } else { "not attached" })
        .replace("{{STEPS}}", &steps_left.to_string())
}

/// Asks the first key that works for the next step.
async fn ask(app: &State, session: Id, keys: &[Key], system: &str, messages: &[Message]) -> Result<Answer> {
    let ai = &app.config.ai;
    let link = &Link { http: &app.http, timeout: Duration::from_millis(ai.request_timeout_ms) };
    let no_keys = "This namespace has no usable AI credential.";
    let mut attempts = Vec::new();
    let result = with_keys(keys, ai.max_attempts_per_key, no_keys, &mut attempts, |key| async move {
        let provider = Provider::find(&key.provider).ok_or_else(|| {
            let message = format!("The platform \"{}\" cannot hold a conversation.", key.provider);
            ProviderError::new(FailureKind::Request, message)
        })?;
        provider.chat(link, &key.secret, &key.chat_model, system, messages, tools::all()).await
    })
    .await;
    credentials::record(app, attempts).await?;
    result.map(|(answer, _)| answer).map_err(|error| {
        crate::error!("The assistant could not reach a provider.", {
            "session_id": session, "kind": error.kind.label(), "message": error.message,
        });
        AppError::unavailable(
            "The assistant is unavailable right now. Check the namespace AI credentials and try again.",
        )
    })
}

fn earlier_turns(history: &[ChatLog]) -> Vec<Message> {
    let mut messages = Vec::new();
    for row in history {
        messages.push(Message::User(row.user_prompt.clone()));
        if !row.ai_answer.is_empty() {
            messages.push(Message::Assistant { text: Some(row.ai_answer.clone()), calls: Vec::new() });
        }
    }
    messages
}

pub async fn converse(
    app: &App,
    access: Access,
    message: String,
    session_id: Option<String>,
    file: Option<Upload>,
) -> Result<Value> {
    let owner = Owner::of(&access);
    let keys = credentials::load(app, owner.holder, None).await?;
    let mut session = sessions::open(app, owner, session_id.as_deref(), &message).await?;
    let history = log::read(app, owner, session.id, None).await?;
    let mut messages = earlier_turns(&history);
    messages.push(Message::User(message.clone()));

    let max_steps = app.config.chat.max_repeats;
    let mut turn = Turn { app, access, file, downloads: Vec::new() };
    let (mut calls, mut used) = (Vec::new(), Vec::new());
    let (mut answer, mut tokens, mut steps, mut stopped) = (None, 0, 0, false);
    while answer.is_none() && steps < max_steps {
        let system = system_prompt(&turn, max_steps - steps);
        steps += 1;
        let reply = ask(app, session.id, &keys, &system, &messages).await?;
        tokens += reply.total_tokens;
        if reply.calls.is_empty() {
            let nothing = || "The assistant returned nothing usable. Try asking again.".to_owned();
            answer = Some(reply.text.unwrap_or_else(nothing));
            break;
        }
        messages.push(Message::Assistant { text: reply.text, calls: reply.calls.clone() });
        for call in reply.calls {
            let result = tools::run(&mut turn, &call).await;
            let ok = result["ok"] == true;
            let mut entry = json!({ "name": call.name, "ok": ok });
            if !ok {
                entry["error"] = result["error"].clone();
            }
            calls.push(entry);
            used.push(call.name.clone());
            if ok && call.name == "stop" {
                stopped = true;
                answer = result["summary"].as_str().map(str::to_owned);
            }
            messages.push(Message::Tool { call_id: call.id, name: call.name, content: result.to_string() });
        }
    }
    let answer = answer.unwrap_or_else(|| {
        let used = if used.is_empty() { String::new() } else { format!(" Tools used: {}.", used.join(", ")) };
        format!(
            "I stopped after {max_steps} steps without reaching an answer.{used} Ask again with a narrower request."
        )
    });

    let stored_total = history.last().map_or(0, |row| row.total_token_usage);
    let total = app.chat_log.next_total(session.id, stored_total, tokens);
    let at = now();
    let row = ChatLog {
        id: 0,
        session_id: session.id,
        account_id: owner.namespace,
        user_id: owner.holder.person,
        user_prompt: message.clone(),
        ai_answer: answer.clone(),
        token_usage: tokens,
        total_token_usage: total,
        embedding: None,
        embedding_model: None,
        created_at: at,
        updated_at: at,
    };
    let written = log::record(app, row).await;
    sessions::record_turn(app, &mut session, total).await;
    embeddings::attach(app, owner, written, &message, &answer);
    crate::info!("Assistant turn completed.", {
        "account_id": owner.namespace, "session_id": session.id, "steps": steps,
        "tool_count": calls.len(), "token_usage": tokens, "stopped": stopped,
    });
    Ok(json!({
        "session_id": session.id,
        "session": session.public(),
        "answer": answer,
        "namespace": turn.access.namespace.user_id,
        "tool_calls": calls,
        "downloads": turn.downloads,
        "steps": steps,
        "stopped_by_tool": stopped,
        "token_usage": tokens,
        "total_token_usage": total,
    }))
}

pub async fn read(app: &State, owner: Owner, id: &str, limit: Option<i64>) -> Result<Value> {
    let session = sessions::find(app, owner, id).await?;
    let rows = log::read(app, owner, session.id, limit).await?;
    Ok(json!({
        "session_id": session.id,
        "session": session.public(),
        "turn_count": rows.len(),
        "turns": rows.iter().map(ChatLog::public).collect::<Vec<_>>(),
    }))
}
