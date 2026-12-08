use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::{Duration, OffsetDateTime};
use tower_sessions::Session;
use utoipa::ToSchema;
use uuid::Uuid;

use super::{ErrorBody, MessageDto, UserDto};
use crate::audit;
use crate::auth::crypto::{self, MAX_PASSWORD_BYTES};
use crate::auth::{
    self, AuthSession, Credentials, CurrentUser, normalize_email, totp, user_by_email, user_by_id,
    validate_email,
};
use crate::error::{AppError, AppResult, Json};
use crate::middleware::{ClientIp, user_agent};
use crate::ratelimit::Bucket;
use crate::state::AppState;

pub const VERIFY_TTL: Duration = Duration::hours(24);
pub const RESET_TTL: Duration = Duration::hours(1);

#[derive(Serialize, ToSchema)]
pub struct MeResponse {
    pub user: Option<UserDto>,
}

/// Current session state. Anonymous visitors get `user: null` (not an error).
#[utoipa::path(get, path = "/api/v1/auth/me", tag = "auth", responses((status = 200, body = MeResponse)))]
pub async fn me(
    State(state): State<AppState>,
    auth: AuthSession,
    session: Session,
) -> AppResult<axum::Json<MeResponse>> {
    if auth.user().await.is_none() {
        return Ok(axum::Json(MeResponse { user: None }));
    }
    match auth::resolve_current(&state, auth, session).await {
        Ok(cu) => Ok(axum::Json(MeResponse {
            user: Some(UserDto::from(&cu.user)),
        })),
        Err(e) if e.code == "unauthenticated" => Ok(axum::Json(MeResponse { user: None })),
        Err(e) => Err(e),
    }
}

fn email_available(state: &AppState) -> AppResult<()> {
    if state.config.email.delivers() {
        Ok(())
    } else {
        Err(AppError::unavailable(
            "Email delivery is not configured on this server yet.",
        ))
    }
}

#[derive(Deserialize, ToSchema)]
pub struct RegisterRequest {
    pub email: String,
    pub password: String,
    pub display_name: String,
}

const REGISTER_MESSAGE: &str =
    "Check your inbox: we sent a link to confirm your email address. Then sign in.";

/// Creates an account. The response is identical whether or not the address
/// is already registered (no account enumeration); existing owners get a
/// notice by email instead.
#[utoipa::path(post, path = "/api/v1/auth/register", tag = "auth", request_body = RegisterRequest,
    responses((status = 202, body = MessageDto), (status = 400, body = ErrorBody), (status = 429, body = ErrorBody)))]
pub async fn register(
    State(state): State<AppState>,
    ip: ClientIp,
    Json(req): Json<RegisterRequest>,
) -> AppResult<impl IntoResponse> {
    if !state.config.registration_enabled {
        return Err(AppError::forbidden("Registration is currently closed.")
            .with_details(json!({ "reason": "registration_closed" })));
    }
    state.limits.check(Bucket::Register, &ip.key())?;
    let email = validate_email(&req.email)?;
    let name = req.display_name.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err(AppError::bad_request(
            "invalid_display_name",
            "Display names must be 1–80 characters.",
        ));
    }
    crypto::validate_new_password(&req.password)?;
    let normalized = normalize_email(&email);
    // Hash before checking existence so both paths cost the same.
    let hash = state.passwords.hash(&req.password).await?;

    let id = Uuid::now_v7();
    let inserted = sqlx::query("INSERT INTO users (id, email, email_normalized, display_name, password_hash, security_stamp) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (email_normalized) DO NOTHING")
        .bind(id)
        .bind(&email)
        .bind(&normalized)
        .bind(name)
        .bind(&hash)
        .bind(crypto::random_bytes::<32>().to_vec())
        .execute(&state.db)
        .await?
        .rows_affected()
        == 1;

    if inserted {
        let (token, hash) = crypto::new_token();
        sqlx::query("INSERT INTO email_tokens (token_hash, user_id, purpose, expires_at) VALUES ($1, $2, 'verify_email', $3)").bind(hash.to_vec()).bind(id).bind(OffsetDateTime::now_utc() + VERIFY_TTL).execute(&state.db).await?;
        state.mailer.verification(&email, &token);
        audit::record(&state.db, Some(id), "register", Some(ip), json!({})).await;
    } else if state
        .limits
        .check(Bucket::EmailAccount, &normalized)
        .is_ok()
        && let Some(existing) = user_by_email(&state.db, &normalized).await?
    {
        // Notify the address on file, not the variant that was typed.
        state.mailer.already_registered(&existing.email);
    }
    Ok((StatusCode::ACCEPTED, MessageDto::new(REGISTER_MESSAGE)))
}

