//! What the assistant may do. Every tool checks the person's access itself, so what a model
//! asks for is never trusted.

mod conversation;
mod files;
mod formats;
mod languages;
mod projects;

use std::sync::LazyLock;

use serde_json::{Map, Value, json};

use crate::core::errors::{AppError, Result};
use crate::core::validate::{Boolean, Fields, Issues, List, Rule, Text, text};
use crate::infrastructure::ai::{Tool, ToolCall};
use crate::infrastructure::db::{Id, Model};
use crate::infrastructure::models::{File, Project};
use crate::modules::files::languages as locales;
use crate::modules::files::upload::Upload;
use crate::modules::namespaces::service::{Access, reachable};
use crate::modules::projects::access::{FileAccess, ProjectAccess};
use crate::state::App;
use crate::vals;

const MAX_PROJECTS: usize = 25;
const MAX_LANGS: usize = 50;
const MAX_DOWNLOADS: usize = 5;
const MAX_KEYS: usize = 200;

/// The name, purpose and arguments of every tool, as a model is told about them.
pub fn all() -> &'static [Tool] {
    static TOOLS: LazyLock<Vec<Tool>> =
        LazyLock::new(|| serde_json::from_str(include_str!("tools.json")).expect("the tool list is valid"));
    &TOOLS
}

/// What the tools of one turn work with and change.
pub struct Turn<'a> {
    pub app: &'a App,
    /// The namespace the assistant acts in, which a tool can change.
    pub access: Access,
    pub file: Option<Upload>,
    /// The files to offer under the answer.
    pub downloads: Vec<Value>,
}

/// Why a tool did not do what was asked.
enum Refusal {
    /// What to tell the model.
    Told(Value),
    /// Something that is not the person's doing. It is logged, never told.
    Broken(AppError),
}

type Outcome = Result<Value, Refusal>;

impl From<AppError> for Refusal {
    fn from(error: AppError) -> Self {
        explain(json!({}))(error)
    }
}

impl From<sqlx::Error> for Refusal {
    fn from(error: sqlx::Error) -> Self {
        AppError::from(error).into()
    }
}

/// Puts `body` after the fields every result starts with.
fn result(head: Value, body: Value) -> Value {
    let (Value::Object(mut head), Value::Object(body)) = (head, body) else { unreachable!("results are objects") };
    head.extend(body);
    head.into()
}

fn done(body: Value) -> Outcome {
    Ok(result(json!({ "ok": true }), body))
}

fn refuse(error: impl Into<String>, body: Value) -> Refusal {
    Refusal::Told(result(json!({ "ok": false, "error": error.into() }), body))
}

/// Refuses for the reason of an error and adds `body`, such as what to do next.
fn explain(body: Value) -> impl FnOnce(AppError) -> Refusal {
    |error| if error.is_internal() { Refusal::Broken(error) } else { refuse(error.message, body) }
}

/// Runs one tool. The result always has `ok`, and `error` when that is false.
pub async fn run(turn: &mut Turn<'_>, call: &ToolCall) -> Value {
    let outcome = async {
        let fields = Fields::arguments(&call.arguments)?;
        match call.name.as_str() {
            "switch_namespace" => conversation::switch_namespace(turn, fields).await,
            "list_projects" => projects::list(turn, fields).await,
            "create_project" => projects::create(turn, fields).await,
            "upload_file" => files::upload(turn, fields).await,
            "list_files" => files::list(turn, fields).await,
            "check_project_languages" => languages::check_project(turn, fields).await,
            "get_project_description" => projects::description(turn, fields).await,
            "update_project_description" => projects::describe(turn, fields).await,
            "list_platforms" => projects::platforms(turn, fields).await,
            "update_project_ai" => projects::update_ai(turn, fields).await,
            "add_languages" => languages::add(turn, fields).await,
            "list_export_formats" => formats::list(turn, fields).await,
            "create_export_format" => formats::create(turn, fields).await,
            "create_file" => files::create(turn, fields).await,
            "add_keys" => files::add_keys(turn, fields).await,
            "export_file" => files::export(turn, fields).await,
            "find_chat" => conversation::find(turn, fields).await,
            "stop" => conversation::stop(fields),
            name => {
                let available: Vec<&String> = all().iter().map(|tool| &tool.name).collect();
                Err(refuse(format!("There is no tool called \"{name}\"."), json!({ "available": available })))
            }
        }
    };
    match outcome.await {
        Ok(result) | Err(Refusal::Told(result)) => result,
        Err(Refusal::Broken(error)) => {
            crate::error!("A chat tool failed unexpectedly.", { "tool": call.name, "message": error.message });
            json!({ "ok": false, "error": "That action could not be completed." })
        }
    }
}

/// Ends the reading of arguments.
fn check(fields: Fields<'_>) -> Result<(), Refusal> {
    fields.finish().map_err(|error| {
        let details = error.details.unwrap_or_default();
        refuse("The arguments for that tool were not usable.", json!({ "details": details }))
    })
}

