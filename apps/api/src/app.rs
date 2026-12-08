//! Router assembly and middleware ordering.
//!
//! Outermost → innermost: panic catcher → request id → tracing → response
//! hardening → (API only) timeout → rate limit → CSRF → sessions/auth → handler.

use axum::Router;
use axum::extract::{DefaultBodyLimit, Request};
use axum::http::{HeaderName, Method, StatusCode};
use axum::middleware::{Next, from_fn, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum_login::AuthManagerLayerBuilder;
use std::time::Duration;
use tower_http::catch_panic::CatchPanicLayer;
use tower_http::request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer};
use tower_http::trace::{DefaultOnFailure, DefaultOnRequest, DefaultOnResponse, TraceLayer};
use tower_sessions::cookie::SameSite;
use tower_sessions::{Expiry, SessionManagerLayer};
use tower_sessions_sqlx_store::PostgresStore;
use tracing::Level;
use utoipa::OpenApi;

use crate::auth::{Backend, SESSION_IDLE};
use crate::error::AppError;
use crate::middleware::{csrf_guard, general_limit, harden_response};
use crate::openapi::ApiDoc;
use crate::routes::{account, auth, health, projects, sessions};
use crate::state::AppState;

const JSON_BODY_LIMIT: usize = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// Bounded request duration; project transfers get a longer allowance.
async fn timeout(req: Request, next: Next) -> Response {
    let long = (req.method() == Method::POST && req.uri().path().ends_with("/versions"))
        || req.uri().path().ends_with("/content");
    let limit = if long {
        UPLOAD_TIMEOUT
    } else {
        REQUEST_TIMEOUT
    };
    match tokio::time::timeout(limit, next.run(req)).await {
        Ok(res) => res,
        Err(_) => AppError::new(
            StatusCode::REQUEST_TIMEOUT,
            "timeout",
            "The request took too long.",
        )
        .into_response(),
    }
}

async fn not_found() -> AppError {
    AppError::not_found()
}

async fn openapi_json() -> impl IntoResponse {
    axum::Json(ApiDoc::openapi())
}

pub fn router(state: AppState, store: PostgresStore) -> Router {
    let session_layer = SessionManagerLayer::new(store)
        .with_name(state.config.cookie_name.clone())
        .with_secure(state.config.cookie_secure)
        .with_http_only(true)
        .with_same_site(SameSite::Strict)
        .with_path("/")
        .with_expiry(Expiry::OnInactivity(SESSION_IDLE));
    let auth_layer = AuthManagerLayerBuilder::new(
        Backend::new(state.db.clone(), state.passwords.clone()),
        session_layer,
    )
    .build();

    let api = Router::new()
        .route("/auth/me", get(auth::me))
        .route("/auth/register", post(auth::register))
        .route("/auth/login", post(auth::login))
        .route("/auth/login/2fa", post(auth::login_2fa))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/verify-email", post(auth::verify_email))
        .route("/auth/resend-verification", post(auth::resend_verification))
        .route("/auth/forgot-password", post(auth::forgot_password))
        .route("/auth/reset-password", post(auth::reset_password))
        .route("/account", patch(account::update).delete(account::delete))
        .route("/account/password", post(account::change_password))
        .route("/account/export", get(account::export))
        .route("/account/storage", get(account::storage))
        .route("/account/2fa/setup", post(account::totp_setup))
        .route("/account/2fa/enable", post(account::totp_enable))
        .route("/account/2fa/disable", post(account::totp_disable))
        .route(
            "/account/2fa/recovery-codes",
            post(account::regenerate_recovery_codes),
        )
        .route(
            "/preferences",
            get(account::get_preferences).put(account::put_preferences),
        )
        .route("/sessions", get(sessions::list))
        .route("/sessions/revoke-others", post(sessions::revoke_others))
        .route("/sessions/{id}", delete(sessions::revoke))
        .route("/projects", get(projects::list).post(projects::create))
        .route(
            "/projects/{id}",
            get(projects::get)
                .patch(projects::rename)
                .delete(projects::delete),
        )
        .route(
            "/projects/{id}/versions",
            get(projects::versions).post(projects::upload),
        )
        .route(
            "/projects/{id}/versions/{version}/content",
            get(projects::download),
        )
        .route("/projects/{id}/thumbnail", get(projects::thumbnail))
        .fallback(not_found)
        .layer(auth_layer)
        .layer(from_fn_with_state(state.clone(), csrf_guard))
        .layer(from_fn_with_state(state.clone(), general_limit))
        .layer(DefaultBodyLimit::max(JSON_BODY_LIMIT))
        .layer(from_fn(timeout));

    let request_id = HeaderName::from_static("x-request-id");
    Router::new()
        .route("/api/v1/openapi.json", get(openapi_json))
        .nest("/api/v1", api)
        .route("/health", get(health::health))
        .route("/ready", get(health::ready))
        .fallback(not_found)
        .layer(from_fn(harden_response))
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(|req: &Request| {
                    // Paths only: query strings could carry user data.
                    tracing::info_span!("request", method = %req.method(), path = %req.uri().path(), id = req.headers().get("x-request-id").and_then(|v| v.to_str().ok()).unwrap_or(""))
                })
                .on_request(DefaultOnRequest::new().level(Level::DEBUG))
                .on_response(DefaultOnResponse::new().level(Level::INFO))
                .on_failure(DefaultOnFailure::new().level(Level::WARN)),
        )
        .layer(PropagateRequestIdLayer::new(request_id.clone()))
        .layer(SetRequestIdLayer::new(request_id, MakeRequestUuid))
        .layer(CatchPanicLayer::custom(|_| AppError::internal("handler panicked").into_response()))
        .with_state(state)
}
