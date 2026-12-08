use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tower_sessions::Session;
use utoipa::ToSchema;

use super::{ErrorBody, UserDto, rfc3339};
use crate::audit;
use crate::auth::crypto;
use crate::auth::{self, AuthSession, CurrentUser, totp, user_by_id};
use crate::error::{AppError, AppResult, Json};
use crate::middleware::ClientIp;
use crate::ratelimit::Bucket;
use crate::routes::auth::verify_second_factor;
use crate::state::AppState;

/// Re-authentication for sensitive changes (rate limited per account).
async fn confirm_password(state: &AppState, cu: &CurrentUser, password: &str) -> AppResult<()> {
    state
        .limits
        .check(Bucket::Sensitive, &cu.user.id.to_string())?;
    if state
        .passwords
        .verify(password, Some(&cu.user.password_hash))
        .await?
    {
        Ok(())
    } else {
        Err(AppError::invalid_password())
    }
}

#[derive(Deserialize, ToSchema)]
pub struct UpdateAccount {
    pub display_name: String,
}

#[derive(Serialize, ToSchema)]
pub struct UserResponse {
    pub user: UserDto,
}

#[utoipa::path(patch, path = "/api/v1/account", tag = "account", request_body = UpdateAccount,
    responses((status = 200, body = UserResponse), (status = 400, body = ErrorBody), (status = 401, body = ErrorBody)))]
pub async fn update(
    State(state): State<AppState>,
    cu: CurrentUser,
    Json(req): Json<UpdateAccount>,
) -> AppResult<axum::Json<UserResponse>> {
    let name = req.display_name.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err(AppError::bad_request(
            "invalid_display_name",
            "Display names must be 1–80 characters.",
        ));
    }
    sqlx::query("UPDATE users SET display_name = $2, updated_at = now() WHERE id = $1")
        .bind(cu.user.id)
        .bind(name)
        .execute(&state.db)
        .await?;
    let user = user_by_id(&state.db, cu.user.id)
        .await?
        .ok_or_else(AppError::unauthorized)?;
    Ok(axum::Json(UserResponse {
        user: UserDto::from(&user),
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct ChangePassword {
    pub current_password: String,
    pub new_password: String,
}

/// Changes the password; every other session is signed out.
#[utoipa::path(post, path = "/api/v1/account/password", tag = "account", request_body = ChangePassword,
    responses((status = 204), (status = 400, body = ErrorBody), (status = 403, body = ErrorBody)))]
pub async fn change_password(
    State(state): State<AppState>,
    cu: CurrentUser,
    auth: AuthSession,
    session: Session,
    ip: ClientIp,
    Json(req): Json<ChangePassword>,
) -> AppResult<StatusCode> {
    confirm_password(&state, &cu, &req.current_password).await?;
    crypto::validate_new_password(&req.new_password)?;
    if req.new_password == req.current_password {
        return Err(AppError::bad_request(
            "password_unchanged",
            "Choose a password different from the current one.",
        ));
    }
    let hash = state.passwords.hash(&req.new_password).await?;
    let mut tx = state.db.begin().await?;
    sqlx::query("UPDATE users SET password_hash = $2, password_changed_at = now(), updated_at = now() WHERE id = $1").bind(cu.user.id).bind(&hash).execute(&mut *tx).await?;
    auth::rotate_security_stamp(&mut *tx, cu.user.id).await?;
    tx.commit().await?;
    auth::refresh_after_security_change(&state, &auth, &session, &cu).await?;
    state.mailer.password_changed(&cu.user.email);
    audit::record(
        &state.db,
        Some(cu.user.id),
        "password_changed",
        Some(ip),
        json!({}),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, ToSchema)]
pub struct PasswordConfirmation {
    pub password: String,
}

/// Permanently deletes the account, its sessions and its cloud projects.
#[utoipa::path(delete, path = "/api/v1/account", tag = "account", request_body = PasswordConfirmation,
    responses((status = 204), (status = 403, body = ErrorBody)))]
