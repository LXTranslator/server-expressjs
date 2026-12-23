//! One struct for each table. A field has the name of its column.

use serde_json::{Map, Value, json};

use super::db::{DbResult, Field, Id, Model, Row, Val};
use crate::core::time::{Time, now};

macro_rules! model {
    ($name:ident $table:literal $serial:literal { $($field:ident: $type:ty $(= $column:literal)?),* $(,)? }) => {
        #[derive(Debug, Clone)]
        pub struct $name { $(pub $field: $type),* }

        impl Model for $name {
            const TABLE: &'static str = $table;
            const COLUMNS: &'static [&'static str] = &[$(column!($field $($column)?)),*];
            const SERIAL: bool = $serial;
            fn read(row: &Row) -> DbResult<Self> {
                Ok(Self { $($field: row.get(column!($field $($column)?))?),* })
            }
            fn values(&self) -> Vec<Val> {
                vec![$(self.$field.to_val()),*]
            }
        }
    };
}

macro_rules! column {
    ($field:ident) => {
        stringify!($field)
    };
    ($field:ident $column:literal) => {
        $column
    };
}

/// A fixed set of labels, stored as text in SQLite and as an enumeration in PostgreSQL.
macro_rules! labels {
    ($name:ident $pg:literal { $($variant:ident $label:literal),* }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name { $($variant),* }

        impl $name {
            pub fn label(self) -> &'static str {
                match self { $(Self::$variant => $label),* }
            }
            pub fn parse(text: &str) -> Option<Self> {
                match text { $($label => Some(Self::$variant),)* _ => None }
            }
        }

        impl Field for $name {
            fn to_val(&self) -> Val { Val::Enum($pg, self.label()) }
            fn json(&self) -> Value { self.label().into() }
            fn from_row(row: &Row, column: &str) -> DbResult<Self> {
                let text: String = row.get(column)?;
                Self::parse(&text).ok_or_else(|| sqlx::Error::Decode(format!("unknown {column}: {text}").into()))
            }
        }
    };
}

/// Builds the JSON of the named fields, in order.
macro_rules! fields {
    ($row:expr; $($field:ident),* $(,)?) => {{
        let mut map = Map::new();
        $(map.insert(stringify!($field).into(), $row.$field.json());)*
        map
    }};
}

labels!(AccountType "enum_accounts_type" { User "USER", Org "ORG" });
labels!(Role "enum_org_members_role" { Owner "OWNER", Admin "ADMIN", Member "MEMBER" });
labels!(FileStatus "enum_files_status" { Pending "PENDING", Processing "PROCESSING", Ready "READY", Failed "FAILED" });
labels!(TokenPurpose "enum_auth_tokens_purpose" {
    PasswordReset "PASSWORD_RESET", EmailChange "EMAIL_CHANGE", SettingsUpdate "SETTINGS_UPDATE"
});
labels!(SessionKind "enum_account_sessions_kind" { Session "SESSION", Api "API" });
labels!(LeafShape "enum_export_formats_leaf_shape" { Object "OBJECT", Text "STRING" });

impl Role {
    pub fn rank(self) -> u8 {
        match self {
            Self::Member => 1,
            Self::Admin => 2,
            Self::Owner => 3,
        }
    }
}

/// The language of every uploaded file.
pub const MASTER_LANG_CODE: &str = "en_us";

model!(Account "accounts" false {
    id: Id,
    user_id: String,
    email: String,
    password_hash: String,
    kind: AccountType = "type",
    display_name: Option<String>,
    description: Option<String>,
    website_url: Option<String>,
    credentials_changed_at: Time,
    failed_login_attempts: i64,
    locked_until: Option<Time>,
    created_at: Time,
    updated_at: Time,
});

impl Account {
    pub fn new(kind: AccountType, user_id: String, email: String, password_hash: String) -> Self {
        let at = now();
        Self {
            id: Id::new_v4(),
            user_id,
            email,
            password_hash,
            kind,
            display_name: None,
            description: None,
            website_url: None,
            credentials_changed_at: at,
            failed_login_attempts: 0,
            locked_until: None,
            created_at: at,
            updated_at: at,
        }
    }

    pub fn is_locked(&self) -> bool {
        self.locked_until.is_some_and(|until| until > now())
    }

    pub fn public(&self) -> Value {
        let mut map = fields!(self; id, user_id, email);
        map.insert("type".into(), self.kind.json());
        map.extend(fields!(self; display_name, description, website_url, created_at));
        map.into()
    }