#[derive(Deserialize, ToSchema)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Serialize, ToSchema)]
pub struct LoginResponse {
    pub user: Option<UserDto>,
    /// When true, finish signing in with `POST /api/v1/auth/login/2fa`.
    pub two_factor_required: bool,
}

#[utoipa::path(post, path = "/api/v1/auth/login", tag = "auth", request_body = LoginRequest,
    responses((status = 200, body = LoginResponse), (status = 401, body = ErrorBody), (status = 429, body = ErrorBody)))]
pub async fn login(
    State(state): State<AppState>,
    auth: AuthSession,
    session: Session,
    ip: ClientIp,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> AppResult<axum::Json<LoginResponse>> {
    let normalized = normalize_email(&req.email);
    state.limits.check(Bucket::LoginIp, &ip.key())?;
    state.limits.check(Bucket::LoginAccount, &normalized)?;
    if req.password.len() > MAX_PASSWORD_BYTES || req.email.len() > 254 {
        return Err(invalid_credentials());
    }
    let user = auth
        .authenticate(Credentials {
            email: req.email,
            password: req.password,
        })
        .await
        .map_err(AppError::internal)?;
    let Some(user) = user else {
        audit::record(&state.db, None, "login_failed", Some(ip), json!({})).await;
        return Err(invalid_credentials());
    };
    if user.totp_enabled {
        auth::set_pending_2fa(&session, user.id).await?;
        return Ok(axum::Json(LoginResponse {
            user: None,
            two_factor_required: true,
        }));
    }
    auth::complete_login(&state, &auth, &session, &user, user_agent(&headers)).await?;
    audit::record(
        &state.db,
        Some(user.id),
        "login",
        Some(ip),
        json!({ "second_factor": false }),
    )
    .await;
    Ok(axum::Json(LoginResponse {
        user: Some(UserDto::from(&user)),
        two_factor_required: false,
    }))
}

fn invalid_credentials() -> AppError {
    AppError::new(
        StatusCode::UNAUTHORIZED,
        "invalid_credentials",
        "Incorrect email or password.",
    )
}

#[derive(Deserialize, ToSchema)]
pub struct SecondFactorRequest {
    /// 6-digit authenticator code.
    pub code: Option<String>,
    /// One of the account's single-use recovery codes.
    pub recovery_code: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct SecondFactorResponse {
    pub user: UserDto,
}

/// Verifies a TOTP or recovery code. Returns the matched step for TOTP after
/// recording it atomically (replay protection), or consumes a recovery code.
pub async fn verify_second_factor(
    state: &AppState,
    user_id: Uuid,
    account: &str,
    code: Option<&str>,
    recovery: Option<&str>,
) -> AppResult<bool> {
    if let Some(code) = code {
        let row: Option<(Vec<u8>, i64)> = sqlx::query_as("SELECT secret_enc, last_used_step FROM two_factor WHERE user_id = $1 AND enabled_at IS NOT NULL").bind(user_id).fetch_optional(&state.db).await?;
        let Some((sealed, last)) = row else {
            return Ok(false);
        };
        let secret = state.secrets.open(&sealed, user_id.as_bytes())?;
        let t = totp::build(&secret, account)?;
        let now = u64::try_from(OffsetDateTime::now_utc().unix_timestamp()).unwrap_or(0);
        let Some(step) = totp::verify(&t, code, now, last) else {
            return Ok(false);
        };
        let updated = sqlx::query(
            "UPDATE two_factor SET last_used_step = $2 WHERE user_id = $1 AND last_used_step < $2",
        )
        .bind(user_id)
        .bind(step)
        .execute(&state.db)
        .await?
        .rows_affected();
        return Ok(updated == 1);
    }
    if let Some(rc) = recovery {
        if rc.len() > 64 {
            return Ok(false);
        }
        let used = sqlx::query("UPDATE recovery_codes SET used_at = now() WHERE user_id = $1 AND code_hash = $2 AND used_at IS NULL").bind(user_id).bind(crypto::recovery_code_hash(rc).to_vec()).execute(&state.db).await?.rows_affected();
        return Ok(used == 1);
    }
    Ok(false)
}

#[utoipa::path(post, path = "/api/v1/auth/login/2fa", tag = "auth", request_body = SecondFactorRequest,
    responses((status = 200, body = SecondFactorResponse), (status = 401, body = ErrorBody), (status = 429, body = ErrorBody)))]