/// An identifier. Models send numbers as text and the other way round.
struct Identifier;

impl Rule for Identifier {
    type Output = String;

    fn read(&self, path: &str, value: Option<&Value>, issues: &mut Issues) -> String {
        match value {
            Some(Value::String(text)) => return text.clone(),
            Some(Value::Number(number)) => {
                let whole = number.as_f64().filter(|value| value.fract() == 0.0).map(|value| value as i64);
                return whole.map_or_else(|| number.to_string(), |whole| whole.to_string());
            }
            _ => issues.add(path, "Expected a number or a string."),
        }
        String::new()
    }
}

/// Keys and their texts.
struct Keys;

impl Rule for Keys {
    type Output = Map<String, Value>;

    fn read(&self, path: &str, value: Option<&Value>, issues: &mut Issues) -> Self::Output {
        let Some(Value::Object(keys)) = value else {
            issues.add(path, "Expected an object of strings.");
            return Map::new();
        };
        let name = required(200);
        for (key, text) in keys {
            let path = format!("{path}.{key}");
            name.read(&path, Some(&key.as_str().into()), issues);
            if !text.is_string() {
                issues.add(&path, "Expected a string.");
            }
        }
        keys.clone()
    }
}

/// Text that may not be empty.
fn required(max: usize) -> Text {
    text().min(1, "This cannot be empty.").max(max)
}

fn target_langs() -> List<Text> {
    List {
        item: locales::rule(),
        min: (1, "Name at least one language."),
        max: (MAX_LANGS, "Name 50 languages or fewer."),
    }
}

fn project_ref(project: &Project) -> Value {
    json!({ "id": project.id, "name": project.name })
}

fn file_ref(file: &File) -> Value {
    json!({ "id": file.id, "filename": file.filename, "status": file.status.label() })
}

fn no_attachment(body: Value) -> Refusal {
    refuse("No file is attached to this message.", body)
}

impl Turn<'_> {
    fn namespace(&self) -> Id {
        self.access.namespace.id
    }

    async fn project(&self, id: &str) -> Result<ProjectAccess> {
        ProjectAccess::find(self.app, self.access.auth.clone(), id).await
    }

    async fn project_to_change(&self, id: &str) -> Result<ProjectAccess> {
        let found = self.project(id).await?;
        found.access.require_admin()?;
        Ok(found)
    }

    async fn file(&self, id: &str) -> Result<FileAccess> {
        FileAccess::find(self.app, self.access.auth.clone(), id).await
    }

    /// Reads the argument most reading tools take, and finds that project.
    async fn only_project(&self, mut fields: Fields<'_>) -> Result<ProjectAccess, Refusal> {
        let id = fields.required("project_id", &Identifier);
        check(fields)?;
        Ok(self.project(&id).await?)
    }

    async fn projects_in(&self, namespace: Id) -> Result<Vec<Project>> {
        let rest = "WHERE namespace_account_id = ? ORDER BY created_at DESC";
        Ok(Project::find(&self.app.db, rest, vals![namespace]).await?)
    }

    /// Every project the person can enter, in any namespace.
    async fn reachable_projects(&self) -> Result<Vec<Project>> {
        let mut found = Vec::new();
        for (namespace, _) in reachable(self.app, &self.access.auth.account).await? {
            found.extend(self.projects_in(namespace.id).await?);
        }
        Ok(found)
    }
}

/// The projects a tool should work on.
struct Targets {
    ids: Option<Vec<String>>,
    everywhere: bool,
}

impl Targets {
    fn read(fields: &mut Fields<'_>) -> Self {
        let rule = List { item: Identifier, min: (0, ""), max: (MAX_PROJECTS, "Name 25 projects or fewer.") };
        Self {
            ids: fields.optional("project_ids", &rule),
            everywhere: fields.optional("all_projects", &Boolean).unwrap_or(false),
        }
    }

    /// Gives the named projects, or `all` of them. `ask` says what to do when there are none.
    async fn settle(self, all: impl Future<Output = Result<Vec<Project>>>, ask: &str) -> Result<Vec<String>, Refusal> {
        let ids = if self.everywhere {
            all.await?.iter().map(|project| project.id.to_string()).collect()
        } else {
            self.ids.unwrap_or_default()
        };
        if ids.is_empty() {
            return Err(refuse("No project was named.", json!({ "instruction": ask })));
        }
        if ids.len() > MAX_PROJECTS {
            return Err(refuse(
                format!("That is more than {MAX_PROJECTS} projects for one call."),
                json!({ "instruction": "Ask the person to narrow the request to fewer projects." }),
            ));
        }
        Ok(ids)
    }
}

/// An identifier as it came: a number where it is one.
fn as_sent(id: &str) -> Value {
    id.parse::<i64>().map_or_else(|_| id.into(), Value::from)
}
