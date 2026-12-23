//! Looks for translations that are missing, empty, out of date, or that lost a placeholder.

use serde_json::{Value, json};

use super::service::Entry;
use crate::core::placeholders::compare;
use crate::infrastructure::models::MASTER_LANG_CODE;

const MAX_REPORTED_ISSUES: usize = 500;

#[derive(Default)]
struct Issues {
    list: Vec<Value>,
    count: usize,
}

impl Issues {
    /// Counts every issue and keeps the first ones.
    fn add(&mut self, entry: &Entry, lang: &str, kind: &str, detail: &str, more: Value) {
        self.count += 1;
        if self.list.len() >= MAX_REPORTED_ISSUES {
            return;
        }
        let mut issue = json!({
            "key_id": entry.key.id,
            "key_name": entry.key.key_name,
            "lang_code": lang,
            "kind": kind,
            "detail": detail,
        });
        if let (Value::Object(issue), Value::Object(more)) = (&mut issue, more) {
            issue.extend(more);
        }
        self.list.push(issue);
    }
}

fn check(entry: &Entry, lang: &str, issues: &mut Issues) {
    let Some(translation) = entry.translation(lang) else {
        let detail = "This language has no translation for the key.";
        issues.add(entry, lang, "MISSING_TRANSLATION", detail, Value::Null);
        return;
    };
    let (master, translated) = (&entry.key.original_text, &translation.translated_text);
    if !master.trim().is_empty() && translated.trim().is_empty() {
        let detail = "The translation is empty while the master text is not.";
        issues.add(entry, lang, "EMPTY_TRANSLATION", detail, Value::Null);
    }
    if entry.is_stale(translation) {
        let detail = "The master text changed after this translation was written.";
        let more = json!({ "translated_with_hash": translation.source_hash, "current_hash": entry.key.text_hash });
        issues.add(entry, lang, "STALE_TRANSLATION", detail, more);
    }
    let found = compare(master, translated);
    for (kind, mismatches, holder, other) in [
        ("PLACEHOLDER_MISSING", found.missing, "master", "translation"),
        ("PLACEHOLDER_UNEXPECTED", found.unexpected, "translation", "master"),
    ] {
        for entry_found in mismatches {
            let (more, fewer) =
                (entry_found.expected.max(entry_found.found), entry_found.expected.min(entry_found.found));
            let token = &entry_found.token;
            let detail = if fewer == 0 {
                format!("The {holder} carries {token} and the {other} does not.")
            } else {
                format!("The {holder} carries {token} {more} times and the {other} {fewer}.")
            };
            let counts = json!({
                "token": token,
                "expected_count": entry_found.expected,
                "found_count": entry_found.found,
            });
            issues.add(entry, lang, kind, &detail, counts);
        }
    }
}

pub fn report(entries: &[Entry], langs: &[String]) -> Value {
    let langs: Vec<&String> = langs.iter().filter(|lang| *lang != MASTER_LANG_CODE).collect();
    let mut issues = Issues::default();
    for entry in entries {
        for lang in &langs {
            check(entry, lang, &mut issues);
        }
    }
    json!({
        "master_lang_code": MASTER_LANG_CODE,
        "checked_lang_codes": langs,
        "checked_key_count": entries.len(),
        "consistent": issues.count == 0,
        "issue_count": issues.count,
        "truncated": issues.count > issues.list.len(),
        "issues": issues.list,
    })
}
