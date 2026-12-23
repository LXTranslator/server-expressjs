//! Field rules shared by every form that takes an account detail.

use std::sync::LazyLock;

use regex::Regex;

use crate::core::reserved::is_reserved;
use crate::core::validate::{Fields, Text, raw_text, text};

pub const NOT_VALID: &str = "That sign in attempt is invalid or has expired.";

pub fn user_id_format() -> Text {
    static USER_ID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new("^[a-z0-9_]+$").expect("the user id pattern compiles"));
    text()
        .min(3, "The user id must be at least 3 characters.")
        .max_or(32, "The user id must be 32 characters or fewer.")
        .matches(&USER_ID, "The user id may contain only lowercase letters, digits and underscores.")
}

/// A user id someone may take. The interface keeps some names for its own pages.
pub fn user_id() -> Text {
    user_id_format().check(|value| !is_reserved(value), "That user id is reserved. Choose another.")
}

pub fn password() -> Text {
    raw_text()
        .min(10, "The password must be at least 10 characters.")
        .max_or(200, "The password must be 200 characters or fewer.")
        .check(|v| v.contains(|c: char| c.is_ascii_lowercase()), "The password must contain a lowercase letter.")
        .check(|v| v.contains(|c: char| c.is_ascii_uppercase()), "The password must contain an uppercase letter.")
        .check(|v| v.contains(|c: char| c.is_ascii_digit()), "The password must contain a digit.")
}

/// Reads `password` and requires `confirm_password` to repeat it.
pub fn confirmed_password(fields: &mut Fields) -> String {
    let password = fields.required("password", &self::password());
    let confirmation = fields.required("confirm_password", &raw_text());
    fields.ensure(password == confirmation, Some("confirm_password"), "The passwords do not match.");
    password
}

/// A code from an authenticator app, or a recovery code.
pub fn second_factor_code() -> Text {
    text().min(6, "Enter the code from your authenticator app.").max_or(64, "That code is too long.")
}

/// The proof that the password was entered a moment ago.
pub fn settings_token() -> Text {
    raw_text().min(1, "Too small: expected string to have >=1 characters")
}
