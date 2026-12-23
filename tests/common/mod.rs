//! Starts a real server on a free port, with its own database file.

#![allow(dead_code)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use lxtranslator_server::app;
use lxtranslator_server::config::Config;
use lxtranslator_server::core::logger;
use lxtranslator_server::state::{App, State};
use reqwest::Method;
use serde_json::{Value, json};
use tokio::net::TcpListener;

pub const PASSWORD: &str = "Correct-Horse-9";

pub struct Server {
    pub base: String,
    pub app: App,
    pub http: reqwest::Client,
    folder: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.folder).ok();
    }
}

pub async fn start() -> Arc<Server> {
    start_with(&[]).await
}

/// Starts a server with some settings changed. Limits are off unless a test turns them on.
pub async fn start_with(settings: &[(&str, &str)]) -> Arc<Server> {
    logger::set_level("silent");
    let folder = std::env::temp_dir().join(format!("lxt-test-{}", uuid::Uuid::new_v4()));
    let path = |name: &str| folder.join(name).display().to_string();
    let defaults = [
        ("BCRYPT_ROUNDS", "4".to_owned()),
        ("RATE_LIMIT_ENABLED", "false".to_owned()),
        ("SQLITE_STORAGE", path("test.sqlite")),
        ("UPLOAD_STORAGE_DIR", path("uploads")),
        ("MOCK_OAUTH_CLIENT_ID", "id".to_owned()),
        ("MOCK_OAUTH_CLIENT_SECRET", "secret".to_owned()),
    ];
    let config = Config::from_lookup(|name| {
        let set = settings.iter().find(|(key, _)| *key == name).map(|(_, value)| (*value).to_owned());
        set.or_else(|| defaults.iter().find(|(key, _)| *key == name).map(|(_, value)| value.clone()))
    })
    .expect("the test settings are valid");
    let app = State::start(config).await.expect("the server starts");
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port is free");
    let base = format!("http://{}/api/v1", listener.local_addr().expect("the port is known"));
    let service = app::router(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, service).await });
    Arc::new(Server { base, app, http: reqwest::Client::new(), folder })
}

/// A reply, with a body of null when there was none.
#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub headers: reqwest::header::HeaderMap,
    pub bytes: Vec<u8>,
    pub body: Value,
}

impl Reply {
    #[track_caller]
    pub fn expect(self, status: u16) -> Value {
        assert_eq!(self.status, status, "{}", self.body);
        self.body["data"].clone()
    }

    #[track_caller]
    pub fn refused(self, status: u16, code: &str) -> String {
        assert_eq!((self.status, self.body["error"]["code"].as_str()), (status, Some(code)), "{}", self.body);
        self.body["error"]["message"].as_str().unwrap_or_default().to_owned()
    }
}

impl Server {
    pub async fn send(&self, request: reqwest::RequestBuilder) -> Reply {
        let response = request.send().await.expect("the server answers");
        let (status, headers) = (response.status().as_u16(), response.headers().clone());
        let bytes = response.bytes().await.expect("the body arrives").to_vec();
        Reply { status, headers, body: serde_json::from_slice(&bytes).unwrap_or_default(), bytes }
    }

    pub fn request(&self, method: &str, path: &str, token: &str) -> reqwest::RequestBuilder {
        let method: Method = method.parse().expect("the method is valid");
        let request = self.http.request(method, format!("{}{path}", self.base));
        if token.is_empty() { request } else { request.bearer_auth(token) }
    }

    /// Calls the API. An empty token sends none.
    pub async fn call(&self, method: &str, path: &str, token: &str, body: Value) -> Reply {
        self.send(self.request(method, path, token).json(&body)).await
    }

    pub async fn get(&self, path: &str, token: &str) -> Reply {
        self.send(self.request("GET", path, token)).await
    }

    /// Registers an account and returns its token.
    pub async fn register(&self, user_id: &str) -> String {
        let body = json!({
            "user_id": user_id,
            "email": format!("{user_id}@example.test"),
            "password": PASSWORD,
            "confirm_password": PASSWORD,
        });
        text(&self.call("POST", "/auth/register", "", body).await.expect(201)["access_token"])
    }

    /// Enters the password again, for a change that needs it.
    pub async fn settings_token(&self, token: &str) -> String {
        text(&self.call("POST", "/settings/confirm", token, json!({ "password": PASSWORD })).await.expect(200)["token"])
    }
}

#[track_caller]
pub fn text(value: &Value) -> String {
    value.as_str().unwrap_or_else(|| panic!("expected text, found {value}")).to_owned()
}
