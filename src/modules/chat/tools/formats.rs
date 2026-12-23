//! Tools about the shape of a download.

use serde_json::{Value, json};

use super::{Outcome, Turn, check, done, explain, required};
use crate::core::validate::{Boolean, Fields, Nullable, OneOf, text};
use crate::infrastructure::models::LeafShape;
use crate::modules::export_formats::handlers::format_id;
use crate::modules::export_formats::service::{self, Format, Input};
use crate::modules::translations::export;

const SAMPLE: [(&str, &str, &str); 2] = [
    ("greeting.hello", "สวัสดี", "123e4567-e89b-12d3-a456-426614174000"),
    ("greeting.farewell", "ลาก่อน", "123e4567-e89b-12d3-a456-426614174001"),
];

/// A small Thai document written in the format.
fn preview(format: &Value) -> crate::core::errors::Result<Value> {
    let text = |name: &str| format[name].as_str().map(str::to_owned);
    let format = Format {
        id: String::new(),
        name: String::new(),
        value_field: text("value_field"),
        hash_field: text("hash_field"),
        nested: format["nested"] == true,
    };
    export::document(&format, SAMPLE.into_iter())
}

pub async fn list(turn: &Turn<'_>, fields: Fields<'_>) -> Outcome {
    check(fields)?;
    let mut formats = service::list(turn.app, turn.namespace()).await?;
    for format in &mut formats {
        format["preview"] = preview(format)?;
    }
    let message = format!("The {} namespace offers {} export formats.", turn.access.namespace.user_id, formats.len());
    done(json!({
        "export_formats": formats,
        "message": message,
        "instruction": "Show the person the preview of a format rather than describing its fields. If one already produces the shape they asked for, say so instead of creating a duplicate.",
    }))
}

pub async fn create(turn: &Turn<'_>, mut fields: Fields<'_>) -> Outcome {
    let id = fields.required("format_id", &format_id());
    let name = fields.required("name", &required(80));
    let input = Input {
        name: None,
        description: fields.optional("description", &text().max(500)),
        leaf_shape: fields
            .optional("leaf_shape", &OneOf(&["OBJECT", "STRING"]))
            .and_then(|shape| LeafShape::parse(&shape)),
        value_field: fields.optional("value_field", &text().max(40)),
        hash_field: fields.optional("hash_field", &Nullable(text().max(40))),
        nested: fields.optional("nested", &Boolean),
    };
    check(fields)?;
    turn.access.require_admin()?;
    let instruction = "Explain what was refused and offer a different identifier, or an existing format that already produces that shape.";
    let format = service::create(turn.app, turn.namespace(), id, name, input)
        .await
        .map_err(explain(json!({ "instruction": instruction })))?;
    done(json!({
        "preview": preview(&format)?,
        "message": format!("Created the export format \"{}\".", format["name"].as_str().unwrap_or_default()),
        "export_format": format,
        "instruction": "Show the person the preview so they can confirm it is the shape they meant, and tell them it is now selectable on the download screen of every project in this namespace.",
    }))
}
