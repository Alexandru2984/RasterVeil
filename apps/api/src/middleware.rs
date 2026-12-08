//! Request-level guards: client address, CSRF/origin checks, rate limits and
//! response hardening headers.

use axum::extract::{ConnectInfo, FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, header};
use axum::middleware::Next;
use axum::response::Response;
use std::net::{IpAddr, SocketAddr};

use crate::error::AppError;
use crate::ratelimit::Bucket;
use crate::state::AppState;

/// Client address. Forwarded headers are honoured only when the TCP peer is
/// a configured trusted proxy (our own reverse proxies), never otherwise.
#[derive(Clone, Copy, Debug)]
pub struct ClientIp(pub IpAddr);

impl ClientIp {
    pub fn key(&self) -> String {
        match self.0 {
            // Rate-limit IPv6 clients per /64 so address rotation does not bypass limits.
            IpAddr::V6(v6) => {
                let s = v6.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
            v4 => v4.to_string(),
        }
    }
}

pub fn resolve_client_ip(state: &AppState, peer: Option<IpAddr>, headers: &HeaderMap) -> IpAddr {
    let peer = peer.unwrap_or(IpAddr::from([0, 0, 0, 0]));
    if state
        .config
        .trusted_proxies
        .iter()
        .any(|c| c.contains(peer))
        && let Some(ip) = headers
            .get("x-real-ip")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<IpAddr>().ok())
    {
        return ip;
    }
    peer
}

impl FromRequestParts<AppState> for ClientIp {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        // The extractor (unlike a raw extension lookup) also honours MockConnectInfo.
        let peer = ConnectInfo::<SocketAddr>::from_request_parts(parts, state)
            .await
            .ok()
            .map(|c| c.0.ip());
        Ok(ClientIp(resolve_client_ip(state, peer, &parts.headers)))
    }
}

pub fn user_agent(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
}

/// CSRF defence for cookie-authenticated, state-changing requests:
/// 1. the custom `X-Requested-With: rasterveil` header (cannot be sent
///    cross-site without a CORS preflight, which this API never grants), and
/// 2. an `Origin` header equal to the public app origin.
///
/// Session cookies are additionally `SameSite=Strict`.
pub async fn csrf_guard(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, AppError> {
    if !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        let h = req.headers();
        let marker = h.get("x-requested-with").and_then(|v| v.to_str().ok()) == Some("rasterveil");
        let origin_ok = match h.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
            Some(o) => o == state.config.public_url,
            // Browsers send Origin on every non-GET fetch; fall back to the
            // fetch-metadata header for older engines.
            None => h.get("sec-fetch-site").and_then(|v| v.to_str().ok()) == Some("same-origin"),
        };
        if !marker || !origin_ok {
            return Err(AppError::forbidden("Cross-site request rejected."));
        }
    }
    Ok(next.run(req).await)
}

/// Coarse per-IP limit for the whole API.
pub async fn general_limit(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, AppError> {
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip());
    let ip = ClientIp(resolve_client_ip(&state, peer, req.headers()));
    state.limits.check(Bucket::General, &ip.key())?;
    Ok(next.run(req).await)
}

/// API responses are data, never documents: forbid rendering, framing and caching.
pub async fn harden_response(req: Request, next: Next) -> Response {
    let path = req.uri().path().to_owned();
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; frame-ancestors 'none'; sandbox"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    if !h.contains_key(header::CACHE_CONTROL) {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    if path.starts_with("/api/") {
        h.insert(header::VARY, HeaderValue::from_static("Cookie"));
    }
    res
}