pub async fn delete(
    State(state): State<AppState>,
    cu: CurrentUser,
    auth: AuthSession,
    session: Session,
    ip: ClientIp,
    Json(req): Json<PasswordConfirmation>,
) -> AppResult<StatusCode> {
    confirm_password(&state, &cu, &req.password).await?;
    let mut tx = state.db.begin().await?;
    // Queue every stored object before the cascade removes the references.
    sqlx::query(
        "INSERT INTO storage_deletions (storage_key)
         SELECT v.storage_key FROM project_versions v JOIN projects p ON p.id = v.project_id WHERE p.owner_id = $1
         UNION SELECT thumbnail_key FROM projects WHERE owner_id = $1 AND thumbnail_key IS NOT NULL
         ON CONFLICT DO NOTHING",
    )
    .bind(cu.user.id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(cu.user.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    audit::record(
        &state.db,
        None,
        "account_deleted",
        Some(ip),
        json!({ "user": cu.user.id }),
    )
    .await;
    auth.logout().await.map_err(AppError::internal)?;
    drop(session);
    state.mailer.account_deleted(&cu.user.email);
    crate::maintenance::process_deletions(&state).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Machine-readable copy of the account's data (no secrets or hashes).
#[utoipa::path(get, path = "/api/v1/account/export", tag = "account", responses((status = 200, description = "JSON export")))]
pub async fn export(
    State(state): State<AppState>,
    cu: CurrentUser,
) -> AppResult<impl IntoResponse> {
    let u = &cu.user;
    let prefs: Option<Value> =
        sqlx::query_scalar("SELECT data FROM user_preferences WHERE user_id = $1")
            .bind(u.id)
            .fetch_optional(&state.db)
            .await?;
    let sessions: Vec<(time::OffsetDateTime, time::OffsetDateTime, Option<String>)> = sqlx::query_as("SELECT created_at, last_seen_at, user_agent FROM user_sessions WHERE user_id = $1 ORDER BY created_at").bind(u.id).fetch_all(&state.db).await?;
    let projects: Vec<ExportProject> =
        sqlx::query_as("SELECT id, title, width, height, current_version, size_bytes, created_at, updated_at FROM projects WHERE owner_id = $1 ORDER BY created_at").bind(u.id).fetch_all(&state.db).await?;
    let versions: Vec<(uuid::Uuid, i32, i64, Vec<u8>, time::OffsetDateTime)> =
        sqlx::query_as("SELECT v.project_id, v.version, v.size_bytes, v.sha256, v.created_at FROM project_versions v JOIN projects p ON p.id = v.project_id WHERE p.owner_id = $1 ORDER BY v.project_id, v.version").bind(u.id).fetch_all(&state.db).await?;
    let events: Vec<(String, Option<String>, time::OffsetDateTime)> = sqlx::query_as("SELECT event, ip, created_at FROM audit_events WHERE user_id = $1 ORDER BY created_at DESC LIMIT 1000").bind(u.id).fetch_all(&state.db).await?;
    let body = json!({
        "exported_at": rfc3339(time::OffsetDateTime::now_utc()),
        "account": { "id": u.id, "email": u.email, "display_name": u.display_name, "email_verified": u.email_verified_at.is_some(), "two_factor_enabled": u.totp_enabled, "created_at": rfc3339(u.created_at) },
        "preferences": prefs.unwrap_or_else(|| json!({})),
        "sessions": sessions.iter().map(|(c, s, ua)| json!({ "created_at": rfc3339(*c), "last_seen_at": rfc3339(*s), "user_agent": ua })).collect::<Vec<_>>(),
        "projects": projects.iter().map(|(id, title, w, h, cur, size, c, up)| json!({
            "id": id, "title": title, "width": w, "height": h, "current_version": cur, "size_bytes": size, "created_at": rfc3339(*c), "updated_at": rfc3339(*up),
            "versions": versions.iter().filter(|v| v.0 == *id).map(|v| json!({ "version": v.1, "size_bytes": v.2, "sha256": hex(&v.3), "created_at": rfc3339(v.4) })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "security_events": events.iter().map(|(e, ip, t)| json!({ "event": e, "ip": ip, "at": rfc3339(*t) })).collect::<Vec<_>>(),
    });
    Ok((
        [(
            header::CONTENT_DISPOSITION,
            "attachment; filename=\"rasterveil-account-export.json\"",
        )],
        axum::Json(body),
    ))
}

type ExportProject = (
    uuid::Uuid,
    String,
    i32,
    i32,
    i32,
    i64,
    time::OffsetDateTime,
    time::OffsetDateTime,
);

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[derive(Serialize, ToSchema)]
pub struct StorageUsage {
    pub used_bytes: i64,
    pub quota_bytes: i64,
    pub max_upload_bytes: u64,
}

#[utoipa::path(get, path = "/api/v1/account/storage", tag = "account", responses((status = 200, body = StorageUsage)))]
pub async fn storage(
    State(state): State<AppState>,
    cu: CurrentUser,
) -> AppResult<axum::Json<StorageUsage>> {
    let used: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(size_bytes), 0)::bigint FROM projects WHERE owner_id = $1",
    )
    .bind(cu.user.id)
    .fetch_one(&state.db)
    .await?;
    Ok(axum::Json(StorageUsage {
        used_bytes: used,
        quota_bytes: state.config.user_quota_bytes,
        max_upload_bytes: state.config.max_upload_bytes,
    }))
}

// ------------------------------------------------------------------ 2FA

#[derive(Serialize, ToSchema)]
pub struct TotpSetup {
    /// Base32 secret for manual entry.
    pub secret: String,
    pub otpauth_uri: String,
    /// QR code of `otpauth_uri` as an SVG document.
    pub qr_svg: String,
}

/// Starts enrollment; nothing changes until `enable` confirms a code.
#[utoipa::path(post, path = "/api/v1/account/2fa/setup", tag = "account", request_body = PasswordConfirmation,
    responses((status = 200, body = TotpSetup), (status = 403, body = ErrorBody), (status = 409, body = ErrorBody)))]
pub async fn totp_setup(
    State(state): State<AppState>,
    cu: CurrentUser,
    Json(req): Json<PasswordConfirmation>,
) -> AppResult<axum::Json<TotpSetup>> {
    confirm_password(&state, &cu, &req.password).await?;
    if cu.user.totp_enabled {
        return Err(AppError::conflict(
            "already_enabled",
            "Two-factor authentication is already on.",
        ));
    }
    let secret = crypto::random_bytes::<20>();
    let sealed = state.secrets.seal(&secret, cu.user.id.as_bytes())?;
    sqlx::query("INSERT INTO two_factor (user_id, secret_enc) VALUES ($1, $2) ON CONFLICT (user_id) DO UPDATE SET secret_enc = EXCLUDED.secret_enc, enabled_at = NULL, last_used_step = 0, created_at = now()")
        .bind(cu.user.id)
        .bind(sealed)
        .execute(&state.db)
        .await?;
    let e = totp::enrollment(&secret, &cu.user.email)?;
    Ok(axum::Json(TotpSetup {
        secret: e.secret_base32,
        otpauth_uri: e.uri,
        qr_svg: e.qr_svg,
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct CodeRequest {
    pub code: String,
}

#[derive(Serialize, ToSchema)]
pub struct RecoveryCodes {
    pub recovery_codes: Vec<String>,
}

async fn replace_recovery_codes(
    tx: &mut sqlx::PgConnection,
    user: uuid::Uuid,
) -> AppResult<Vec<String>> {
    sqlx::query("DELETE FROM recovery_codes WHERE user_id = $1")
        .bind(user)
        .execute(&mut *tx)
        .await?;
    let codes: Vec<String> = (0..10).map(|_| crypto::new_recovery_code()).collect();
    for c in &codes {
        sqlx::query("INSERT INTO recovery_codes (user_id, code_hash) VALUES ($1, $2)")
            .bind(user)
            .bind(crypto::recovery_code_hash(c).to_vec())
            .execute(&mut *tx)
            .await?;
    }
    Ok(codes)
}

/// Confirms enrollment with a current code; returns single-use recovery codes.
#[utoipa::path(post, path = "/api/v1/account/2fa/enable", tag = "account", request_body = CodeRequest,
    responses((status = 200, body = RecoveryCodes), (status = 400, body = ErrorBody)))]
pub async fn totp_enable(
    State(state): State<AppState>,
    cu: CurrentUser,
    auth: AuthSession,
    session: Session,
    ip: ClientIp,
    Json(req): Json<CodeRequest>,
) -> AppResult<axum::Json<RecoveryCodes>> {
    state
        .limits
        .check(Bucket::SecondFactor, &cu.user.id.to_string())?;
    let row: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT secret_enc FROM two_factor WHERE user_id = $1 AND enabled_at IS NULL",
    )
    .bind(cu.user.id)
    .fetch_optional(&state.db)
    .await?;
    let Some(sealed) = row else {
        return Err(AppError::bad_request(
            "no_enrollment",
            "Start the setup again.",
        ));
    };
    let secret = state.secrets.open(&sealed, cu.user.id.as_bytes())?;
    let t = totp::build(&secret, &cu.user.email)?;
    let now = u64::try_from(time::OffsetDateTime::now_utc().unix_timestamp()).unwrap_or(0);
    let Some(step) = totp::verify(&t, &req.code, now, 0) else {
        return Err(AppError::bad_request(
            "invalid_code",
            "That code is not valid. Check the time on your device and try again.",
        ));
    };
    let mut tx = state.db.begin().await?;
    sqlx::query("UPDATE two_factor SET enabled_at = now(), last_used_step = $2 WHERE user_id = $1")
        .bind(cu.user.id)
        .bind(step)
        .execute(&mut *tx)
        .await?;
    let codes = replace_recovery_codes(&mut tx, cu.user.id).await?;
    auth::rotate_security_stamp(&mut *tx, cu.user.id).await?;
    tx.commit().await?;
    auth::refresh_after_security_change(&state, &auth, &session, &cu).await?;
    state.mailer.two_factor_changed(&cu.user.email, true);
    audit::record(
        &state.db,
        Some(cu.user.id),
        "2fa_enabled",
        Some(ip),
        json!({}),
    )
    .await;
    Ok(axum::Json(RecoveryCodes {
        recovery_codes: codes,
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct DisableTotp {
    pub password: String,
    /// Authenticator code or a recovery code.
    pub code: String,
}

#[utoipa::path(post, path = "/api/v1/account/2fa/disable", tag = "account", request_body = DisableTotp,
    responses((status = 204), (status = 400, body = ErrorBody), (status = 403, body = ErrorBody)))]
pub async fn totp_disable(
    State(state): State<AppState>,
    cu: CurrentUser,
    auth: AuthSession,
    session: Session,
    ip: ClientIp,
    Json(req): Json<DisableTotp>,
) -> AppResult<StatusCode> {
    confirm_password(&state, &cu, &req.password).await?;
    let is_totp =
        req.code.chars().filter(|c| c.is_ascii_digit()).count() == 6 && req.code.trim().len() <= 7;
    let ok = verify_second_factor(
        &state,
        cu.user.id,
        &cu.user.email,
        is_totp.then_some(req.code.as_str()),
        (!is_totp).then_some(req.code.as_str()),
    )
    .await?;
    if !ok {
        return Err(AppError::bad_request(
            "invalid_code",
            "That code is not valid.",
        ));
    }
    let mut tx = state.db.begin().await?;
    sqlx::query("DELETE FROM two_factor WHERE user_id = $1")
        .bind(cu.user.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM recovery_codes WHERE user_id = $1")
        .bind(cu.user.id)
        .execute(&mut *tx)
        .await?;
    auth::rotate_security_stamp(&mut *tx, cu.user.id).await?;
    tx.commit().await?;
    auth::refresh_after_security_change(&state, &auth, &session, &cu).await?;
    state.mailer.two_factor_changed(&cu.user.email, false);
    audit::record(
        &state.db,
        Some(cu.user.id),
        "2fa_disabled",
        Some(ip),
        json!({}),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(post, path = "/api/v1/account/2fa/recovery-codes", tag = "account", request_body = PasswordConfirmation,
    responses((status = 200, body = RecoveryCodes), (status = 403, body = ErrorBody)))]
pub async fn regenerate_recovery_codes(
    State(state): State<AppState>,
    cu: CurrentUser,
    ip: ClientIp,
    Json(req): Json<PasswordConfirmation>,
) -> AppResult<axum::Json<RecoveryCodes>> {
    confirm_password(&state, &cu, &req.password).await?;
    if !cu.user.totp_enabled {
        return Err(AppError::bad_request(
            "not_enabled",
            "Turn on two-factor authentication first.",
        ));
    }
    let mut tx = state.db.begin().await?;
    let codes = replace_recovery_codes(&mut tx, cu.user.id).await?;
    tx.commit().await?;
    state.mailer.recovery_codes_regenerated(&cu.user.email);
    audit::record(
        &state.db,
        Some(cu.user.id),
        "recovery_codes_regenerated",
        Some(ip),
        json!({}),
    )
    .await;
    Ok(axum::Json(RecoveryCodes {
        recovery_codes: codes,
    }))
}

// ------------------------------------------------------------------ preferences

const MAX_PREFERENCES_BYTES: usize = 16 * 1024;

#[derive(Serialize, Deserialize, ToSchema)]
pub struct Preferences {
    #[schema(value_type = Object)]
    pub preferences: Value,
}

#[utoipa::path(get, path = "/api/v1/preferences", tag = "account", responses((status = 200, body = Preferences)))]
pub async fn get_preferences(
    State(state): State<AppState>,
    cu: CurrentUser,
) -> AppResult<axum::Json<Preferences>> {
    let data: Option<Value> =
        sqlx::query_scalar("SELECT data FROM user_preferences WHERE user_id = $1")
            .bind(cu.user.id)
            .fetch_optional(&state.db)
            .await?;
    Ok(axum::Json(Preferences {
        preferences: data.unwrap_or_else(|| json!({})),
    }))
}

#[utoipa::path(put, path = "/api/v1/preferences", tag = "account", request_body = Preferences,
    responses((status = 200, body = Preferences), (status = 400, body = ErrorBody)))]
pub async fn put_preferences(
    State(state): State<AppState>,
    cu: CurrentUser,
    Json(req): Json<Preferences>,
) -> AppResult<axum::Json<Preferences>> {
    if !req.preferences.is_object() {
        return Err(AppError::bad_request(
            "invalid_preferences",
            "Preferences must be a JSON object.",
        ));
    }
    if serde_json::to_vec(&req.preferences)
        .map(|v| v.len())
        .unwrap_or(usize::MAX)
        > MAX_PREFERENCES_BYTES
    {
        return Err(AppError::bad_request(
            "preferences_too_large",
            "Preferences are limited to 16 KiB.",
        ));
    }
    sqlx::query("INSERT INTO user_preferences (user_id, data) VALUES ($1, $2) ON CONFLICT (user_id) DO UPDATE SET data = EXCLUDED.data, updated_at = now()")
        .bind(cu.user.id)
        .bind(&req.preferences)
        .execute(&state.db)
        .await?;
    Ok(axum::Json(req))
}
