//! Configuration from environment variables (see `.env.example`).

use base64::Engine as _;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Environment {
    Production,
    Development,
}

#[derive(Clone)]
pub enum EmailTransport {
    Resend {
        api_key: String,
    },
    /// Development only: writes messages (including links) to the log.
    Log,
    /// No delivery configured: registration and password reset by email are
    /// unavailable (the editor and existing sessions keep working).
    Disabled,
    /// Tests only: keeps messages in memory. Never selectable from the environment.
    Memory(crate::email::Outbox),
}

impl EmailTransport {
    pub fn delivers(&self) -> bool {
        !matches!(self, Self::Disabled)
    }
}

impl std::fmt::Debug for EmailTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the API key.
        f.write_str(match self {
            Self::Resend { .. } => "Resend",
            Self::Log => "Log",
            Self::Disabled => "Disabled",
            Self::Memory(_) => "Memory",
        })
    }
}

/// A CIDR block for trusted reverse proxies.
#[derive(Clone, Copy, Debug)]
pub struct Cidr {
    addr: IpAddr,
    prefix: u8,
}

impl Cidr {
    pub fn parse(s: &str) -> Result<Self, String> {
        let (a, p) = s.split_once('/').unwrap_or((s, ""));
        let addr: IpAddr = a
            .trim()
            .parse()
            .map_err(|_| format!("invalid address in CIDR {s}"))?;
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let prefix = if p.is_empty() {
            max
        } else {
            p.trim()
                .parse::<u8>()
                .map_err(|_| format!("invalid prefix in CIDR {s}"))?
        };
        if prefix > max {
            return Err(format!("prefix too long in CIDR {s}"));
        }
        Ok(Self { addr, prefix })
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        let ip = match ip {
            IpAddr::V6(v6) => v6
                .to_ipv4_mapped()
                .map(IpAddr::V4)
                .unwrap_or(IpAddr::V6(v6)),
            v4 => v4,
        };
        match (self.addr, ip) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                let mask = if self.prefix == 0 {
                    0
                } else {
                    u32::MAX << (32 - u32::from(self.prefix))
                };
                (u32::from(net) & mask) == (u32::from(ip) & mask)
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                let mask = if self.prefix == 0 {
                    0
                } else {
                    u128::MAX << (128 - u32::from(self.prefix))
                };
                (u128::from(net) & mask) == (u128::from(ip) & mask)
            }
            _ => false,
        }
    }
}

/// Connection settings, all that `rasterveil-api migrate` needs.
#[derive(Clone)]
pub struct Database {
    pub url: String,
    /// Overrides any password in `url` (lets the URL stay secret-free).
    pub password: Option<String>,
    pub max_connections: u32,
}

impl Database {
    pub fn from_env() -> Result<Self, String> {
        check_vars(&["DATABASE_URL", "DATABASE_PASSWORD"])?;
        Ok(Self {
            url: required("DATABASE_URL")?,
            password: var("DATABASE_PASSWORD"),
            max_connections: parse("DATABASE_MAX_CONNECTIONS", 10)?,
        })
    }
}

#[derive(Clone)]
pub struct Config {
    pub env: Environment,
    pub bind: SocketAddr,
    pub database: Database,
    /// Off where a separate step migrates with the schema owner's credentials.
    pub migrate_on_start: bool,
    /// Origin of the web app, e.g. `https://rasterveil.micutu.com` (no trailing slash).
    pub public_url: String,
    pub storage_dir: PathBuf,
    pub cookie_name: String,
    pub cookie_secure: bool,
    pub totp_key: [u8; 32],
    pub email: EmailTransport,
    pub email_from: String,
    pub email_reply_to: Option<String>,
    pub trusted_proxies: Vec<Cidr>,
    pub registration_enabled: bool,
    pub user_quota_bytes: i64,
    pub max_upload_bytes: u64,
    pub max_versions_per_project: i64,
    pub max_projects_per_user: i64,
    /// Concurrent Argon2 operations (bounded to protect the host).
    pub password_hash_concurrency: usize,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Secrets (database credentials, keys) are never printed.
        f.debug_struct("Config")
            .field("env", &self.env)
            .field("bind", &self.bind)
            .field("public_url", &self.public_url)
            .field("storage_dir", &self.storage_dir)
            .field("email", &self.email)
            .field("trusted_proxies", &self.trusted_proxies)
            .field("registration_enabled", &self.registration_enabled)
            .finish_non_exhaustive()
    }
}

