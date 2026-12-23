//! Built in export formats, and the ones a namespace defines.

use serde_json::{Value, json};
use std::sync::LazyLock;

use regex::Regex;

use crate::core::errors::{AppError, Result};
use crate::core::time::now;
use crate::infrastructure::db::{Exec, Field, Id, Model, count, is_duplicate, update};
use crate::infrastructure::models::{ExportFormat, LeafShape};
use crate::state::State;
use crate::vals;

const MAX_FORMATS_PER_NAMESPACE: i64 = 50;
const ONE: &str = "WHERE namespace_account_id = ? AND format_id = ?";

pub static FIELD_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("^[a-z][a-z0-9_]{0,39}$").expect("the field name pattern compiles"));

/// How each text is written into a document.
#[derive(Debug, Clone, PartialEq)]
pub struct Format {
    pub id: String,
    pub name: String,
    /// `None` writes the text on its own.
    pub value_field: Option<String>,
    pub hash_field: Option<String>,
    pub nested: bool,
}

struct BuiltIn {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    fields: Option<(&'static str, &'static str)>,
    nested: bool,
}

/// The first one is the default.
static BUILT_IN: [BuiltIn; 3] = [
    BuiltIn {
        id: "default",
        name: "Value and hash",
        description: "Every leaf carries the translated string and the fingerprint of the English master it came from, so a consumer can tell when the source changed.",
        fields: Some(("value", "hash")),
        nested: true,
    },
    BuiltIn {
        id: "key_value",
        name: "Key and value",
        description: "Plain JSON key and value pairs, ready to use as it is. Carries no fingerprint, so staleness cannot be read from the file.",
        fields: None,
        nested: true,
    },
    BuiltIn {
        id: "flat_key_value",
        name: "Flat key and value",
        description: "Plain JSON key and value pairs with the dotted path kept as a single key, so nothing is nested. Carries no fingerprint, so staleness cannot be read from the file.",
        fields: None,
        nested: false,
    },
];

impl BuiltIn {
    fn find(id: &str) -> Option<&'static Self> {
        BUILT_IN.iter().find(|format| format.id == id)
    }

    fn format(&self) -> Format {
        Format {
            id: self.id.to_owned(),
            name: self.name.to_owned(),
            value_field: self.fields.map(|(value, _)| value.to_owned()),
            hash_field: self.fields.map(|(_, hash)| hash.to_owned()),
            nested: self.nested,
        }
    }

    fn public(&self) -> Value {
        json!({
            "format_id": self.id,
            "name": self.name,
            "description": self.description,
            "leaf_shape": if self.fields.is_some() { LeafShape::Object } else { LeafShape::Text }.label(),
            "value_field": self.fields.map(|(value, _)| value),
            "hash_field": self.fields.map(|(_, hash)| hash),
            "nested": self.nested,
            "built_in": true,
            "created_at": null,
        })
    }
}

/// The fields a request may set. The identifier and the name of a new format come apart.
#[derive(Default)]
pub struct Input {
    pub name: Option<String>,
    pub description: Option<String>,
    pub leaf_shape: Option<LeafShape>,
    pub value_field: Option<String>,
    /// `Some(None)` leaves the fingerprint out.
    pub hash_field: Option<Option<String>>,
    pub nested: Option<bool>,
}

type Leaf = (LeafShape, Option<String>, Option<String>);

/// Settles the shape of a leaf from what was sent and what the format already has.
fn leaf_fields(input: &Input, current: Option<&ExportFormat>) -> Result<Leaf> {
    let shape = input.leaf_shape.or(current.map(|format| format.leaf_shape)).unwrap_or(LeafShape::Object);
    if shape == LeafShape::Text {
        if input.value_field.is_some() || input.hash_field.is_some() {
            return Err(AppError::bad_request(
                "A string leaf is the translated text itself, so it carries no named fields.",
            ));
        }
        return Ok((shape, None, None));
    }
    let or_default = |name: Option<String>, default: &str| name.unwrap_or_else(|| default.to_owned());
    let held = |field: fn(&ExportFormat) -> &Option<String>| current.and_then(|format| field(format).clone());
    let value = input.value_field.clone().or_else(|| held(|format| &format.value_field));
    let value = usable(or_default(value, "value"), "value field")?;
    let hash = match &input.hash_field {
        Some(sent) => sent.clone(),
        None => Some(or_default(held(|format| &format.hash_field), "hash")),
    };
    let hash = hash.map(|name| usable(name, "hash field")).transpose()?;
    if hash.as_ref() == Some(&value) {
        return Err(AppError::bad_request("The value field and the hash field must have different names."));
    }
    Ok((shape, Some(value), hash))
}

