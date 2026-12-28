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

use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};
use std::sync::Arc;
use std::time::Duration;
use tower_sessions_sqlx_store::PostgresStore;

use crate::auth::crypto::{PasswordService, SecretBox};
use crate::config::{Config, Database};
use crate::state::AppState;

async fn connect(database: &Database) -> Result<PgPool, String> {
    let mut options: PgConnectOptions = database
        .url
        .parse()
        .map_err(|_| "DATABASE_URL is not a valid PostgreSQL URL".to_owned())?;
    if let Some(pw) = &database.password {
        options = options.password(pw);
    }
    options = options.application_name("rasterveil-api");
    PgPoolOptions::new()
        .max_connections(database.max_connections)
        .acquire_timeout(Duration::from_secs(5))
        .connect_with(options)
        .await
        .map_err(|e| format!("database connection failed: {e}"))
}

async fn migrate_schema(db: &PgPool) -> Result<(), String> {
    sqlx::migrate!("./migrations")
        .run(db)
        .await
        .map_err(|e| format!("migrations failed: {e}"))?;
    PostgresStore::new(db.clone())
        .migrate()
        .await
        .map_err(|e| format!("session store migration failed: {e}"))
}

/// Brings the schema up to date and disconnects (`rasterveil-api migrate`).
pub async fn migrate(database: &Database) -> Result<(), String> {
    let db = connect(database).await?;
    migrate_schema(&db).await?;
    db.close().await;
    Ok(())
}

/// Connects, migrates unless that is a separate step, and assembles the shared state.
pub async fn build_state(config: Config) -> Result<(AppState, PostgresStore), String> {
    let db = connect(&config.database).await?;
    if config.migrate_on_start {
        migrate_schema(&db).await?;
    }
    let store = PostgresStore::new(db.clone());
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