    /// What other members of an organization may see.
    pub fn member(&self) -> Value {
        let mut map = fields!(self; id, user_id);
        map.insert("type".into(), self.kind.json());
        map.extend(fields!(self; display_name));
        map.into()
    }
}

model!(OrgMember "org_members" false {
    id: Id,
    org_account_id: Id,
    user_account_id: Id,
    role: Role,
    created_at: Time,
    updated_at: Time,
});

impl OrgMember {
    pub fn new(org_account_id: Id, user_account_id: Id, role: Role) -> Self {
        let at = now();
        Self { id: Id::new_v4(), org_account_id, user_account_id, role, created_at: at, updated_at: at }
    }

    pub fn public(&self, member: Option<&Account>) -> Value {
        let mut map = fields!(self; id, org_account_id, user_account_id, role, created_at);
        if let Some(member) = member {
            map.insert("member".into(), member.member());
        }
        map.into()
    }
}

model!(Project "projects" true {
    id: i64,
    namespace_account_id: Id,
    name: String,
    description: Option<String>,
    ai_provider: String,
    ai_model: String,
    created_at: Time,
    updated_at: Time,
});

impl Project {
    pub fn public(&self) -> Map<String, Value> {
        fields!(self; id, namespace_account_id, name, description, ai_provider, ai_model, created_at)
    }
}

model!(File "files" false {
    id: Id,
    project_id: i64,
    filename: String,
    source_lang_code: String,
    target_lang_codes: String,
    status: FileStatus,
    key_count: i64,
    error_message: Option<String>,
    processed_at: Option<Time>,
    created_at: Time,
    updated_at: Time,
});

impl File {
    pub fn languages(&self) -> Vec<String> {
        serde_json::from_str(&self.target_lang_codes).unwrap_or_default()
    }

    pub fn public(&self) -> Map<String, Value> {
        let mut map = fields!(self; id, project_id, filename, source_lang_code);
        map.insert("target_lang_codes".into(), self.languages().into());
        map.extend(fields!(self; status, key_count, error_message, processed_at, created_at));
        map
    }
}

model!(TranslationKey "translation_keys" false {
    id: Id,
    file_id: Id,
    key_name: String,
    original_text: String,
    text_hash: String,
    source_text: Option<String>,
    created_at: Time,
    updated_at: Time,
});

impl TranslationKey {
    pub fn public(&self, translations: Option<Vec<Value>>) -> Value {
        let mut map = fields!(self; id, file_id, key_name, original_text, source_text, text_hash);
        if let Some(translations) = translations {
            map.insert("translations".into(), translations.into());
        }
        map.into()
    }
}

model!(Translation "translations" false {
    id: Id,
    translation_key_id: Id,
    lang_code: String,
    translated_text: String,
    source_hash: Option<String>,
    is_manual: bool,
    created_at: Time,
    updated_at: Time,
});

impl Translation {
    pub fn public(&self) -> Value {
        fields!(self; id, translation_key_id, lang_code, translated_text, source_hash, is_manual, updated_at).into()
    }
}

model!(AuthToken "auth_tokens" false {
    id: Id,
    account_id: Id,
    purpose: TokenPurpose,
    token_hash: String,
    payload: Option<String>,
    expires_at: Time,
    consumed_at: Option<Time>,
    created_at: Time,
    updated_at: Time,
});

model!(Session "account_sessions" false {
    id: Id,
    account_id: Id,
    kind: SessionKind,
    token_hash: String,
    name: Option<String>,
    user_agent: Option<String>,
    last_four: Option<String>,
    last_used_at: Option<Time>,
    expires_at: Option<Time>,
    revoked_at: Option<Time>,
    created_at: Time,
    updated_at: Time,
});

impl Session {
    pub fn public(&self) -> Value {
        let mut map = fields!(self; id, kind, name, user_agent);
        map.insert("masked_token".into(), json!(self.last_four.as_ref().map(|last| format!("****{last}"))));
        map.extend(fields!(self; last_used_at, expires_at, revoked_at, created_at));
        map.into()
    }
}

model!(UsageLog "api_usage_logs" true {
    id: i64,
    account_id: Id,
    session_id: Option<Id>,
    credential_kind: Option<String>,
    method: String,
    path: String,
    status_code: i64,
    duration_ms: i64,
    created_at: Time,
});

