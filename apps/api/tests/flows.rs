//! End-to-end API flows against a real PostgreSQL database.
//!
//! Set `RV_TEST_DATABASE_URL` to a disposable database to run these tests;
//! they are skipped otherwise. With `RV_TEST_MIGRATED` the schema must already
//! exist, so the role in the URL needs no rights to change it.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::Router;
use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use rasterveil_api::config::{Cidr, Config, Database, EmailTransport, Environment};
use rasterveil_api::email::Outbox;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use tower::ServiceExt;

const ORIGIN: &str = "http://localhost:5173";

struct TestApp {
    router: Router,
    outbox: Outbox,
    storage: std::path::PathBuf,
}

async fn app() -> Option<TestApp> {
    let url = std::env::var("RV_TEST_DATABASE_URL").ok()?;
    let outbox = Outbox::default();
    let storage = std::env::temp_dir().join(format!("rv-api-test-{}", uuid::Uuid::new_v4()));
    let config = Config {
        env: Environment::Development,
        bind: "127.0.0.1:0".parse().unwrap(),
        database: Database {
            url,
            password: None,
            max_connections: 5,
        },
        migrate_on_start: std::env::var_os("RV_TEST_MIGRATED").is_none(),
        public_url: ORIGIN.into(),
        storage_dir: storage.clone(),
        cookie_name: "rv_session".into(),
        cookie_secure: false,
        totp_key: [9u8; 32],
        email: EmailTransport::Memory(outbox.clone()),
        email_from: "RasterVeil <noreply@example.com>".into(),
        email_reply_to: None,
        trusted_proxies: vec![Cidr::parse("127.0.0.1/32").unwrap()],
        registration_enabled: true,
        user_quota_bytes: 10 * 1024 * 1024,
        max_upload_bytes: 4 * 1024 * 1024,
        max_versions_per_project: 2,
        max_projects_per_user: 10,
        password_hash_concurrency: 2,
    };
    let (state, store) = rasterveil_api::build_state(config).await.expect("state");
    let router = rasterveil_api::app::router(state, store)
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    Some(TestApp {
        router,
        outbox,
        storage,
    })
}

static IP: AtomicU32 = AtomicU32::new(1);

/// A browser-like client: cookie jar, distinct client IP, CSRF header.
struct Client {
    cookie: Option<String>,
    ip: String,
}

impl Client {
    fn new() -> Self {
        let n = IP.fetch_add(1, Ordering::Relaxed);
        Self {
            cookie: None,
            ip: format!("10.{}.{}.{}", (n >> 16) & 255, (n >> 8) & 255, n & 255),
        }
    }

    async fn send(
        &mut self,
        app: &TestApp,
        req: Request<Body>,
    ) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
        let res = app.router.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        for v in headers.get_all(header::SET_COOKIE) {
            let s = v.to_str().unwrap();
            let pair = s.split(';').next().unwrap().to_owned();
            if pair.ends_with('=') || s.contains("Max-Age=0") {
                self.cookie = None;
            } else {
                self.cookie = Some(pair);
            }
        }
        let body = res.into_body().collect().await.unwrap().to_bytes().to_vec();
        (status, headers, body)
    }

    fn builder(&self, method: &str, path: &str) -> axum::http::request::Builder {
        let mut b = Request::builder()
            .method(method)
            .uri(path)
            .header("x-real-ip", &self.ip);
        if let Some(c) = &self.cookie {
            b = b.header(header::COOKIE, c);
        }
        if method != "GET" {
            b = b
                .header("x-requested-with", "rasterveil")
                .header(header::ORIGIN, ORIGIN);
        }
        b
    }

    async fn json(
        &mut self,
        app: &TestApp,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut b = self.builder(method, path);
        let body = match body {
            Some(v) => {
                b = b.header(header::CONTENT_TYPE, "application/json");
                Body::from(serde_json::to_vec(&v).unwrap())
            }
            None => Body::empty(),
        };
        let (s, _, bytes) = self.send(app, b.body(body).unwrap()).await;
        (s, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }
}

