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
    Resend { api_key: String },
    /// Development only: writes messages (including links) to the log.
    Log,
    /// Tests only: keeps messages in memory. Never selectable from the environment.
    Memory(crate::email::Outbox),
}

impl std::fmt::Debug for EmailTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the API key.
        f.write_str(match self {
            Self::Resend { .. } => "Resend",
            Self::Log => "Log",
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
        let addr: IpAddr = a.trim().parse().map_err(|_| format!("invalid address in CIDR {s}"))?;
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let prefix = if p.is_empty() { max } else { p.trim().parse::<u8>().map_err(|_| format!("invalid prefix in CIDR {s}"))? };
        if prefix > max {
            return Err(format!("prefix too long in CIDR {s}"));
        }
        Ok(Self { addr, prefix })
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        let ip = match ip {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(v6)),
            v4 => v4,
        };
        match (self.addr, ip) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                let mask = if self.prefix == 0 { 0 } else { u32::MAX << (32 - u32::from(self.prefix)) };
                (u32::from(net) & mask) == (u32::from(ip) & mask)
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                let mask = if self.prefix == 0 { 0 } else { u128::MAX << (128 - u32::from(self.prefix)) };
                (u128::from(net) & mask) == (u128::from(ip) & mask)
            }
            _ => false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub env: Environment,
    pub bind: SocketAddr,
    pub database_url: String,
    pub database_max_connections: u32,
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

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

fn required(name: &str) -> Result<String, String> {
    var(name).ok_or_else(|| format!("{name} must be set"))
}

fn parse<T: std::str::FromStr>(name: &str, default: T) -> Result<T, String> {
    match var(name) {
        Some(v) => v.parse().map_err(|_| format!("{name} has an invalid value")),
        None => Ok(default),
    }
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let env = match var("APP_ENV").as_deref() {
            Some("production") | None => Environment::Production,
            Some("development") => Environment::Development,
            Some(other) => return Err(format!("APP_ENV must be production or development, not {other}")),
        };
        let prod = env == Environment::Production;

        let public_url = required("PUBLIC_APP_URL")?.trim_end_matches('/').to_owned();
        if prod && !public_url.starts_with("https://") {
            return Err("PUBLIC_APP_URL must use https in production".into());
        }

        let key_b64 = required("TOTP_ENCRYPTION_KEY")?;
        let key = base64::engine::general_purpose::STANDARD.decode(key_b64.as_bytes()).map_err(|_| "TOTP_ENCRYPTION_KEY must be base64".to_owned())?;
        let totp_key: [u8; 32] = key.try_into().map_err(|_| "TOTP_ENCRYPTION_KEY must decode to exactly 32 bytes".to_owned())?;

        let email = match var("EMAIL_TRANSPORT").as_deref().unwrap_or("resend") {
            "resend" => EmailTransport::Resend { api_key: required("RESEND_API_KEY")? },
            "log" if !prod => EmailTransport::Log,
            "log" => return Err("EMAIL_TRANSPORT=log is not allowed in production".into()),
            other => return Err(format!("unknown EMAIL_TRANSPORT {other}")),
        };
        let from_addr = required("EMAIL_FROM")?;
        let email_from = match var("EMAIL_FROM_NAME") {
            Some(name) => format!("{} <{from_addr}>", name.replace(['<', '>', '"', '\r', '\n'], "")),
            None => from_addr,
        };

        let cookie_secure = if prod { true } else { parse("COOKIE_SECURE", false)? };
        // The __Host- prefix requires Secure, Path=/ and no Domain attribute.
        let cookie_name = var("SESSION_COOKIE_NAME").unwrap_or_else(|| if cookie_secure { "__Host-rv_session".into() } else { "rv_session".into() });

        let trusted_proxies = var("TRUSTED_PROXIES")
            .unwrap_or_else(|| "127.0.0.1/32,::1/128".into())
            .split(',')
            .filter(|s| !s.trim().is_empty())
            .map(Cidr::parse)
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Self {
            env,
            bind: parse("BIND_ADDR", SocketAddr::from(([0, 0, 0, 0], 8080)))?,
            database_url: required("DATABASE_URL")?,
            database_max_connections: parse("DATABASE_MAX_CONNECTIONS", 10)?,
            public_url,
            storage_dir: PathBuf::from(var("STORAGE_DIR").unwrap_or_else(|| "/data/storage".into())),
            cookie_name,
            cookie_secure,
            totp_key,
            email,
            email_from,
            email_reply_to: var("EMAIL_REPLY_TO"),
            trusted_proxies,
            registration_enabled: parse("REGISTRATION_ENABLED", true)?,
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
        assert!(Cidr::parse("0.0.0.0/0").expect("valid").contains("8.8.8.8".parse().expect("ip")));
    }
}
