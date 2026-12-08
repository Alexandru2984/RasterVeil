//! Password hashing (Argon2id), random tokens and TOTP secret encryption.
//! Uses audited RustCrypto implementations only.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::{Algorithm, Argon2, Params, PasswordHasher, PasswordVerifier, Version};
use base64::Engine as _;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio::sync::Semaphore;

use crate::error::{AppError, AppResult};

/// Upper bound on accepted password length (bytes). Long enough for any
/// passphrase or password manager, short enough to bound hashing cost.
pub const MAX_PASSWORD_BYTES: usize = 1024;
pub const MIN_PASSWORD_CHARS: usize = 10;

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    // The OS CSPRNG failing is unrecoverable for a security service.
    #[allow(clippy::expect_used)]
    getrandom::fill(&mut b).expect("operating system random number generator unavailable");
    b
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// URL-safe random token (256 bits) and the SHA-256 hash stored server-side.
pub fn new_token() -> (String, [u8; 32]) {
    let raw = random_bytes::<32>();
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw);
    let hash = sha256(token.as_bytes());
    (token, hash)
}

pub fn token_hash(token: &str) -> [u8; 32] {
    sha256(token.as_bytes())
}

/// Recovery code: 16 symbols of Crockford base32 (80 bits), formatted as four
/// groups of four.
pub fn new_recovery_code() -> String {
    const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
    let raw = random_bytes::<16>();
    let mut s = String::with_capacity(19);
    for (i, b) in raw.iter().enumerate() {
        if i > 0 && i % 4 == 0 {
            s.push('-');
        }
        s.push(char::from(ALPHABET[usize::from(b & 31)]));
    }
    s
}

/// Normalizes user input (case, separators, Crockford look-alikes) before hashing.
pub fn recovery_code_hash(code: &str) -> [u8; 32] {
    let norm: String = code
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| match c.to_ascii_lowercase() {
            'o' => '0',
            'i' | 'l' => '1',
            c => c,
        })
        .collect();
    let mut grouped = String::with_capacity(19);
    for (i, c) in norm.chars().enumerate() {
        if i > 0 && i % 4 == 0 {
            grouped.push('-');
        }
        grouped.push(c);
    }
    sha256(grouped.as_bytes())
}

pub fn validate_new_password(password: &str) -> AppResult<()> {
    if password.len() > MAX_PASSWORD_BYTES {
        return Err(AppError::bad_request(
            "password_too_long",
            format!("Passwords can be at most {MAX_PASSWORD_BYTES} bytes."),
        ));
    }
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return Err(AppError::bad_request(
            "password_too_short",
            format!("Use at least {MIN_PASSWORD_CHARS} characters."),
        ));
    }
    if password
        .chars()
        .all(|c| c == password.chars().next().unwrap_or(' '))
    {
        return Err(AppError::bad_request(
            "password_too_weak",
            "Choose a password that is not a single repeated character.",
        ));
    }
    Ok(())
}

/// Argon2id hasher with bounded concurrency; hashing runs on the blocking pool.
#[derive(Clone)]
pub struct PasswordService {
    params: Params,
    permits: Arc<Semaphore>,
    /// Hash of a random password, verified when the account does not exist so
    /// that response timing does not reveal registered addresses.
    dummy: Arc<String>,
}

impl PasswordService {
    pub fn new(concurrency: usize) -> Result<Self, String> {
        // OWASP baseline for Argon2id: m = 19 MiB, t = 2, p = 1.
        let params = Params::new(19 * 1024, 2, 1, Some(32)).map_err(|e| e.to_string())?;
        let mut svc = Self {
            params,
            permits: Arc::new(Semaphore::new(concurrency.max(1))),
            dummy: Arc::new(String::new()),
        };
        let dummy = svc
            .hash_blocking(&base64::engine::general_purpose::STANDARD.encode(random_bytes::<24>()))
            .map_err(|e| e.message)?;
        svc.dummy = Arc::new(dummy);
        Ok(svc)
    }