/// Reads `NAME`, or the contents of the file named by `NAME_FILE` (Docker
/// secrets). Setting both is an error so a stale value cannot win silently.
fn var(name: &str) -> Option<String> {
    try_var(name).unwrap_or(None)
}

fn try_var(name: &str) -> Result<Option<String>, String> {
    let direct = std::env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty());
    let file = std::env::var(format!("{name}_FILE"))
        .ok()
        .filter(|v| !v.trim().is_empty());
    match (direct, file) {
        (Some(_), Some(_)) => Err(format!("set either {name} or {name}_FILE, not both")),
        (Some(v), None) => Ok(Some(v)),
        (None, Some(path)) => {
            let v = std::fs::read_to_string(path.trim())
                .map_err(|e| format!("{name}_FILE cannot be read: {e}"))?;
            Ok(Some(v.trim().to_owned()).filter(|v| !v.is_empty()))
        }
        (None, None) => Ok(None),
    }
}

fn check_vars(names: &[&str]) -> Result<(), String> {
    names.iter().try_for_each(|n| try_var(n).map(|_| ()))
}

fn required(name: &str) -> Result<String, String> {
    var(name).ok_or_else(|| format!("{name} must be set"))
}

fn parse<T: std::str::FromStr>(name: &str, default: T) -> Result<T, String> {
    match var(name) {
        Some(v) => v
            .parse()
            .map_err(|_| format!("{name} has an invalid value")),
        None => Ok(default),
    }
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        check_vars(&["TOTP_ENCRYPTION_KEY", "RESEND_API_KEY"])?;
        let env = match var("APP_ENV").as_deref() {
            Some("production") | None => Environment::Production,
            Some("development") => Environment::Development,
            Some(other) => {
                return Err(format!(
                    "APP_ENV must be production or development, not {other}"
                ));
            }
        };
        let prod = env == Environment::Production;

        let public_url = required("PUBLIC_APP_URL")?.trim_end_matches('/').to_owned();
        if prod && !public_url.starts_with("https://") {
            return Err("PUBLIC_APP_URL must use https in production".into());
        }

        let key_b64 = required("TOTP_ENCRYPTION_KEY")?;
        let key = base64::engine::general_purpose::STANDARD
            .decode(key_b64.as_bytes())
            .map_err(|_| "TOTP_ENCRYPTION_KEY must be base64".to_owned())?;
        let totp_key: [u8; 32] = key
            .try_into()
            .map_err(|_| "TOTP_ENCRYPTION_KEY must decode to exactly 32 bytes".to_owned())?;

        let email = match var("EMAIL_TRANSPORT").as_deref().unwrap_or("resend") {
            "resend" => EmailTransport::Resend {
                api_key: required("RESEND_API_KEY")?,
            },
            "log" if !prod => EmailTransport::Log,
            "log" => return Err("EMAIL_TRANSPORT=log is not allowed in production".into()),
            "disabled" => EmailTransport::Disabled,
            other => return Err(format!("unknown EMAIL_TRANSPORT {other}")),
        };
        let delivers = email.delivers();
        let from_addr = if delivers {
            required("EMAIL_FROM")?
        } else {
            var("EMAIL_FROM").unwrap_or_default()
        };
        let email_from = match var("EMAIL_FROM_NAME") {
            Some(name) => format!(
                "{} <{from_addr}>",
                name.replace(['<', '>', '"', '\r', '\n'], "")
            ),
            None => from_addr,
        };

        let cookie_secure = if prod {
            true
        } else {
            parse("COOKIE_SECURE", false)?
        };
        // The __Host- prefix requires Secure, Path=/ and no Domain attribute.
        let cookie_name = var("SESSION_COOKIE_NAME").unwrap_or_else(|| {
            if cookie_secure {
                "__Host-rv_session".into()
            } else {
                "rv_session".into()
            }
        });

        let trusted_proxies = var("TRUSTED_PROXIES")
            .unwrap_or_else(|| "127.0.0.1/32,::1/128".into())
            .split(',')
            .filter(|s| !s.trim().is_empty())
            .map(Cidr::parse)
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Self {
            env,
            bind: parse("BIND_ADDR", SocketAddr::from(([0, 0, 0, 0], 8080)))?,
            database: Database::from_env()?,
            migrate_on_start: parse("MIGRATE_ON_START", true)?,
            public_url,
            storage_dir: PathBuf::from(
                var("STORAGE_DIR").unwrap_or_else(|| "/data/storage".into()),
            ),
            cookie_name,
            cookie_secure,
            totp_key,
            email,
            email_from,
            email_reply_to: var("EMAIL_REPLY_TO"),
            trusted_proxies,
            // Accounts cannot be verified without email delivery.
            registration_enabled: parse("REGISTRATION_ENABLED", true)? && delivers,
            user_quota_bytes: parse("USER_QUOTA_BYTES", 1024 * 1024 * 1024)?,
            // Cloudflare rejects request bodies above 100 MB on most plans.
            max_upload_bytes: parse("MAX_UPLOAD_BYTES", 95 * 1024 * 1024)?,
            max_versions_per_project: parse("MAX_VERSIONS_PER_PROJECT", 20)?,
            max_projects_per_user: parse("MAX_PROJECTS_PER_USER", 500)?,
            password_hash_concurrency: parse("PASSWORD_HASH_CONCURRENCY", 4)?,
        })
    }

    pub fn is_production(&self) -> bool {
        self.env == Environment::Production
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_hides_secrets() {
        let c = Config {
            env: Environment::Development,
            bind: SocketAddr::from(([127, 0, 0, 1], 1)),
            database: Database {
                url: "postgres://u:hunter2@db/x".into(),
                password: Some("hunter3".into()),
                max_connections: 1,
            },
            migrate_on_start: false,
            public_url: "http://localhost".into(),
            storage_dir: "/tmp".into(),
            cookie_name: "c".into(),
            cookie_secure: false,
            totp_key: [7; 32],
            email: EmailTransport::Resend {
                api_key: "re_secret".into(),
            },
            email_from: "a@b".into(),
            email_reply_to: None,
            trusted_proxies: vec![],
            registration_enabled: true,
            user_quota_bytes: 1,
            max_upload_bytes: 1,
            max_versions_per_project: 1,
            max_projects_per_user: 1,
            password_hash_concurrency: 1,
        };
        let s = format!("{c:?}");
        assert!(!s.contains("hunter") && !s.contains("re_secret") && !s.contains("[7, 7"));
    }

    #[test]
    fn cidr_matching() {
        let net = Cidr::parse("172.16.0.0/12").expect("valid");
        assert!(net.contains("172.20.1.2".parse().expect("ip")));
        assert!(!net.contains("172.32.0.1".parse().expect("ip")));
        assert!(net.contains("::ffff:172.16.0.9".parse().expect("ip")));
        let host = Cidr::parse("::1").expect("valid");
        assert!(host.contains("::1".parse().expect("ip")));
        assert!(!host.contains("127.0.0.1".parse().expect("ip")));
        assert!(Cidr::parse("10.0.0.0/33").is_err());
        assert!(Cidr::parse("nonsense").is_err());
        assert!(
            Cidr::parse("0.0.0.0/0")
                .expect("valid")
                .contains("8.8.8.8".parse().expect("ip"))
        );
    }
}
