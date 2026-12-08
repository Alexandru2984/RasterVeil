use sqlx::PgPool;
use std::sync::Arc;

use crate::auth::crypto::{PasswordService, SecretBox};
use crate::config::Config;
use crate::email::Mailer;
use crate::ratelimit::Limits;
use crate::storage::Storage;

#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    pub config: Arc<Config>,
    pub passwords: PasswordService,
    pub secrets: SecretBox,
    pub mailer: Mailer,
    pub storage: Storage,
    pub limits: Limits,
    /// Bounds concurrent project validations (each reads one upload into memory).
    pub upload_permits: Arc<tokio::sync::Semaphore>,
}
