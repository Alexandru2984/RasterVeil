//! Security audit trail. Never records passwords, tokens or codes.

use serde_json::Value;
use sqlx::PgExecutor;
use uuid::Uuid;

use crate::middleware::ClientIp;

pub async fn record(
    db: impl PgExecutor<'_>,
    user: Option<Uuid>,
    event: &str,
    ip: Option<ClientIp>,
    details: Value,
) {
    let r = sqlx::query(
        "INSERT INTO audit_events (user_id, event, ip, details) VALUES ($1, $2, $3, $4)",
    )
    .bind(user)
    .bind(event)
    .bind(ip.map(|i| i.0.to_string()))
    .bind(details)
    .execute(db)
    .await;
    if let Err(e) = r {
        tracing::warn!(event, error = %e, "audit write failed");
    }
}