impl UsageLog {
    pub fn public(&self) -> Value {
        fields!(self; id, session_id, credential_kind, method, path, status_code, duration_ms, created_at).into()
    }
}

model!(ExportFormat "export_formats" false {
    id: Id,
    namespace_account_id: Id,
    format_id: String,
    name: String,
    description: Option<String>,
    leaf_shape: LeafShape,
    value_field: Option<String>,
    hash_field: Option<String>,
    nested: bool,
    created_at: Time,
    updated_at: Time,
});

impl ExportFormat {
    pub fn public(&self) -> Value {
        let mut map = fields!(self; format_id, name, description, leaf_shape, value_field, hash_field, nested);
        map.insert("built_in".into(), false.into());
        map.extend(fields!(self; created_at));
        map.into()
    }
}

model!(ApiKey "account_api_keys" false {
    id: Id,
    account_id: Id,
    provider: String,
    chat_model: String,
    embedding_model: Option<String>,
    api_key: String,
    label: Option<String>,
    last_four: Option<String>,
    priority_order: i64,
    is_active: bool,
    last_used_at: Option<Time>,
    last_error_at: Option<Time>,
    last_error_reason: Option<String>,
    created_at: Time,
    updated_at: Time,
});

impl ApiKey {
    pub fn public(&self) -> Value {
        let mut map = fields!(self; id, account_id, provider, chat_model, embedding_model, label);
        map.insert("masked_key".into(), format!("****{}", self.last_four.as_deref().unwrap_or_default()).into());
        map.extend(
            fields!(self; priority_order, is_active, last_used_at, last_error_at, last_error_reason, created_at),
        );
        map.into()
    }
}

model!(ChatSession "ai_chat_sessions" false {
    id: Id,
    account_id: Id,
    user_id: Id,
    title: Option<String>,
    turn_count: i64,
    total_token_usage: i64,
    last_message_at: Option<Time>,
    created_at: Time,
    updated_at: Time,
});

impl ChatSession {
    pub fn public(&self) -> Value {
        fields!(self; id, account_id, user_id, title, turn_count, total_token_usage, last_message_at, created_at).into()
    }
}

model!(ChatLog "ai_chat_logs" true {
    id: i64,
    session_id: Id,
    account_id: Id,
    user_id: Id,
    user_prompt: String,
    ai_answer: String,
    token_usage: i64,
    total_token_usage: i64,
    embedding: Option<String>,
    embedding_model: Option<String>,
    created_at: Time,
    updated_at: Time,
});

impl ChatLog {
    pub fn public(&self) -> Map<String, Value> {
        let mut map = fields!(
            self; id, session_id, account_id, user_id, user_prompt, ai_answer, token_usage, total_token_usage
        );
        map.insert("has_embedding".into(), self.embedding.is_some().into());
        map.extend(fields!(self; embedding_model, created_at));
        map
    }
}

model!(Mfa "account_mfa" false {
    id: Id,
    account_id: Id,
    secret: String,
    confirmed_at: Option<Time>,
    last_used_counter: Option<i64>,
    last_verified_at: Option<Time>,
    created_at: Time,
    updated_at: Time,
});

model!(RecoveryCode "account_recovery_codes" false {
    id: Id,
    account_id: Id,
    code_hash: String,
    consumed_at: Option<Time>,
    created_at: Time,
    updated_at: Time,
});

model!(MfaChallenge "mfa_challenges" false {
    id: Id,
    account_id: Id,
    token_hash: String,
    attempts: i64,
    expires_at: Time,
    consumed_at: Option<Time>,
    created_at: Time,
    updated_at: Time,
});

model!(OauthState "oauth_states" false {
    id: Id,
    provider: String,
    mode: String,
    state_hash: String,
    code_verifier: Option<String>,
    account_id: Option<Id>,
    expires_at: Time,
    consumed_at: Option<Time>,
    created_at: Time,
    updated_at: Time,
});

model!(Identity "account_identities" false {
    id: Id,
    account_id: Id,
    provider: String,
    provider_user_id: String,
    provider_username: Option<String>,
    provider_email: Option<String>,
    linked_at: Time,
    last_login_at: Option<Time>,
    created_at: Time,
    updated_at: Time,
});

impl Identity {
    pub fn public(&self) -> Value {
        fields!(self; id, provider, provider_username, provider_email, linked_at, last_login_at).into()
    }
}
