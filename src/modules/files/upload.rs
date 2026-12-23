//! Reads one uploaded JSON file from a multipart form, within strict limits.

use axum::extract::multipart::{Field, Multipart, MultipartError};
use axum::extract::{DefaultBodyLimit, FromRequest, Request};
use axum::http::StatusCode;
use serde_json::{Map, Value};

use crate::config;
use crate::core::errors::{AppError, Result};
use crate::core::filename::{has_json_extension, sanitize_upload};
use crate::middleware::body::{Body, media_type};
use crate::state::App;

const MEDIA_TYPES: [&str; 3] = ["application/json", "text/json", "application/octet-stream"];
const MAX_FIELDS: usize = 20;
const MAX_FIELD_NAME: usize = 100;
const MAX_FIELD_BYTES: usize = 32 * 1024;
/// Room for the text fields and the headers around the file.
const FORM_BYTES: usize = 1024 * 1024;

pub struct Upload {
    pub name: String,
    pub bytes: Vec<u8>,
    /// The text fields of the form. A repeated one is a list.
    pub fields: Value,
}

fn too_large(limits: &config::Upload) -> AppError {
    AppError::payload_too_large(format!("The file exceeds the {} KB limit.", limits.max_bytes / 1024))
}

fn unreadable(error: &MultipartError, limits: &config::Upload) -> AppError {
    if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
        too_large(limits)
    } else {
        AppError::bad_request("The upload could not be read as a form.")
    }
}

/// Reads a part and gives `None` once it is larger than `max`.
async fn read_part(part: &mut Field<'_>, max: usize) -> Result<Option<Vec<u8>>, MultipartError> {
    let mut bytes = Vec::new();
    while let Some(chunk) = part.chunk().await? {
        if bytes.len() + chunk.len() > max {
            return Ok(None);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(Some(bytes))
}

fn check_part(part: &Field<'_>, name: &str) -> Result<()> {
    if !has_json_extension(name) {
        return Err(AppError::bad_request("Only .json files may be uploaded."));
    }
    let kind = media_type(part.headers());
    let kind = if kind.is_empty() { "text/plain" } else { &kind };
    if !MEDIA_TYPES.contains(&kind) {
        return Err(AppError::unsupported_media_type(format!(
            "The content type \"{kind}\" is not accepted for translation files."
        )));
    }
    Ok(())
}

/// The file, when there is one, and the text fields.
type Form = (Option<(String, Vec<u8>)>, Map<String, Value>);

async fn read_form(form: &mut Multipart, limits: &config::Upload) -> Result<Form> {
    let rejected = |code: &str| AppError::bad_request(format!("The upload was rejected: {code}."));
    let read = |error: MultipartError| unreadable(&error, limits);
    let (mut file, mut fields, mut count) = (None, Map::new(), 0);
    while let Some(mut part) = form.next_field().await.map_err(read)? {
        let name = part.name().unwrap_or_default().to_owned();
        if name.len() > MAX_FIELD_NAME {
            return Err(rejected("LIMIT_FIELD_KEY"));
        }
        if let Some(filename) = part.file_name().map(str::to_owned) {
            // A file input left empty sends a part without a name.
            if filename.is_empty() {
                continue;
            }
            if name != "file" || file.is_some() {
                return Err(AppError::bad_request("Exactly one file may be uploaded per request."));
            }
            check_part(&part, &filename)?;
            let bytes = read_part(&mut part, limits.max_bytes).await.map_err(read)?.ok_or_else(|| too_large(limits))?;
            file = Some((filename, bytes));
            continue;
        }
        count += 1;
        if count > MAX_FIELDS {
            return Err(rejected("LIMIT_FIELD_COUNT"));
        }
        let bytes = read_part(&mut part, MAX_FIELD_BYTES).await.map_err(read)?;
        let value = String::from_utf8_lossy(&bytes.ok_or_else(|| rejected("LIMIT_FIELD_VALUE"))?).into_owned();
        match name.strip_suffix("[]") {
            Some(list) => match fields.entry(list).or_insert_with(|| Value::Array(Vec::new())) {
                Value::Array(items) => items.push(value.into()),
                first => *first = Value::Array(vec![first.take(), value.into()]),
            },
            None => match fields.get_mut(&name) {
                Some(Value::Array(items)) => items.push(value.into()),
                Some(first) => *first = Value::Array(vec![first.take(), value.into()]),
                None => drop(fields.insert(name, value.into())),
            },
        }
    }
    Ok((file, fields))
}

impl Upload {
    /// Gives the text fields alone when no file was attached.
    async fn read(mut request: Request, app: &App) -> Result<(Option<Self>, Value)> {
        let limits = &app.config.upload;
        if media_type(request.headers()) != "multipart/form-data" {
            return Ok((None, Value::Object(Map::new())));
        }
        DefaultBodyLimit::max(limits.max_bytes + FORM_BYTES).apply(&mut request);
        let mut form = Multipart::from_request(request, app)
            .await
            .map_err(|_| AppError::bad_request("The upload could not be read as a form."))?;
        let read = read_form(&mut form, limits).await;
        if read.is_err() {
            // The sender only sees the answer once the rest of the form has been taken.
            while let Ok(Some(_)) = form.next_field().await {}
        }
        let (file, fields) = read?;
        let Some((name, bytes)) = file else { return Ok((None, fields.into())) };
        let name = sanitize_upload(&name, limits.max_filename_length)?;
        if bytes.is_empty() {
            return Err(AppError::bad_request("The uploaded file is empty."));
        }
        Ok((Some(Self { name, bytes, fields: fields.into() }), Value::Null))
    }
}

impl FromRequest<App> for Upload {
    type Rejection = AppError;

    async fn from_request(request: Request, app: &App) -> Result<Self> {
        Self::read(request, app)
            .await?
            .0
            .ok_or_else(|| AppError::bad_request("No file was uploaded. Attach one under the \"file\" field."))
    }
}

/// A body that may come with a file: a form, or the usual JSON when nothing is attached.
pub struct Attachable {
    pub file: Option<Upload>,
    pub body: Body,
}

impl FromRequest<App> for Attachable {
    type Rejection = AppError;

    async fn from_request(request: Request, app: &App) -> Result<Self> {
        if media_type(request.headers()) != "multipart/form-data" {
            return Ok(Self { file: None, body: Body::from_request(request, app).await? });
        }
        let (mut file, fields) = Upload::read(request, app).await?;
        let fields = file.as_mut().map_or(fields, |file| file.fields.take());
        Ok(Self { file, body: Body::new(fields) })
    }
}