pub async fn login_2fa(
    State(state): State<AppState>,
    auth: AuthSession,
    session: Session,
    ip: ClientIp,
    headers: HeaderMap,
    Json(req): Json<SecondFactorRequest>,
) -> AppResult<axum::Json<SecondFactorResponse>> {
    let Some(user_id) = auth::take_pending_2fa(&session, false).await? else {
        return Err(AppError::new(
            StatusCode::UNAUTHORIZED,
            "login_expired",
            "The sign-in attempt expired. Enter your password again.",
        ));
    };
    state
        .limits
        .check(Bucket::SecondFactor, &user_id.to_string())?;
    state.limits.check(Bucket::LoginIp, &ip.key())?;
    let user = user_by_id(&state.db, user_id)
        .await?
        .filter(|u| u.status == "active")
        .ok_or_else(AppError::unauthorized)?;
    let ok = verify_second_factor(
        &state,
        user.id,
        &user.email,
        req.code.as_deref(),
        req.recovery_code.as_deref(),
    )
    .await?;
    if !ok {
        audit::record(
            &state.db,
            Some(user.id),
            "login_2fa_failed",
            Some(ip),
            json!({}),
        )
        .await;
        return Err(AppError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_code",
            "That code is not valid.",
        ));
    }
    auth::complete_login(&state, &auth, &session, &user, user_agent(&headers)).await?;
    audit::record(
        &state.db,
        Some(user.id),
        "login",
        Some(ip),
        json!({ "second_factor": if req.code.is_some() { "totp" } else { "recovery_code" } }),
    )
    .await;
    Ok(axum::Json(SecondFactorResponse {
        user: UserDto::from(&user),
    }))
}

#[utoipa::path(post, path = "/api/v1/auth/logout", tag = "auth", responses((status = 204)))]
pub async fn logout(
    State(state): State<AppState>,
    mut auth: AuthSession,
    session: Session,
) -> AppResult<StatusCode> {
    auth::logout(&state, &mut auth, &session).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, ToSchema)]
pub struct TokenRequest {
    pub token: String,
}

/// Atomically consumes a token: valid, unexpired, unused, right purpose.
async fn consume_token(state: &AppState, token: &str, purpose: &str) -> AppResult<Option<Uuid>> {
    if token.len() > 128 {
        return Ok(None);
    }
    Ok(sqlx::query_scalar("UPDATE email_tokens SET consumed_at = now() WHERE token_hash = $1 AND purpose = $2 AND consumed_at IS NULL AND expires_at > now() RETURNING user_id")
        .bind(crypto::token_hash(token).to_vec())
        .bind(purpose)
        .fetch_optional(&state.db)
        .await?)
}

#[utoipa::path(post, path = "/api/v1/auth/verify-email", tag = "auth", request_body = TokenRequest,
    responses((status = 200, body = MessageDto), (status = 400, body = ErrorBody)))]
pub async fn verify_email(
    State(state): State<AppState>,
    ip: ClientIp,
    Json(req): Json<TokenRequest>,
) -> AppResult<axum::Json<MessageDto>> {
    state.limits.check(Bucket::EmailIp, &ip.key())?;
    let Some(user_id) = consume_token(&state, &req.token, "verify_email").await? else {
        return Err(AppError::bad_request(
            "invalid_token",
            "This confirmation link is invalid or has expired. Sign in and request a new one.",
        ));
    };
    sqlx::query("UPDATE users SET email_verified_at = COALESCE(email_verified_at, now()), updated_at = now() WHERE id = $1").bind(user_id).execute(&state.db).await?;
    sqlx::query("UPDATE email_tokens SET consumed_at = now() WHERE user_id = $1 AND purpose = 'verify_email' AND consumed_at IS NULL").bind(user_id).execute(&state.db).await?;
    audit::record(
        &state.db,
        Some(user_id),
        "email_verified",
        Some(ip),
        json!({}),
    )
    .await;
    Ok(MessageDto::new(
        "Your email address is confirmed. Thank you!",
    ))
}

#[utoipa::path(post, path = "/api/v1/auth/resend-verification", tag = "auth",
    responses((status = 202, body = MessageDto), (status = 401, body = ErrorBody), (status = 429, body = ErrorBody)))]
