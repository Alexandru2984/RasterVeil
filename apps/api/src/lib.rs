//! RasterVeil API: accounts, cloud project storage, preferences and email.
//! Image editing never happens here; it runs in the browser.

pub mod app;
pub mod audit;
pub mod auth;
pub mod config;
pub mod email;
pub mod error;
pub mod maintenance;
pub mod middleware;
pub mod openapi;
pub mod ratelimit;
pub mod routes;
pub mod state;
pub mod storage;

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::sync::Arc;
use std::time::Duration;
use tower_sessions_sqlx_store::PostgresStore;

use crate::auth::crypto::{PasswordService, SecretBox};
use crate::config::Config;
use crate::state::AppState;

/// Connects, migrates and assembles the shared state.
pub async fn build_state(config: Config) -> Result<(AppState, PostgresStore), String> {
    let mut options: PgConnectOptions = config
        .database_url
        .parse()
        .map_err(|_| "DATABASE_URL is not a valid PostgreSQL URL".to_owned())?;
    if let Some(pw) = &config.database_password {
        options = options.password(pw);
    }
    options = options.application_name("rasterveil-api");
    let db = PgPoolOptions::new()
        .max_connections(config.database_max_connections)
        .acquire_timeout(Duration::from_secs(5))
        .connect_with(options)
        .await
        .map_err(|e| format!("database connection failed: {e}"))?;
    sqlx::migrate!("./migrations")
        .run(&db)
        .await
        .map_err(|e| format!("migrations failed: {e}"))?;
    let store = PostgresStore::new(db.clone());
    store
        .migrate()
        .await
        .map_err(|e| format!("session store migration failed: {e}"))?;
    let storage = storage::Storage::open(&config.storage_dir)
        .await
        .map_err(|e| format!("storage directory {}: {e}", config.storage_dir.display()))?;
    let passwords = PasswordService::new(config.password_hash_concurrency)?;
    let secrets = SecretBox::new(&config.totp_key);
    let mailer = email::Mailer::start(&config);
    let state = AppState {
        db,
        passwords,
        secrets,
        mailer,
        storage,
        limits: ratelimit::Limits::default(),
        upload_permits: Arc::new(tokio::sync::Semaphore::new(2)),
        config: Arc::new(config),
    };
    Ok((state, store))
}