    fn argon(&self) -> Argon2<'static> {
        Argon2::new(Algorithm::Argon2id, Version::V0x13, self.params.clone())
    }

    fn hash_blocking(&self, password: &str) -> AppResult<String> {
        let salt = random_bytes::<16>();
        let hash = self
            .argon()
            .hash_password_with_salt(password.as_bytes(), &salt)
            .map_err(AppError::internal)?;
        Ok(hash.to_string())
    }

    pub async fn hash(&self, password: &str) -> AppResult<String> {
        let _permit = self
            .permits
            .clone()
            .acquire_owned()
            .await
            .map_err(AppError::internal)?;
        let svc = self.clone();
        let pw = password.to_owned();
        tokio::task::spawn_blocking(move || svc.hash_blocking(&pw))
            .await
            .map_err(AppError::internal)?
    }

    /// Verifies against `hash`, or against a dummy hash when `None`.
    pub async fn verify(&self, password: &str, hash: Option<&str>) -> AppResult<bool> {
        if password.len() > MAX_PASSWORD_BYTES {
            return Ok(false);
        }
        let _permit = self
            .permits
            .clone()
            .acquire_owned()
            .await
            .map_err(AppError::internal)?;
        let argon = self.argon();
        let pw = password.to_owned();
        let exists = hash.is_some();
        let h = hash
            .map(str::to_owned)
            .unwrap_or_else(|| self.dummy.as_str().to_owned());
        let ok = tokio::task::spawn_blocking(move || {
            argon.verify_password(pw.as_bytes(), h.as_str()).is_ok()
        })
        .await
        .map_err(AppError::internal)?;
        Ok(ok && exists)
    }
}

/// AES-256-GCM sealing for TOTP secrets: `nonce (12) || ciphertext+tag`.
#[derive(Clone)]
pub struct SecretBox {
    cipher: Aes256Gcm,
}

impl SecretBox {
    pub fn new(key: &[u8; 32]) -> Self {
        #[allow(clippy::expect_used)]
        let cipher = Aes256Gcm::new_from_slice(key).expect("32-byte key");
        Self { cipher }
    }

    pub fn seal(&self, plaintext: &[u8], aad: &[u8]) -> AppResult<Vec<u8>> {
        let nonce_bytes = random_bytes::<12>();
        let nonce = Nonce::try_from(&nonce_bytes[..]).map_err(AppError::internal)?;
        let ct = self
            .cipher
            .encrypt(
                &nonce,
                aes_gcm::aead::Payload {
                    msg: plaintext,
                    aad,
                },
            )
            .map_err(|_| AppError::internal("encryption failed"))?;
        let mut out = Vec::with_capacity(12 + ct.len());
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    pub fn open(&self, sealed: &[u8], aad: &[u8]) -> AppResult<Vec<u8>> {
        if sealed.len() < 12 + 16 {
            return Err(AppError::internal("sealed secret too short"));
        }
        let (n, ct) = sealed.split_at(12);
        let nonce = Nonce::try_from(n).map_err(AppError::internal)?;
        self.cipher
            .decrypt(&nonce, aes_gcm::aead::Payload { msg: ct, aad })
            .map_err(|_| {
                AppError::internal("secret decryption failed (wrong TOTP_ENCRYPTION_KEY?)")
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn password_hash_roundtrip_and_dummy() {
        let svc = PasswordService::new(2).expect("service");
        let h = svc
            .hash("correct horse battery staple")
            .await
            .expect("hash");
        assert!(h.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
        assert!(
            svc.verify("correct horse battery staple", Some(&h))
                .await
                .expect("verify")
        );
        assert!(!svc.verify("wrong", Some(&h)).await.expect("verify"));
        assert!(!svc.verify("anything", None).await.expect("verify"));
        assert!(
            !svc.verify(&"x".repeat(MAX_PASSWORD_BYTES + 1), Some(&h))
                .await
                .expect("verify")
        );
    }

    #[test]
    fn tokens_are_unique_and_hashed() {
        let (a, ha) = new_token();
        let (b, _) = new_token();
        assert_ne!(a, b);
        assert_eq!(a.len(), 43);
        assert_eq!(token_hash(&a), ha);
    }

    #[test]
    fn recovery_codes_normalize() {
        let c = new_recovery_code();
        assert_eq!(c.len(), 19);
        assert_eq!(
            recovery_code_hash(&c),
            recovery_code_hash(&c.to_uppercase().replace('-', " "))
        );
    }

    #[test]
    fn secret_box_roundtrip_and_tamper() {
        let b = SecretBox::new(&[7u8; 32]);
        let sealed = b.seal(b"secret", b"user-1").expect("seal");
        assert_eq!(b.open(&sealed, b"user-1").expect("open"), b"secret");
        assert!(b.open(&sealed, b"user-2").is_err());
        let mut bad = sealed.clone();
        if let Some(last) = bad.last_mut() {
            *last ^= 1;
        }
        assert!(b.open(&bad, b"user-1").is_err());
    }

    #[test]
    fn password_rules() {
        assert!(validate_new_password("short").is_err());
        assert!(validate_new_password("aaaaaaaaaaaa").is_err());
        assert!(validate_new_password("a perfectly fine passphrase").is_ok());
        assert!(validate_new_password(&"é".repeat(600)).is_err());
    }
}
