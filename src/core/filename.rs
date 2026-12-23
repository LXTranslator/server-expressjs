//! Names that arrive from outside and end up on a disk, here or on a reader's machine.

use std::path::{Component, Path, PathBuf};

use super::errors::{AppError, Result};
use super::text::length;

const MAX_DOWNLOAD_STEM: usize = 100;

fn is_reserved_by_windows(stem: &str) -> bool {
    let stem = stem.to_lowercase();
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

/// The last path segment, treating both kinds of slash as separators.
fn basename(raw: &str) -> String {
    raw.replace('\\', "/").trim_end_matches('/').rsplit('/').next().unwrap_or_default().trim().to_owned()
}

/// Checks the name of an uploaded file and returns it with a lowercase extension.
pub fn sanitize_upload(raw: &str, max_length: usize) -> Result<String> {
    let bad = |message: &str| Err(AppError::bad_request(message));
    if raw.trim().is_empty() {
        return bad("The uploaded file has no name.");
    }
    if raw.contains('\0') {
        return bad("The filename contains an illegal character.");
    }
    let base = basename(raw);
    if base.is_empty() || base == "." || base == ".." {
        return bad("The filename is not valid.");
    }
    if base.contains("..") {
        return bad("The filename must not contain a path.");
    }
    if length(&base) > max_length {
        return Err(AppError::bad_request(format!("The filename must be {max_length} characters or fewer.")));
    }
    if !has_json_extension(&base) {
        return bad("Only .json files may be uploaded.");
    }
    let stem = &base[..base.len() - ".json".len()];
    if stem.starts_with('.') || stem.chars().any(|c| c.is_ascii_control()) {
        return bad("The filename contains an illegal character.");
    }
    if !stem.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ' ' | '-')) {
        return bad(
            "The filename may contain only letters, digits, spaces, underscores and hyphens before its extension.",
        );
    }
    if is_reserved_by_windows(stem) {
        return bad("That filename is reserved by the operating system.");
    }
    Ok(format!("{stem}.json"))
}

/// A name that is only an extension, such as `.json`, has none.
pub fn has_json_extension(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() > 5 && bytes[bytes.len() - 5..].eq_ignore_ascii_case(b".json")
}

/// Checks a name a person chose for a download and gives it `extension`.
pub fn download_name(raw: &str, extension: &str) -> Result<String> {
    let bad = |message: &str| Err(AppError::bad_request(message));
    if raw.trim().is_empty() {
        return bad("That download name is empty.");
    }
    if raw.contains('\0') {
        return bad("That download name contains an illegal character.");
    }
    let base = basename(raw);
    if base.is_empty() || base == "." || base == ".." {
        return bad("That download name is not usable.");
    }
    if base.contains("..") {
        return bad("A download name must not contain a path.");
    }
    let split = base.len().wrapping_sub(extension.len());
    let stem = match base.get(split..) {
        Some(end) if end.eq_ignore_ascii_case(extension) => &base[..split],
        _ => &base,
    };
    if stem.is_empty() {
        return bad("A download name needs something before its extension.");
    }
    if length(stem) > MAX_DOWNLOAD_STEM {
        return bad("A download name must be 100 characters or fewer.");
    }
    if stem.starts_with('.') || stem.chars().any(|c| c.is_ascii_control()) {
        return bad("That download name contains an illegal character.");
    }
    if !stem.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ' ' | '-')) {
        return bad("A download name may contain only letters, digits, spaces, dots, underscores and hyphens.");
    }
    if is_reserved_by_windows(stem) {
        return bad("That download name is reserved by the operating system.");
    }
    Ok(format!("{stem}{extension}"))
}

/// Joins a relative path to `directory` and refuses one that would leave it.
pub fn resolve_within(directory: &Path, candidate: &str) -> Result<PathBuf> {
    let candidate = Path::new(candidate);
    if candidate.components().any(|part| !matches!(part, Component::Normal(_) | Component::CurDir)) {
        return Err(AppError::bad_request("The requested path is outside the storage directory."));
    }
    Ok(directory.join(candidate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_names_are_reduced_to_a_safe_base() {
        assert_eq!(sanitize_upload("../../etc/app_strings.JSON", 128).unwrap(), "app_strings.json");
        assert_eq!(sanitize_upload("C:\\dir\\my file.json", 128).unwrap(), "my file.json");
        for bad in [
            "",
            " ",
            "a\0.json",
            "..",
            "a..json",
            ".json",
            "x.txt",
            ".a.json",
            "a.b.json",
            "con.json",
            "LPT9.json",
            "é.json",
        ] {
            assert!(sanitize_upload(bad, 128).is_err(), "{bad:?}");
        }
        assert!(sanitize_upload(&format!("{}.json", "a".repeat(124)), 128).is_err());
    }

    #[test]
    fn download_names_get_exactly_one_extension() {
        assert_eq!(download_name("report", ".zip").unwrap(), "report.zip");
        assert_eq!(download_name("report.ZIP", ".zip").unwrap(), "report.zip");
        assert_eq!(download_name("v1.2", ".json").unwrap(), "v1.2.json");
        for bad in ["", ".json", "a/..", "nul", "a\nb", "a;b", ".hidden"] {
            assert!(download_name(bad, ".json").is_err(), "{bad:?}");
        }
        assert!(download_name(&"a".repeat(101), ".json").is_err());
    }

    #[test]
    fn a_path_cannot_leave_its_directory() {
        let root = Path::new("/srv/uploads");
        assert_eq!(resolve_within(root, "7/x.json").unwrap(), root.join("7/x.json"));
        assert!(resolve_within(root, "../x").is_err());
        assert!(resolve_within(root, "/etc/passwd").is_err());
    }
}
