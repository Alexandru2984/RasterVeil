//! Authentication: axum-login backend over PostgreSQL users, tower-sessions
//! with a PostgreSQL store, device tracking and the current-user extractor.

pub mod crypto;
pub mod totp;

use axum::extract::{FromRef, FromRequestParts};
use axum::http::request::Parts;
use axum_login::{AuthUser, AuthnBackend, UserId};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::fmt;
use time::{Duration, OffsetDateTime};
use tower_sessions::Session;
use uuid::Uuid;

use crate::auth::crypto::PasswordService;
use crate::error::{AppError, AppResult};
use crate::state::AppState;

/// Absolute session lifetime, independent of activity.
pub const SESSION_MAX_AGE: Duration = Duration::days(30);
/// Idle timeout (cookie and store expiry are refreshed on activity).
pub const SESSION_IDLE: Duration = Duration::days(14);
const SID_KEY: &str = "rv.sid";
const PENDING_KEY: &str = "rv.pending_2fa";
const PENDING_TTL: Duration = Duration::minutes(5);

#[derive(Clone, sqlx::FromRow)]
pub struct User {
    pub id: Uuid,
    pub email: String,
    pub display_name: String,
    pub password_hash: String,
    pub email_verified_at: Option<OffsetDateTime>,
    pub security_stamp: Vec<u8>,
    pub status: String,
    pub created_at: OffsetDateTime,
    pub totp_enabled: bool,
}

// Never print password hashes or security stamps.
impl fmt::Debug for User {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("User")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl AuthUser for User {
    type Id = Uuid;

    fn id(&self) -> Uuid {
        self.id
    }

    /// Sessions carry this value; rotating the stamp signs out every session.
    fn session_auth_hash(&self) -> &[u8] {
        &self.security_stamp
    }
}

pub const USER_COLUMNS: &str = "u.id, u.email, u.display_name, u.password_hash, u.email_verified_at, u.security_stamp, u.status, u.created_at, \
     EXISTS (SELECT 1 FROM two_factor t WHERE t.user_id = u.id AND t.enabled_at IS NOT NULL) AS totp_enabled";

pub async fn user_by_id(db: &PgPool, id: Uuid) -> sqlx::Result<Option<User>> {
    sqlx::query_as::<_, User>(sqlx::AssertSqlSafe(format!(
        "SELECT {USER_COLUMNS} FROM users u WHERE u.id = $1"
    )))
    .bind(id)
    .fetch_optional(db)
    .await
}

pub async fn user_by_email(db: &PgPool, normalized: &str) -> sqlx::Result<Option<User>> {
    sqlx::query_as::<_, User>(sqlx::AssertSqlSafe(format!(
        "SELECT {USER_COLUMNS} FROM users u WHERE u.email_normalized = $1"
    )))
    .bind(normalized)
    .fetch_optional(db)
    .await
}

/// Email identity: trimmed and lowercased. Addresses are otherwise kept as
/// entered (no provider-specific dot or plus-tag folding).
pub fn normalize_email(email: &str) -> String {
    email.trim().to_lowercase()
}

pub fn validate_email(email: &str) -> AppResult<String> {
    let e = email.trim();
    let valid = e.len() <= 254
        && e.chars().all(|c| !c.is_whitespace() && !c.is_control())
        && match e.rsplit_once('@') {
            Some((local, domain)) => {
                !local.is_empty()
                    && local.len() <= 64
                    && domain.contains('.')
                    && !domain.starts_with('.')
                    && !domain.ends_with('.')
                    && !domain.contains("..")
            }
            None => false,
        };
    if valid {
        Ok(e.to_owned())
    } else {
        Err(AppError::bad_request(
            "invalid_email",
            "Enter a valid email address.",
        ))
    }
}

pub struct Credentials {
    pub email: String,
    pub password: String,
}

#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    #[error("database: {0}")]
    Db(#[from] sqlx::Error),
    #[error("{0}")]
    Other(String),
}

#[derive(Clone)]
pub struct Backend {
    db: PgPool,
    passwords: PasswordService,
}

impl Backend {
    pub fn new(db: PgPool, passwords: PasswordService) -> Self {
        Self { db, passwords }
    }
}

impl AuthnBackend for Backend {
    type User = User;
    type Credentials = Credentials;
    type Error = BackendError;

    async fn authenticate(&self, creds: Credentials) -> Result<Option<User>, BackendError> {
        let user = user_by_email(&self.db, &normalize_email(&creds.email)).await?;
        // Always run one Argon2 verification so timing does not reveal accounts.
        let ok = self
            .passwords
            .verify(
                &creds.password,
                user.as_ref().map(|u| u.password_hash.as_str()),
            )
            .await
            .map_err(|e| BackendError::Other(e.message))?;
        Ok(user.filter(|u| ok && u.status == "active"))
    }