/// Waits for the background mail worker to deliver a matching message.
async fn wait_mail(
    outbox: &Outbox,
    pred: impl Fn(&rasterveil_api::email::Message) -> bool,
) -> rasterveil_api::email::Message {
    for _ in 0..100 {
        if let Some(m) = outbox.messages().into_iter().rev().find(|m| pred(m)) {
            return m;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("expected email was not sent");
}

async fn token_from(outbox: &Outbox, to: &str, marker: &str) -> String {
    let msg = wait_mail(outbox, |m| m.to == to && m.text.contains(marker)).await;
    let start = msg.text.find(marker).unwrap() + marker.len();
    msg.text[start..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect()
}

fn unique_email(tag: &str) -> String {
    format!("{tag}-{}@example.com", uuid::Uuid::new_v4().simple())
}

async fn register_verified(app: &TestApp, c: &mut Client, email: &str, password: &str) {
    let (s, _) = c
        .json(
            app,
            "POST",
            "/api/v1/auth/register",
            Some(json!({ "email": email, "password": password, "display_name": "Tester" })),
        )
        .await;
    assert_eq!(s, StatusCode::ACCEPTED);
    let token = token_from(&app.outbox, email, "#verify-email=").await;
    let (s, _) = c
        .json(
            app,
            "POST",
            "/api/v1/auth/verify-email",
            Some(json!({ "token": token })),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
}

async fn login(app: &TestApp, c: &mut Client, email: &str, password: &str) -> Value {
    let (s, v) = c
        .json(
            app,
            "POST",
            "/api/v1/auth/login",
            Some(json!({ "email": email, "password": password })),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    v
}

fn sample_project() -> Vec<u8> {
    let doc =
        engine_document::Document::new("Sample", 64, 32, engine_core::pixel::BitDepth::U8).unwrap();
    let png: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
    engine_project::save(&doc, Some(png)).unwrap()
}

fn sha_hex(b: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

macro_rules! need_db {
    () => {
        match app().await {
            Some(a) => a,
            None => {
                eprintln!("RV_TEST_DATABASE_URL not set; skipping");
                return;
            }
        }
    };
}

#[tokio::test]
async fn registration_verification_login_and_enumeration() {
    let app = need_db!();
    let mut c = Client::new();
    let email = unique_email("reg");
    let (_, me) = c.json(&app, "GET", "/api/v1/auth/me", None).await;
    assert_eq!(me["user"], Value::Null);

    register_verified(&app, &mut c, &email, "a long enough password").await;

    // Registering again looks identical and sends a notice instead.
    let (s, v) = c.json(&app, "POST", "/api/v1/auth/register", Some(json!({ "email": email.to_uppercase(), "password": "another long password", "display_name": "X" }))).await;
    assert_eq!(s, StatusCode::ACCEPTED);
    assert!(v["message"].as_str().unwrap().contains("Check your inbox"));
    wait_mail(&app.outbox, |m| {
        m.to == email && m.kind == "already_registered"
    })
    .await;

    // Wrong password and unknown account are indistinguishable.
    let (s1, v1) = c
        .json(
            &app,
            "POST",
            "/api/v1/auth/login",
            Some(json!({ "email": email, "password": "wrong password!" })),
        )
        .await;
    let (s2, v2) = c
        .json(
            &app,
            "POST",
            "/api/v1/auth/login",
            Some(json!({ "email": unique_email("nobody"), "password": "wrong password!" })),
        )
        .await;
    assert_eq!(
        (s1, s2),
        (StatusCode::UNAUTHORIZED, StatusCode::UNAUTHORIZED)
    );
    assert_eq!(v1, v2);

    let v = login(&app, &mut c, &email, "a long enough password").await;
    assert_eq!(v["user"]["email_verified"], true);
    let (_, me) = c.json(&app, "GET", "/api/v1/auth/me", None).await;
    assert_eq!(me["user"]["email"], email);

    // Tokens are single-use.
    let token = token_from(&app.outbox, &email, "#verify-email=").await;
    let (s, _) = c
        .json(
            &app,
            "POST",
            "/api/v1/auth/verify-email",
            Some(json!({ "token": token })),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let (s, _) = c.json(&app, "POST", "/api/v1/auth/logout", None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, me) = c.json(&app, "GET", "/api/v1/auth/me", None).await;
    assert_eq!(me["user"], Value::Null);
}

#[tokio::test]
async fn csrf_and_validation() {
    let app = need_db!();
    let c = Client::new();
    // Missing marker header.
    let req = Request::builder()
        .method("POST")
        .uri("/api/v1/auth/login")
        .header("x-real-ip", &c.ip)
        .header(header::ORIGIN, ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{}"))
        .unwrap();
    let res = app.router.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    // Foreign origin.
    let req = Request::builder()
        .method("POST")
        .uri("/api/v1/auth/login")
        .header("x-real-ip", &c.ip)
        .header("x-requested-with", "rasterveil")
        .header(header::ORIGIN, "https://evil.example")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{}"))
        .unwrap();
    let res = app.router.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        res.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );

    let mut c = Client::new();
    let (s, v) = c.json(&app, "POST", "/api/v1/auth/register", Some(json!({ "email": "not-an-email", "password": "a long enough password", "display_name": "T" }))).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("invalid_email"))
    );
    let (s, v) = c
        .json(
            &app,
            "POST",
            "/api/v1/auth/register",
            Some(
                json!({ "email": unique_email("short"), "password": "short", "display_name": "T" }),
            ),
        )
        .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("password_too_short"))
    );
    let (s, _) = c.json(&app, "GET", "/api/v1/projects", None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, v) = c.json(&app, "GET", "/api/v1/nope", None).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (StatusCode::NOT_FOUND, Some("not_found"))
    );
}

#[tokio::test]
async fn two_factor_enrollment_login_and_recovery() {
    let app = need_db!();
    let mut c = Client::new();
    let email = unique_email("tfa");
    let pw = "two factor password";
    register_verified(&app, &mut c, &email, pw).await;
    login(&app, &mut c, &email, pw).await;

    let (s, _) = c
        .json(
            &app,
            "POST",
            "/api/v1/account/2fa/setup",
            Some(json!({ "password": "wrong password" })),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, setup) = c
        .json(
            &app,
            "POST",
            "/api/v1/account/2fa/setup",
            Some(json!({ "password": pw })),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let secret = totp_rs::Secret::try_from_base32(setup["secret"].as_str().unwrap()).unwrap();
    let totp = totp_rs::Builder::new()
        .with_secret(secret)
        .with_account_name(email.as_str())
        .with_issuer(Some("RasterVeil"))
        .build()
        .unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let code = totp.generate(now).to_string();
    let (s, codes) = c
        .json(
            &app,
            "POST",
            "/api/v1/account/2fa/enable",
            Some(json!({ "code": code })),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{codes}");
    let recovery: Vec<String> = codes["recovery_codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(recovery.len(), 10);
    // The enabling session stays signed in.
    let (_, me) = c.json(&app, "GET", "/api/v1/auth/me", None).await;
    assert_eq!(me["user"]["totp_enabled"], true);

    let mut d = Client::new();
    let v = login(&app, &mut d, &email, pw).await;
    assert_eq!(v["two_factor_required"], true);
    assert_eq!(v["user"], Value::Null);
    let (_, me) = d.json(&app, "GET", "/api/v1/auth/me", None).await;
    assert_eq!(
        me["user"],
        Value::Null,
        "not signed in before the second factor"
    );
    // The code used for enrollment cannot be replayed.
    let (s, _) = d
        .json(
            &app,
            "POST",
            "/api/v1/auth/login/2fa",
            Some(json!({ "code": code })),
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _) = d
        .json(
            &app,
            "POST",
            "/api/v1/auth/login/2fa",
            Some(json!({ "recovery_code": recovery[0].to_uppercase() })),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (_, me) = d.json(&app, "GET", "/api/v1/auth/me", None).await;
    assert_eq!(me["user"]["email"], email);

    // Recovery codes are single-use.
    let mut e = Client::new();
    login(&app, &mut e, &email, pw).await;
    let (s, _) = e
        .json(
            &app,
            "POST",
            "/api/v1/auth/login/2fa",
            Some(json!({ "recovery_code": recovery[0] })),
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    let (s, _) = d
        .json(
            &app,
            "POST",
            "/api/v1/account/2fa/disable",
            Some(json!({ "password": pw, "code": recovery[1] })),
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    wait_mail(&app.outbox, |m| {
        m.to == email && m.kind == "two_factor_changed"
    })
    .await;
}

#[tokio::test]
async fn password_reset_signs_out_everywhere_and_sessions_can_be_revoked() {
    let app = need_db!();
    let email = unique_email("reset");
    let mut a = Client::new();
    register_verified(&app, &mut a, &email, "original password").await;
    login(&app, &mut a, &email, "original password").await;
    let mut b = Client::new();
    login(&app, &mut b, &email, "original password").await;

    let (_, list) = a.json(&app, "GET", "/api/v1/sessions", None).await;
    let list = list.as_array().unwrap().clone();
    assert_eq!(list.len(), 2);
    let other = list.iter().find(|s| s["current"] == false).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (s, _) = a
        .json(&app, "DELETE", &format!("/api/v1/sessions/{other}"), None)
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, me) = b.json(&app, "GET", "/api/v1/auth/me", None).await;
    assert_eq!(me["user"], Value::Null, "revoked device is signed out");

    let (s, _) = b
        .json(
            &app,
            "POST",
            "/api/v1/auth/forgot-password",
            Some(json!({ "email": email })),
        )
        .await;
    assert_eq!(s, StatusCode::ACCEPTED);
    let (s, _) = b
        .json(
            &app,
            "POST",
            "/api/v1/auth/forgot-password",
            Some(json!({ "email": unique_email("ghost") })),
        )
        .await;
    assert_eq!(s, StatusCode::ACCEPTED);
    let token = token_from(&app.outbox, &email, "#reset-password=").await;
    let (s, _) = b
        .json(
            &app,
            "POST",
            "/api/v1/auth/reset-password",
            Some(json!({ "token": token, "password": "brand new password" })),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    // A fourth email-flow request from the same address is throttled.
    let (s, _) = b
        .json(
            &app,
            "POST",
            "/api/v1/auth/reset-password",
            Some(json!({ "token": token, "password": "another new password" })),
        )
        .await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
    let (s, _) = Client::new()
        .json(
            &app,
            "POST",
            "/api/v1/auth/reset-password",
            Some(json!({ "token": token, "password": "another new password" })),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "reset tokens are single-use");

    let (_, me) = a.json(&app, "GET", "/api/v1/auth/me", None).await;
    assert_eq!(
        me["user"],
        Value::Null,
        "existing sessions end after a reset"
    );
    let (s, _) = a
        .json(
            &app,
            "POST",
            "/api/v1/auth/login",
            Some(json!({ "email": email, "password": "original password" })),
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    login(&app, &mut a, &email, "brand new password").await;

    // Password change keeps the current session and requires the old password.
    let (s, _) = a.json(&app, "POST", "/api/v1/account/password", Some(json!({ "current_password": "nope nope nope", "new_password": "third password ok" }))).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = a.json(&app, "POST", "/api/v1/account/password", Some(json!({ "current_password": "brand new password", "new_password": "third password ok" }))).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, me) = a.json(&app, "GET", "/api/v1/auth/me", None).await;
    assert_eq!(me["user"]["email"], email);
}

#[tokio::test]
async fn projects_versions_conflicts_quota_and_isolation() {
    let app = need_db!();
    let email = unique_email("proj");
    let mut a = Client::new();
    register_verified(&app, &mut a, &email, "project password").await;
    login(&app, &mut a, &email, "project password").await;

    let (s, p) = a
        .json(
            &app,
            "POST",
            "/api/v1/projects",
            Some(json!({ "title": "Poster", "width": 64, "height": 32 })),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let id = p["id"].as_str().unwrap().to_owned();
    let bytes = sample_project();

    let upload = |c: &Client, base: i32, body: Vec<u8>, sha: String| {
        c.builder("POST", &format!("/api/v1/projects/{id}/versions"))
            .header(header::CONTENT_TYPE, "application/x-rasterveil")
            .header("x-base-version", base.to_string())
            .header("x-content-sha256", sha)
            .body(Body::from(body))
            .unwrap()
    };

    let (s, _, body) = a
        .send(&app, upload(&a, 0, bytes.clone(), "00".repeat(32)))
        .await;
    assert_eq!(
        s,
        StatusCode::BAD_REQUEST,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let (s, _, body) = a
        .send(
            &app,
            upload(&a, 0, b"garbage".to_vec(), sha_hex(b"garbage")),
        )
        .await;
    assert_eq!(
        s,
        StatusCode::BAD_REQUEST,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let (s, _, body) = a
        .send(&app, upload(&a, 0, bytes.clone(), sha_hex(&bytes)))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{}", String::from_utf8_lossy(&body));
    // Stale base version → conflict, nothing overwritten.
    let (s, _, body) = a
        .send(&app, upload(&a, 0, bytes.clone(), sha_hex(&bytes)))
        .await;
    assert_eq!(s, StatusCode::CONFLICT);
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["error"]["code"], "version_conflict");
    assert_eq!(v["error"]["details"]["current_version"], 1);
    for base in 1..=2 {
        let (s, _, _) = a
            .send(&app, upload(&a, base, bytes.clone(), sha_hex(&bytes)))
            .await;
        assert_eq!(s, StatusCode::CREATED);
    }
    // Only the newest two versions are retained.
    let (_, versions) = a
        .json(
            &app,
            "GET",
            &format!("/api/v1/projects/{id}/versions"),
            None,
        )
        .await;
    let nums: Vec<i64> = versions
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["version"].as_i64().unwrap())
        .collect();
    assert_eq!(nums, vec![3, 2]);

    let (s, h, body) = a
        .send(
            &app,
            a.builder("GET", &format!("/api/v1/projects/{id}/versions/3/content"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body, bytes);
    assert_eq!(
        h.get("x-content-sha256").unwrap().to_str().unwrap(),
        sha_hex(&bytes)
    );
    let (s, h, _) = a
        .send(
            &app,
            a.builder("GET", &format!("/api/v1/projects/{id}/thumbnail"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h.get(header::CONTENT_TYPE).unwrap(), "image/png");

    let (_, usage) = a.json(&app, "GET", "/api/v1/account/storage", None).await;
    assert!(usage["used_bytes"].as_i64().unwrap() >= 2 * bytes.len() as i64);

    // Another account cannot see, read, change or delete the project.
    let mut b = Client::new();
    let email_b = unique_email("other");
    register_verified(&app, &mut b, &email_b, "other password!").await;
    login(&app, &mut b, &email_b, "other password!").await;
    for (m, path) in [
        ("GET", format!("/api/v1/projects/{id}")),
        ("GET", format!("/api/v1/projects/{id}/versions")),
        ("GET", format!("/api/v1/projects/{id}/versions/3/content")),
        ("GET", format!("/api/v1/projects/{id}/thumbnail")),
        ("DELETE", format!("/api/v1/projects/{id}")),
    ] {
        let (s, _) = b.json(&app, m, &path, None).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{m} {path}");
    }
    let (s, _) = b
        .json(
            &app,
            "PATCH",
            &format!("/api/v1/projects/{id}"),
            Some(json!({ "title": "pwned" })),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _, _) = b
        .send(&app, upload(&b, 3, bytes.clone(), sha_hex(&bytes)))
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (_, list) = b.json(&app, "GET", "/api/v1/projects", None).await;
    assert_eq!(list.as_array().unwrap().len(), 0);

    // Deleting removes stored objects.
    let (s, _) = a
        .json(&app, "DELETE", &format!("/api/v1/projects/{id}"), None)
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(!app.storage.join("projects").join(&id).exists());

    // Account export and deletion.
    let (s, export) = a.json(&app, "GET", "/api/v1/account/export", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(export["account"]["email"], email);
    assert!(
        export
            .to_string()
            .find("password")
            .is_none_or(|_| !export.to_string().contains("argon2"))
    );
    let (s, _) = a
        .json(
            &app,
            "DELETE",
            "/api/v1/account",
            Some(json!({ "password": "project password" })),
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = a
        .json(
            &app,
            "POST",
            "/api/v1/auth/login",
            Some(json!({ "email": email, "password": "project password" })),
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let _ = std::fs::remove_dir_all(&app.storage);
}

#[tokio::test]
async fn unverified_accounts_cannot_upload_and_health_works() {
    let app = need_db!();
    let mut c = Client::new();
    let email = unique_email("unverified");
    let (s, _) = c
        .json(
            &app,
            "POST",
            "/api/v1/auth/register",
            Some(json!({ "email": email, "password": "unverified password", "display_name": "U" })),
        )
        .await;
    assert_eq!(s, StatusCode::ACCEPTED);
    login(&app, &mut c, &email, "unverified password").await;
    let (s, v) = c
        .json(
            &app,
            "POST",
            "/api/v1/projects",
            Some(json!({ "title": "X", "width": 10, "height": 10 })),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert_eq!(v["error"]["details"]["reason"], "email_unverified");
    let (s, _) = c
        .json(&app, "POST", "/api/v1/auth/resend-verification", None)
        .await;
    assert_eq!(s, StatusCode::ACCEPTED);

    let (s, v) = c.json(&app, "GET", "/ready", None).await;
    assert_eq!((s, v["database"].as_bool()), (StatusCode::OK, Some(true)));
    let (s, v) = c.json(&app, "GET", "/api/v1/openapi.json", None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(v["paths"]["/api/v1/projects/{id}/versions"].is_object());
}