pub async fn resend_verification(
    State(state): State<AppState>,
    cu: CurrentUser,
    ip: ClientIp,
) -> AppResult<impl IntoResponse> {
    if cu.user.email_verified_at.is_some() {
        return Ok((
            StatusCode::OK,
            MessageDto::new("Your email address is already confirmed."),
        ));
    }
    email_available(&state)?;
    state.limits.check(Bucket::EmailIp, &ip.key())?;
    state
        .limits
        .check(Bucket::EmailAccount, &cu.user.id.to_string())?;
    sqlx::query("UPDATE email_tokens SET consumed_at = now() WHERE user_id = $1 AND purpose = 'verify_email' AND consumed_at IS NULL").bind(cu.user.id).execute(&state.db).await?;
    let (token, hash) = crypto::new_token();
    sqlx::query("INSERT INTO email_tokens (token_hash, user_id, purpose, expires_at) VALUES ($1, $2, 'verify_email', $3)").bind(hash.to_vec()).bind(cu.user.id).bind(OffsetDateTime::now_utc() + VERIFY_TTL).execute(&state.db).await?;
    state.mailer.verification(&cu.user.email, &token);
    Ok((
        StatusCode::ACCEPTED,
        MessageDto::new("We sent a new confirmation link. It expires in 24 hours."),
    ))
}

#[derive(Deserialize, ToSchema)]
pub struct ForgotRequest {
    pub email: String,
}

const FORGOT_MESSAGE: &str = "If an account exists for that address, we sent a link to reset the password. It expires in 1 hour.";

#[utoipa::path(post, path = "/api/v1/auth/forgot-password", tag = "auth", request_body = ForgotRequest,
    responses((status = 202, body = MessageDto), (status = 429, body = ErrorBody)))]
pub async fn forgot_password(
    State(state): State<AppState>,
    ip: ClientIp,
    Json(req): Json<ForgotRequest>,
) -> AppResult<impl IntoResponse> {
    email_available(&state)?;
    state.limits.check(Bucket::EmailIp, &ip.key())?;
    let normalized = normalize_email(&req.email);
    if normalized.len() <= 254
        && let Some(user) = user_by_email(&state.db, &normalized)
            .await?
            .filter(|u| u.status == "active")
        && state
            .limits
            .check(Bucket::EmailAccount, &normalized)
            .is_ok()
    {
        sqlx::query("UPDATE email_tokens SET consumed_at = now() WHERE user_id = $1 AND purpose = 'reset_password' AND consumed_at IS NULL").bind(user.id).execute(&state.db).await?;
        let (token, hash) = crypto::new_token();
        sqlx::query("INSERT INTO email_tokens (token_hash, user_id, purpose, expires_at) VALUES ($1, $2, 'reset_password', $3)").bind(hash.to_vec()).bind(user.id).bind(OffsetDateTime::now_utc() + RESET_TTL).execute(&state.db).await?;
        state.mailer.password_reset(&user.email, &token);
        audit::record(
            &state.db,
            Some(user.id),
            "password_reset_requested",
            Some(ip),
            json!({}),
        )
        .await;
    }
    Ok((StatusCode::ACCEPTED, MessageDto::new(FORGOT_MESSAGE)))
}

#[derive(Deserialize, ToSchema)]
pub struct ResetRequest {
    pub token: String,
    pub password: String,
}

/// Sets a new password from a reset link and signs out every session.
#[utoipa::path(post, path = "/api/v1/auth/reset-password", tag = "auth", request_body = ResetRequest,
    responses((status = 200, body = MessageDto), (status = 400, body = ErrorBody)))]
pub async fn reset_password(
    State(state): State<AppState>,
    ip: ClientIp,
    Json(req): Json<ResetRequest>,
) -> AppResult<axum::Json<MessageDto>> {
    state.limits.check(Bucket::EmailIp, &ip.key())?;
    crypto::validate_new_password(&req.password)?;
    let Some(user_id) = consume_token(&state, &req.token, "reset_password").await? else {
        return Err(AppError::bad_request(
            "invalid_token",
            "This reset link is invalid or has expired. Request a new one.",
        ));
    };
    let hash = state.passwords.hash(&req.password).await?;
    let mut tx = state.db.begin().await?;
    // Following the link also proves control of the inbox.
    sqlx::query("UPDATE users SET password_hash = $2, password_changed_at = now(), email_verified_at = COALESCE(email_verified_at, now()), updated_at = now() WHERE id = $1").bind(user_id).bind(&hash).execute(&mut *tx).await?;
    auth::rotate_security_stamp(&mut *tx, user_id).await?;
    sqlx::query("DELETE FROM user_sessions WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE email_tokens SET consumed_at = now() WHERE user_id = $1 AND purpose = 'reset_password' AND consumed_at IS NULL").bind(user_id).execute(&mut *tx).await?;
    tx.commit().await?;
    if let Some(u) = user_by_id(&state.db, user_id).await? {
        state.mailer.password_changed(&u.email);
    }
    audit::record(
        &state.db,
        Some(user_id),
        "password_reset",
        Some(ip),
        json!({}),
    )
    .await;
    Ok(MessageDto::new(
        "Your password was updated and other sessions were signed out. Sign in with your new password.",
    ))
}