fn usable(name: String, label: &str) -> Result<String> {
    if matches!(name.as_str(), "constructor" | "prototype") || !FIELD_NAME.is_match(&name) {
        return Err(AppError::bad_request(format!(
            "\"{name}\" is not a usable {label}. Use lowercase letters, digits and underscores, starting with a letter."
        )));
    }
    Ok(name)
}

pub async fn list(app: &State, namespace: Id) -> Result<Vec<Value>> {
    let own =
        ExportFormat::find(&app.db, "WHERE namespace_account_id = ? ORDER BY created_at ASC", vals![namespace]).await?;
    Ok(BUILT_IN.iter().map(BuiltIn::public).chain(own.iter().map(ExportFormat::public)).collect())
}

pub async fn resolve(app: &State, namespace: Id, id: Option<&str>) -> Result<Format> {
    let id = id.unwrap_or(BUILT_IN[0].id);
    if let Some(format) = BuiltIn::find(id) {
        return Ok(format.format());
    }
    let format = ExportFormat::first(&app.db, ONE, vals![namespace, id])
        .await?
        .ok_or_else(|| AppError::not_found(format!("This namespace has no export format called \"{id}\".")))?;
    Ok(Format {
        id: format.format_id,
        name: format.name,
        value_field: format.value_field,
        hash_field: format.hash_field,
        nested: format.nested,
    })
}

pub async fn create(app: &State, namespace: Id, id: String, name: String, input: Input) -> Result<Value> {
    if BuiltIn::find(&id).is_some() {
        return Err(AppError::conflict(format!("\"{id}\" is a built in format and cannot be redefined.")));
    }
    let taken = || AppError::conflict("This namespace already has an export format with that identifier.");
    if ExportFormat::first(&app.db, ONE, vals![namespace, id]).await?.is_some() {
        return Err(taken());
    }
    let held = count(&app.db, "FROM export_formats WHERE namespace_account_id = ?", vals![namespace]).await?;
    if held >= MAX_FORMATS_PER_NAMESPACE {
        return Err(AppError::bad_request(format!(
            "A namespace may hold {MAX_FORMATS_PER_NAMESPACE} export formats. Remove one before adding another."
        )));
    }
    let (leaf_shape, value_field, hash_field) = leaf_fields(&input, None)?;
    let at = now();
    let format = ExportFormat {
        id: Id::new_v4(),
        namespace_account_id: namespace,
        format_id: id,
        name,
        description: input.description,
        leaf_shape,
        value_field,
        hash_field,
        nested: input.nested.unwrap_or(true),
        created_at: at,
        updated_at: at,
    };
    format.insert(&app.db).await.map_err(|error| if is_duplicate(&error) { taken() } else { error.into() })?;
    crate::info!("Export format created.", { "namespace_account_id": namespace, "format_id": format.format_id });
    Ok(format.public())
}

fn missing() -> AppError {
    AppError::not_found("That export format does not exist in this namespace.")
}

pub async fn change(app: &State, namespace: Id, id: &str, input: Input) -> Result<Value> {
    if BuiltIn::find(id).is_some() {
        return Err(AppError::conflict("A built in export format cannot be changed."));
    }
    let mut format = ExportFormat::first(&app.db, ONE, vals![namespace, id]).await?.ok_or_else(missing)?;
    (format.leaf_shape, format.value_field, format.hash_field) = leaf_fields(&input, Some(&format))?;
    format.name = input.name.unwrap_or(format.name);
    format.description = input.description.or(format.description);
    format.nested = input.nested.unwrap_or(format.nested);
    let changes = vec![
        ("name", format.name.to_val()),
        ("description", format.description.to_val()),
        ("leaf_shape", format.leaf_shape.to_val()),
        ("value_field", format.value_field.to_val()),
        ("hash_field", format.hash_field.to_val()),
        ("nested", format.nested.to_val()),
    ];
    update(&app.db, ExportFormat::TABLE, changes, "WHERE id = ?", vals![format.id]).await?;
    crate::info!("Export format updated.", { "namespace_account_id": namespace, "format_id": id });
    Ok(format.public())
}

pub async fn remove(app: &State, namespace: Id, id: &str) -> Result<()> {
    if BuiltIn::find(id).is_some() {
        return Err(AppError::conflict("A built in export format cannot be removed."));
    }
    let sql = format!("DELETE FROM export_formats {ONE}");
    if (&app.db).run(&sql, vals![namespace, id]).await? == 0 {
        return Err(missing());
    }
    crate::info!("Export format removed.", { "namespace_account_id": namespace, "format_id": id });
    Ok(())
}
