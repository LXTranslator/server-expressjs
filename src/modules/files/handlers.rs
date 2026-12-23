//! Routes under `/files`.

use axum::Router;
use axum::extract::{Path, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::response::IntoResponse;
use axum::routing::{get, patch, post};
use serde_json::json;

use super::languages;
use super::service::{self, Scope};
use super::upload::Upload;
use crate::app::{Reply, accepted, no_content, ok};
use crate::core::validate::{List, OneOf, raw_text, uuid};
use crate::middleware::body::{Body, Query};
use crate::middleware::rate_limit::{Limit, UPLOAD};
use crate::modules::export_formats::handlers::format_id;
use crate::modules::export_formats::service as export_formats;
use crate::modules::projects::access::FileAccess;
use crate::modules::translations::service as translations;
use crate::state::App;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/{file}", get(show).delete(delete))
        .route("/{file}/translations", get(editor))
        .route("/{file}/translations/{id}", patch(edit_translation))
        .route("/{file}/keys", post(merge))
        .route("/{file}/keys/retranslate", post(retranslate))
        .route("/{file}/keys/{id}", patch(edit_master))
        .route("/{file}/consistency", get(check))
        .route("/{file}/export_formats", get(list_formats))
        .route("/{file}/download", get(download))
        .route("/{file}/languages", post(add_languages))
        .route("/{file}/reprocess", post(reprocess))
}

impl FileAccess {
    fn scope(&self) -> Scope<'_> {
        Scope { project: &self.project, holder: self.access.key_holder() }
    }
}

async fn show(found: FileAccess) -> Reply {
    ok(json!({ "file": found.file.public() }))
}

async fn editor(State(app): State<App>, found: FileAccess) -> Reply {
    ok(translations::editor(&app, &found.file).await?)
}

async fn edit_translation(
    State(app): State<App>,
    found: FileAccess,
    Path((_, id)): Path<(String, String)>,
    body: Body,
) -> Reply {
    let mut fields = body.fields()?;
    let rule = raw_text().max_or(10_000, "A translation must be 10000 characters or fewer.");
    let text = fields.required("translated_text", &rule);
    fields.finish()?;
    ok(json!({ "translation": translations::edit_translation(&app, found.file.id, &id, text).await? }))
}

async fn edit_master(
    State(app): State<App>,
    found: FileAccess,
    Path((_, id)): Path<(String, String)>,
    body: Body,
) -> Reply {
    let mut fields = body.fields()?;
    let rule = raw_text()
        .min(1, "The master text cannot be empty.")
        .max_or(10_000, "The master text must be 10000 characters or fewer.");
    let text = fields.required("original_text", &rule);
    fields.finish()?;
    ok(translations::edit_master(&app, found.file.id, &id, text).await?)
}

async fn retranslate(State(app): State<App>, found: FileAccess, _: Limit<UPLOAD>, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let keys = List {
        item: uuid(),
        min: (1, "Name at least one key to retranslate."),
        max: (200, "Retranslate 200 keys or fewer at a time."),
    };
    let langs = List {
        item: languages::rule(),
        min: (1, "Too small: expected array to have >=1 items"),
        max: (50, "Too big: expected array to have <=50 items"),
    };
    let key_ids = fields.required("key_ids", &keys);
    let langs = fields.optional("target_langs", &langs);
    fields.finish()?;
    let mut file = found.file.clone();
    let done = service::retranslate(&app, found.scope(), &mut file, &key_ids, langs).await?;
    accepted(json!({ "file": file.public(), "keys": done.keys, "target_langs": done.targets }))
}

async fn check(State(app): State<App>, found: FileAccess, query: Query) -> Reply {
    let mut fields = query.fields()?;
    let lang = fields.optional("lang", &languages::rule());
    fields.finish()?;
    ok(translations::check(&app, &found.file, lang).await?)
}

async fn list_formats(State(app): State<App>, found: FileAccess) -> Reply {
    ok(json!({ "export_formats": export_formats::list(&app, found.access.namespace.id).await? }))
}

async fn download(State(app): State<App>, found: FileAccess, query: Query) -> Reply {
    let mut fields = query.fields()?;
    let lang = fields.optional("lang", &languages::rule());
    let kind = fields.optional("format", &OneOf(&["json", "zip"]));
    let format = fields.optional("export_format", &format_id());
    fields.finish()?;
    let format = export_formats::resolve(&app, found.access.namespace.id, format.as_deref()).await?;
    let id = found.file.id;
    if kind.as_deref() == Some("zip") {
        let archive = translations::export_archive(&app, id, &format).await?;
        let headers = [(CONTENT_TYPE, "application/zip"), (CONTENT_DISPOSITION, "attachment; filename=\"langs.zip\"")];
        return Ok((headers, archive).into_response());
    }
    let Some(lang) = lang else {
        return ok(json!({ "files": translations::export_all(&app, id, &format).await? }));
    };
    let document = translations::export_locale(&app, id, &lang, &format).await?;
    let headers = [
        (CONTENT_TYPE, "application/json; charset=utf-8".to_owned()),
        (CONTENT_DISPOSITION, format!("attachment; filename=\"{lang}.json\"")),
    ];
    Ok((headers, format!("{document:#}")).into_response())
}

async fn add_languages(State(app): State<App>, found: FileAccess, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let langs = fields.required("target_langs", &languages::to_add());
    fields.finish()?;
    found.access.require_admin()?;
    let mut file = found.file.clone();
    let added = service::add_languages(&app, found.scope(), &mut file, &langs).await?;
    accepted(json!({ "file": file.public(), "added": added }))
}

async fn merge(State(app): State<App>, found: FileAccess, _: Limit<UPLOAD>, upload: Upload) -> Reply {
    found.access.require_admin()?;
    let mut file = found.file.clone();
    let held = service::merge(&app, found.scope(), &mut file, &upload.bytes).await?;
    accepted(json!({ "file": file.public(), "existing_key_count": held }))
}

async fn reprocess(State(app): State<App>, found: FileAccess) -> Reply {
    found.access.require_admin()?;
    let mut file = found.file.clone();
    service::reprocess(&app, found.scope(), &mut file).await?;
    accepted(json!({ "file": file.public() }))
}

async fn delete(State(app): State<App>, found: FileAccess) -> Reply {
    found.access.require_admin()?;
    service::delete(&app, &found.file).await?;
    no_content()
}
