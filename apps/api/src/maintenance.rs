//! Periodic cleanup: expired sessions and tokens, old audit events, queued
//! object deletions, abandoned uploads and idle rate-limit keys.

use std::time::Duration;
use tower_sessions::ExpiredDeletion;
use tower_sessions_sqlx_store::PostgresStore;

use crate::state::AppState;

/// Deletes queued storage objects; failures stay queued for the next run.
pub async fn process_deletions(state: &AppState) {
    let keys: Vec<String> = match sqlx::query_scalar(
        "SELECT storage_key FROM storage_deletions ORDER BY queued_at LIMIT 500",
    )
    .fetch_all(&state.db)
    .await
    {
        Ok(k) => k,
        Err(e) => {
            tracing::warn!(error = %e, "reading deletion queue failed");
            return;
        }
    };
    for key in keys {
        match state.storage.delete(&key).await {
            Ok(()) => {
                let _ = sqlx::query("DELETE FROM storage_deletions WHERE storage_key = $1")
                    .bind(&key)
                    .execute(&state.db)
                    .await;
            }
            Err(_) => {
                let _ = sqlx::query(
                    "UPDATE storage_deletions SET attempts = attempts + 1 WHERE storage_key = $1",
                )
                .bind(&key)
                .execute(&state.db)
                .await;
            }
        }
    }
}

async fn run_once(state: &AppState, sessions: &PostgresStore) {
    if let Err(e) = sessions.delete_expired().await {
        tracing::warn!(error = %e, "expired session cleanup failed");
    }
    let statements = [
        "DELETE FROM user_sessions WHERE created_at < now() - interval '30 days' OR last_seen_at < now() - interval '14 days'",
        "DELETE FROM email_tokens WHERE expires_at < now() - interval '7 days'",
        "DELETE FROM audit_events WHERE created_at < now() - interval '180 days'",
        // Abandoned enrollments that were never confirmed.
        "DELETE FROM two_factor WHERE enabled_at IS NULL AND created_at < now() - interval '1 day'",
    ];
    for sql in statements {
        if let Err(e) = sqlx::query(sql).execute(&state.db).await {
            tracing::warn!(error = %e, "maintenance statement failed");
        }
    }
    process_deletions(state).await;
    let swept = state.storage.sweep_tmp(Duration::from_secs(3600)).await;
    if swept > 0 {
        tracing::info!(swept, "removed abandoned upload files");
    }
    state.limits.sweep();
}

pub fn spawn(state: AppState, sessions: PostgresStore) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(600));
        loop {
            tick.tick().await;
            run_once(&state, &sessions).await;
        }
    });
}
