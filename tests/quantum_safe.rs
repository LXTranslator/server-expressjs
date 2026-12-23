//! Every outgoing TLS connection offers a key exchange that a quantum computer cannot undo later.

use std::time::Duration;

use lxtranslator_server::config::Config;
use lxtranslator_server::infrastructure::db::Db;
use lxtranslator_server::infrastructure::mailer::Mailer;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::time::timeout;

/// X25519MLKEM768, which joins ML-KEM-768 (FIPS 203) to X25519.
const HYBRID_GROUP: u16 = 0x11ec;

/// The key shares of a TLS 1.3 ClientHello, as (group, length of the key).
fn key_shares(record: &[u8]) -> Vec<(u16, usize)> {
    let short = |at: usize| usize::from(u16::from_be_bytes([record[at], record[at + 1]]));
    // Record header, handshake header, version, random, then the session id.
    let mut at = 5 + 4 + 2 + 32;
    at += 1 + usize::from(record[at]);
    at += 2 + short(at);
    at += 1 + usize::from(record[at]);
    let end = at + 2 + short(at);
    at += 2;
    while at < end {
        let (kind, size) = (short(at), short(at + 2));
        at += 4;
        if kind == 51 {
            let (mut share, stop) = (at + 2, at + size);
            let mut shares = Vec::new();
            while share < stop {
                let length = short(share + 2);
                shares.push((short(share) as u16, length));
                share += 4 + length;
            }
            return shares;
        }
        at += size;
    }
    Vec::new()
}

/// Accepts one connection, plays `opening` (what the client says, then the answer), and checks
/// the ClientHello that follows.
async fn expect_hybrid(listener: TcpListener, opening: &[(usize, &str)]) {
    let read = async {
        let (mut socket, _) = listener.accept().await.unwrap();
        for (length, answer) in opening {
            socket.read_exact(&mut vec![0; *length]).await.unwrap();
            socket.write_all(answer.as_bytes()).await.unwrap();
        }
        let mut hello = vec![0; 5];
        socket.read_exact(&mut hello).await.unwrap();
        hello.resize(5 + usize::from(u16::from_be_bytes([hello[3], hello[4]])), 0);
        socket.read_exact(&mut hello[5..]).await.unwrap();
        hello
    };
    let hello = timeout(Duration::from_secs(10), read).await.expect("the client starts TLS");
    // 1184 bytes of ML-KEM-768 and 32 of X25519.
    assert_eq!(key_shares(&hello).first(), Some(&(HYBRID_GROUP, 1216)));
}

async fn listen() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    (listener, port)
}

fn config(settings: &[(&str, &str)]) -> Config {
    Config::from_lookup(|name| settings.iter().find(|(key, _)| *key == name).map(|(_, value)| (*value).to_owned()))
        .unwrap()
}

#[tokio::test]
async fn https_to_an_ai_or_sign_in_provider() {
    let (listener, port) = listen().await;
    let request = tokio::spawn(reqwest::Client::new().get(format!("https://localhost:{port}/")).send());
    expect_hybrid(listener, &[]).await;
    request.abort();
}

#[tokio::test]
async fn postgresql() {
    let (listener, port) = listen().await;
    let config = config(&[
        ("PROD", "true"),
        ("JWT_SECRET", "0123456789012345678901234567890123"),
        ("ENCRYPTION_PASSPHRASE", "0123456789012345678901234567890123"),
        ("CLIENT_URL", "https://client.example"),
        ("CORS_ORIGINS", "https://client.example"),
        ("PG_HOST", "localhost"),
        ("PG_PORT", &port),
        ("PG_DATABASE", "lx"),
        ("PG_USER", "lx"),
        ("PG_PASSWORD", "x"),
    ]);
    let connection = tokio::spawn(async move { Db::connect(&config).await.is_ok() });
    // The client asks for TLS with an eight byte message, and "S" agrees.
    expect_hybrid(listener, &[(8, "S")]).await;
    connection.abort();
}

#[tokio::test]
async fn mail() {
    let (listener, port) = listen().await;
    let config = config(&[
        ("MAIL_TRANSPORT", "smtp"),
        ("SMTP_HOST", "localhost"),
        ("SMTP_PORT", &port),
        ("SMTP_SECURE", "true"),
    ]);
    let sending = tokio::spawn(async move { Mailer::new(&config.mail).send("a@b.example", "Hi", "x").await });
    expect_hybrid(listener, &[]).await;
    sending.abort();
}
