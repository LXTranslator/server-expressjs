//! LXTranslator server. `app` holds the routes, `modules` the product, `core` the pure helpers.

pub mod app;
pub mod config;
pub mod core;
pub mod infrastructure;
pub mod middleware;
pub mod modules;
pub mod state;
