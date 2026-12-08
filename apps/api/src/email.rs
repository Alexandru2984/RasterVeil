//! Transactional email. Production uses the Resend HTTP API; development can
//! log messages instead (refused in production by configuration).
//!
//! Messages are queued and sent by a background task so request latency does
//! not depend on (or reveal) delivery.

use serde::Serialize;
use std::time::Duration;
use tokio::sync::mpsc;

use crate::auth::crypto::random_bytes;
use crate::config::{Config, EmailTransport};

#[derive(Debug, Clone)]
pub struct Message {
    pub to: String,
    pub subject: String,
    pub text: String,
    pub html: String,
    /// Logged instead of the address and content.
    pub kind: &'static str,
}

/// In-memory outbox used by tests to read sent messages.
#[derive(Clone, Default)]
pub struct Outbox(pub std::sync::Arc<std::sync::Mutex<Vec<Message>>>);

impl Outbox {
    pub fn messages(&self) -> Vec<Message> {
        self.0.lock().map(|m| m.clone()).unwrap_or_default()
    }
}

#[derive(Clone)]
pub struct Mailer {
    tx: mpsc::Sender<Message>,
    app_url: String,
}

impl Mailer {
    pub fn start(config: &Config) -> Self {
        let (tx, rx) = mpsc::channel::<Message>(256);
        let worker = Worker {
            transport: config.email.clone(),
            from: config.email_from.clone(),
            reply_to: config.email_reply_to.clone(),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(15))
                .user_agent("rasterveil-api")
                .build()
                .ok(),
        };
        tokio::spawn(worker.run(rx));
        Self {
            tx,
            app_url: config.public_url.clone(),
        }
    }

    fn send(&self, msg: Message) {
        let kind = msg.kind;
        if self.tx.try_send(msg).is_err() {
            tracing::error!(kind, "email queue full; message dropped");
        }
    }

    fn compose(
        &self,
        to: &str,
        kind: &'static str,
        subject: &str,
        paragraphs: &[&str],
        action: Option<(&str, &str)>,
    ) {
        let mut text = String::new();
        let mut html = String::from(
            r#"<div style="font-family:system-ui,-apple-system,Segoe UI,Roboto,sans-serif;font-size:15px;line-height:1.5;color:#1f2023;max-width:560px">"#,
        );
        html.push_str(r#"<p style="font-weight:600;font-size:17px">RasterVeil</p>"#);
        for p in paragraphs {
            text.push_str(p);
            text.push_str("\n\n");
            html.push_str(&format!("<p>{}</p>", escape(p)));
        }
        if let Some((label, url)) = action {
            text.push_str(&format!("{label}: {url}\n\n"));
            html.push_str(&format!(
                r#"<p><a href="{u}" style="display:inline-block;background:#3b82f6;color:#fff;padding:10px 16px;border-radius:6px;text-decoration:none">{l}</a></p><p style="font-size:12px;color:#666">Or paste this link into your browser:<br>{u}</p>"#,
                u = escape(url),
                l = escape(label)
            ));
        }
        let footer = "You received this email because of activity on your RasterVeil account. If this wasn't you, you can ignore it or secure your account by changing your password.";
        text.push_str(footer);
        html.push_str(&format!(
            r#"<p style="font-size:12px;color:#666">{}</p></div>"#,
            escape(footer)
        ));
        self.send(Message {
            to: to.to_owned(),
            subject: subject.to_owned(),
            text,
            html,
            kind,
        });
    }

    pub fn verification(&self, to: &str, token: &str) {
        let url = format!("{}/#verify-email={token}", self.app_url);
        self.compose(to, "verify_email", "Confirm your email address", &["Welcome to RasterVeil. Confirm your email address to finish setting up your account. The link expires in 24 hours."], Some(("Confirm email", &url)));
    }

    pub fn already_registered(&self, to: &str) {
        let url = format!("{}/#account", self.app_url);
        self.compose(
            to,
            "already_registered",
            "Sign-up attempt for your account",
            &["Someone tried to create a RasterVeil account with this email address, but an account already exists. If it was you, sign in instead or reset your password from the sign-in screen.", "If it wasn't you, no action is needed."],
            Some(("Open RasterVeil", &url)),
        );
    }

    pub fn password_reset(&self, to: &str, token: &str) {
        let url = format!("{}/#reset-password={token}", self.app_url);
        self.compose(to, "reset_password", "Reset your password", &["We received a request to reset your RasterVeil password. The link expires in 1 hour and can be used once.", "If you didn't ask for this, ignore this email; your password stays the same."], Some(("Choose a new password", &url)));
    }

    pub fn password_changed(&self, to: &str) {
        self.compose(to, "password_changed", "Your password was changed", &["The password for your RasterVeil account was just changed and all other sessions were signed out.", "If you didn't do this, reset your password immediately from the sign-in screen."], None);
    }

    pub fn two_factor_changed(&self, to: &str, enabled: bool) {
        let (subject, body) = if enabled {
            (
                "Two-factor authentication turned on",
                "Two-factor authentication is now required when signing in to your RasterVeil account. Keep your recovery codes somewhere safe.",
            )
        } else {
            (
                "Two-factor authentication turned off",
                "Two-factor authentication was turned off for your RasterVeil account. If you didn't do this, change your password right away.",
            )
        };
        self.compose(to, "two_factor_changed", subject, &[body], None);
    }

    pub fn recovery_codes_regenerated(&self, to: &str) {
        self.compose(to, "recovery_codes", "New recovery codes generated", &["New two-factor recovery codes were generated for your RasterVeil account. Your previous codes no longer work."], None);
    }

    pub fn account_deleted(&self, to: &str) {
        self.compose(to, "account_deleted", "Your account was deleted", &["Your RasterVeil account and its cloud projects have been permanently deleted. Projects stored in your browser are not affected.", "Thank you for using RasterVeil."], None);
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

struct Worker {
    transport: EmailTransport,
    from: String,
    reply_to: Option<String>,
    http: Option<reqwest::Client>,
}

#[derive(Serialize)]
struct ResendEmail<'a> {
    from: &'a str,
    to: [&'a str; 1],
    subject: &'a str,
    html: &'a str,
    text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reply_to: Option<&'a str>,
}

impl Worker {
    async fn run(self, mut rx: mpsc::Receiver<Message>) {
        while let Some(msg) = rx.recv().await {
            match &self.transport {
                EmailTransport::Log => {
                    // Development transport: content is logged so links can be followed locally.
                    tracing::info!(kind = msg.kind, to = %msg.to, subject = %msg.subject, body = %msg.text, "email (log transport)");
                }
                EmailTransport::Resend { api_key } => self.deliver(api_key, &msg).await,
                EmailTransport::Disabled => {
                    tracing::warn!(kind = msg.kind, "email not sent: delivery is disabled")
                }
                EmailTransport::Memory(outbox) => {
                    if let Ok(mut m) = outbox.0.lock() {
                        m.push(msg);
                    }
                }
            }
        }
    }

    async fn deliver(&self, api_key: &str, msg: &Message) {
        let Some(http) = &self.http else {
            tracing::error!(kind = msg.kind, "email client unavailable");
            return;
        };
        let body = ResendEmail {
            from: &self.from,
            to: [&msg.to],
            subject: &msg.subject,
            html: &msg.html,
            text: &msg.text,
            reply_to: self.reply_to.as_deref(),
        };
        // One idempotency key per message so retries never send duplicates.
        let idem: String = random_bytes::<16>()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let mut delay = Duration::from_millis(500);
        for attempt in 1..=4u32 {
            let res = http
                .post("https://api.resend.com/emails")
                .bearer_auth(api_key)
                .header("Idempotency-Key", &idem)
                .json(&body)
                .send()
                .await;
            match res {
                Ok(r) if r.status().is_success() => {
                    tracing::info!(kind = msg.kind, attempt, "email sent");
                    return;
                }
                Ok(r) => {
                    let status = r.status();
                    let retryable = status.as_u16() == 429 || status.is_server_error();
                    tracing::warn!(
                        kind = msg.kind,
                        attempt,
                        status = status.as_u16(),
                        retryable,
                        "email delivery failed"
                    );
                    if !retryable {
                        return;
                    }
                }
                Err(e) => {
                    tracing::warn!(kind = msg.kind, attempt, error = %e.without_url(), "email delivery error")
                }
            }
            tokio::time::sleep(delay).await;
            delay *= 3;
        }
        tracing::error!(kind = msg.kind, "email delivery gave up after retries");
    }
}
