use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::Serialize;
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{ErrorBody, rfc3339};
use crate::audit;
use crate::auth::CurrentUser;
use crate::error::{AppError, AppResult};
use crate::middleware::ClientIp;
use crate::state::AppState;

/// A signed-in device. `id` is a public handle, never the session cookie value.
#[derive(Serialize, ToSchema)]
pub struct SessionDto {
    pub id: Uuid,
    pub created_at: String,
    pub last_seen_at: String,
    pub user_agent: Option<String>,
    pub current: bool,
}

#[utoipa::path(get, path = "/api/v1/sessions", tag = "sessions", responses((status = 200, body = Vec<SessionDto>)))]
pub async fn list(
    State(state): State<AppState>,
    cu: CurrentUser,
) -> AppResult<axum::Json<Vec<SessionDto>>> {
    let rows: Vec<(Uuid, time::OffsetDateTime, time::OffsetDateTime, Option<String>)> =
        sqlx::query_as("SELECT id, created_at, last_seen_at, user_agent FROM user_sessions WHERE user_id = $1 AND created_at > now() - interval '30 days' ORDER BY last_seen_at DESC").bind(cu.user.id).fetch_all(&state.db).await?;
    Ok(axum::Json(
        rows.into_iter()
            .map(|(id, c, s, ua)| SessionDto {
                id,
                created_at: rfc3339(c),
                last_seen_at: rfc3339(s),
                user_agent: ua,
                current: id == cu.session_id,
            })
            .collect(),
    ))
}

/// Signs out one other device (takes effect on its next request).
#[utoipa::path(delete, path = "/api/v1/sessions/{id}", tag = "sessions", params(("id" = Uuid, Path)),
    responses((status = 204), (status = 400, body = ErrorBody), (status = 404, body = ErrorBody)))]
pub async fn revoke(
    State(state): State<AppState>,
    cu: CurrentUser,
    ip: ClientIp,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    if id == cu.session_id {
        return Err(AppError::bad_request(
            "current_session",
            "Use Sign out to end the current session.",
        ));
    }
    let n = sqlx::query("DELETE FROM user_sessions WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(cu.user.id)
        .execute(&state.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::not_found());
    }
    audit::record(
        &state.db,
        Some(cu.user.id),
        "session_revoked",
        Some(ip),
        json!({}),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, ToSchema)]
pub struct RevokedCount {
    pub revoked: u64,
}

#[utoipa::path(post, path = "/api/v1/sessions/revoke-others", tag = "sessions", responses((status = 200, body = RevokedCount)))]
pub async fn revoke_others(
    State(state): State<AppState>,
    cu: CurrentUser,
    ip: ClientIp,
) -> AppResult<axum::Json<RevokedCount>> {
    let n = sqlx::query("DELETE FROM user_sessions WHERE user_id = $1 AND id <> $2")
        .bind(cu.user.id)
        .bind(cu.session_id)
        .execute(&state.db)
        .await?
        .rows_affected();
    audit::record(
        &state.db,
        Some(cu.user.id),
        "sessions_revoked",
        Some(ip),
        json!({ "count": n }),
    )
    .await;
    Ok(axum::Json(RevokedCount { revoked: n }))
}
