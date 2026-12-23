//! Identifiers the interface needs for its own routes.

const RESERVED: [&str; 7] = ["api", "assets", "login", "namespaces", "organizations", "register", "settings"];

pub fn is_reserved(value: &str) -> bool {
    RESERVED.contains(&value.trim().to_lowercase().as_str())
}