    async fn get_user(&self, id: &UserId<Self>) -> Result<Option<User>, BackendError> {
        Ok(user_by_id(&self.db, *id)
            .await?
            .filter(|u| u.status == "active"))
    }
}

pub type AuthSession = axum_login::AuthSession<Backend>;

#[derive(Serialize, Deserialize)]
struct Pending {
    user_id: Uuid,
    expires: i64,
}

pub async fn set_pending_2fa(session: &Session, user_id: Uuid) -> AppResult<()> {
    let expires = (OffsetDateTime::now_utc() + PENDING_TTL).unix_timestamp();
    session
        .insert(PENDING_KEY, Pending { user_id, expires })
        .await?;
    Ok(())
}

pub async fn take_pending_2fa(session: &Session, consume: bool) -> AppResult<Option<Uuid>> {
    let p: Option<Pending> = if consume {
        session.remove(PENDING_KEY).await?
    } else {
        session.get(PENDING_KEY).await?
    };
    Ok(
        p.filter(|p| p.expires > OffsetDateTime::now_utc().unix_timestamp())
            .map(|p| p.user_id),
    )
}

/// Logs the user in (new session id), records the device and clears any
/// pending second-factor state.
pub async fn complete_login(
    state: &AppState,
    auth: &AuthSession,
    session: &Session,
    user: &User,
    user_agent: Option<&str>,
) -> AppResult<()> {
    auth.login(user).await.map_err(AppError::internal)?;
    let sid = Uuid::new_v4();
    let ua = user_agent.map(|s| s.chars().take(300).collect::<String>());
    sqlx::query("INSERT INTO user_sessions (id, user_id, user_agent) VALUES ($1, $2, $3)")
        .bind(sid)
        .bind(user.id)
        .bind(ua)
        .execute(&state.db)
        .await?;
    session.insert(SID_KEY, sid).await?;
    let _: Option<Pending> = session.remove(PENDING_KEY).await?;
    sqlx::query("UPDATE users SET last_login_at = now() WHERE id = $1")
        .bind(user.id)
        .execute(&state.db)
        .await?;
    Ok(())
}

/// After the security stamp changed: keep this session signed in (fresh id
/// and auth hash) and sign out every other device.
pub async fn refresh_after_security_change(
    state: &AppState,
    auth: &AuthSession,
    session: &Session,
    current: &CurrentUser,
) -> AppResult<()> {
    let user = user_by_id(&state.db, current.user.id)
        .await?
        .ok_or_else(AppError::unauthorized)?;
    session.cycle_id().await?;
    auth.login(&user).await.map_err(AppError::internal)?;
    sqlx::query("DELETE FROM user_sessions WHERE user_id = $1 AND id <> $2")
        .bind(user.id)
        .bind(current.session_id)
        .execute(&state.db)
        .await?;
    Ok(())
}

pub async fn rotate_security_stamp(
    db: impl sqlx::PgExecutor<'_>,
    user_id: Uuid,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET security_stamp = $2, updated_at = now() WHERE id = $1")
        .bind(user_id)
        .bind(crypto::random_bytes::<32>().to_vec())
        .execute(db)
        .await?;
    Ok(())
}

pub async fn logout(state: &AppState, auth: &mut AuthSession, session: &Session) -> AppResult<()> {
    if let Some(sid) = session.get::<Uuid>(SID_KEY).await? {
        sqlx::query("DELETE FROM user_sessions WHERE id = $1")
            .bind(sid)
            .execute(&state.db)
            .await?;
    }
    auth.logout().await.map_err(AppError::internal)?;
    Ok(())
}

/// The signed-in user of a request with a valid, unrevoked device session.
pub struct CurrentUser {
    pub user: User,
    pub session_id: Uuid,
}

impl<S> FromRequestParts<S> for CurrentUser
where
    S: Send + Sync,
    AppState: FromRef<S>,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, AppError> {
        let state = AppState::from_ref(state);
        let auth = AuthSession::from_request_parts(parts, &state)
            .await
            .map_err(|_| AppError::internal("auth layer missing"))?;
        let session = Session::from_request_parts(parts, &state)
            .await
            .map_err(|_| AppError::internal("session layer missing"))?;
        resolve_current(&state, auth, session).await
    }
}

/// Validates the signed-in user's device session (revocation, absolute lifetime).
pub async fn resolve_current(
    state: &AppState,
    mut auth: AuthSession,
    session: Session,
) -> AppResult<CurrentUser> {
    let Some(user) = auth.user().await else {
        return Err(AppError::unauthorized());
    };
    let sid: Option<Uuid> = session.get(SID_KEY).await?;
    let row: Option<(OffsetDateTime, OffsetDateTime)> =
        match sid {
            Some(sid) => sqlx::query_as(
                "SELECT created_at, last_seen_at FROM user_sessions WHERE id = $1 AND user_id = $2",
            )
            .bind(sid)
            .bind(user.id)
            .fetch_optional(&state.db)
            .await?,
            None => None,
        };
    let now = OffsetDateTime::now_utc();
    match (sid, row) {
        (Some(sid), Some((created, seen))) if now - created < SESSION_MAX_AGE => {
            if now - seen > Duration::minutes(5) {
                sqlx::query("UPDATE user_sessions SET last_seen_at = now() WHERE id = $1")
                    .bind(sid)
                    .execute(&state.db)
                    .await?;
            }
            Ok(CurrentUser {
                user,
                session_id: sid,
            })
        }
        _ => {
            // Revoked from another device, expired, or created before tracking.
            logout(state, &mut auth, &session).await?;
            Err(AppError::unauthorized())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn email_rules() {
        assert_eq!(normalize_email("  Alice@Example.COM "), "alice@example.com");
        assert!(validate_email("alice@example.com").is_ok());
        assert!(validate_email("a b@example.com").is_err());
        assert!(validate_email("alice@localhost").is_err());
        assert!(validate_email("@example.com").is_err());
        assert!(validate_email("alice@example..com").is_err());
        assert!(validate_email(&format!("{}@example.com", "a".repeat(65))).is_err());
    }
}
