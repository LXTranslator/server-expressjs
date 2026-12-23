//! Sends email. In development it writes to the debug log instead.

use lettre::message::Mailbox;
use lettre::message::header::ContentType;
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

use crate::config::Mail;
use crate::core::uri;

type Smtp = AsyncSmtpTransport<Tokio1Executor>;

pub struct Mailer {
    from: String,
    /// `None` writes to the log. An error is reported when a message is sent, not at start up.
    transport: Option<Result<Smtp, String>>,
}

impl Mailer {
    pub fn new(mail: &Mail) -> Self {
        let transport = (mail.transport != "console").then(|| smtp(mail));
        Self { from: mail.from.clone(), transport }
    }

    pub async fn send(&self, to: &str, subject: &str, text: &str) -> Result<(), String> {
        for (value, field) in [(to, "recipient"), (subject, "subject")] {
            if value.contains(['\r', '\n']) {
                return Err(format!("The email {field} must not contain a line break."));
            }
        }
        let Some(transport) = &self.transport else {
            crate::debug!("Outbound email (console transport).", { "to": to, "subject": subject, "text": text });
            return Ok(());
        };
        let transport = transport.as_ref().map_err(String::clone)?;
        let address = |text: &str| text.parse::<Mailbox>().map_err(|error| format!("\"{text}\": {error}"));
        let message = Message::builder()
            .from(address(&self.from)?)
            .to(address(to)?)
            .subject(subject)
            .header(ContentType::TEXT_PLAIN)
            .body(text.to_owned())
            .map_err(|error| error.to_string())?;
        transport.send(message).await.map_err(|error| error.to_string())?;
        crate::info!("Email sent.", { "to": to, "subject": subject });
        Ok(())
    }

    pub async fn send_password_reset(
        &self,
        client_url: &str,
        to: &str,
        user_id: &str,
        token: &str,
        expires_in_seconds: i64,
    ) -> Result<(), String> {
        let minutes = expires_in_seconds / 60;
        let link = format!("{client_url}/reset-password?token={}", uri::component(token));
        let text = format!(
            "Hello {user_id},\n\n\
             A password reset was requested for your LXTranslator account.\n\
             Open the link below to choose a new password. It expires in {minutes} minutes\n\
             and stops working the moment it is used once.\n\n\
             {link}\n\n\
             If you did not request this, no action is needed and your password is unchanged."
        );
        self.send(to, "Reset your LXTranslator password", &text).await
    }
}

fn smtp(mail: &Mail) -> Result<Smtp, String> {
    let host = mail.smtp_host.as_deref().ok_or("MAIL_TRANSPORT is \"smtp\" but SMTP_HOST is not configured.")?;
    let builder = if mail.smtp_secure {
        Smtp::relay(host).map_err(|error| error.to_string())?
    } else {
        // The connection starts in the clear and is upgraded when the server offers it.
        use lettre::transport::smtp::client::{Tls, TlsParameters};
        let parameters = TlsParameters::new(host.to_owned()).map_err(|error| error.to_string())?;
        Smtp::builder_dangerous(host).tls(Tls::Opportunistic(parameters))
    };
    let builder = builder.port(mail.smtp_port);
    Ok(match (&mail.smtp_user, &mail.smtp_password) {
        (Some(user), password) => {
            builder.credentials(Credentials::new(user.clone(), password.clone().unwrap_or_default())).build()
        }
        _ => builder.build(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn refuses_header_injection_and_a_missing_host() {
        let mail = |transport: &str| Mail {
            transport: transport.into(),
            from: "LX <a@b.example>".into(),
            smtp_host: None,
            smtp_port: 25,
            smtp_secure: false,
            smtp_user: None,
            smtp_password: None,
        };
        let console = Mailer::new(&mail("console"));
        assert!(console.send("a@b.example", "Hi", "x").await.is_ok());
        assert!(console.send("a@b.example\r\nBcc: c@d.example", "Hi", "x").await.is_err());
        assert!(console.send("a@b.example", "Hi\nBcc: c@d.example", "x").await.is_err());
        assert!(Mailer::new(&mail("smtp")).send("a@b.example", "Hi", "x").await.unwrap_err().contains("SMTP_HOST"));
    }
}
