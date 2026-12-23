//! The assistant: conversations, the tools it may use, and a search through past answers.

mod embeddings;
pub mod handlers;
pub mod log;
mod service;
mod sessions;
mod tools;

use crate::infrastructure::db::{Id, Val};
use crate::modules::account_keys::credentials::Holder;
use crate::modules::namespaces::service::Access;
use crate::vals;

/// Whose conversations these are: one person's, inside one namespace.
#[derive(Clone, Copy)]
struct Owner {
    namespace: Id,
    holder: Holder,
}

impl Owner {
    const FILTER: &'static str = "account_id = ? AND user_id = ?";

    fn of(access: &Access) -> Self {
        Self { namespace: access.namespace.id, holder: access.key_holder() }
    }

    fn values(self) -> Vec<Val> {
        vals![self.namespace, self.holder.person]
    }
}
