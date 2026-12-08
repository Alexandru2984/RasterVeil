//! TOTP (RFC 6238, SHA-1, 6 digits, 30 s) via `totp-rs`, with replay
//! protection through the last accepted time step.

use qrcode::QrCode;
use qrcode::render::svg;
use totp_rs::{Algorithm, Builder, Secret, Totp};

use crate::error::{AppError, AppResult};

pub const ISSUER: &str = "RasterVeil";

pub fn build(secret: &[u8], account: &str) -> AppResult<Totp> {
    Builder::new()
        .with_algorithm(Algorithm::SHA1)
        .with_digits(6)
        .with_skew(1)
        .with_step_duration(30)
        .with_secret(Secret::from(secret))
        .with_issuer(Some(ISSUER))
        .with_account_name(account)
        .build()
        .map_err(|e| AppError::internal(format!("totp: {e:?}")))
}

pub struct Enrollment {
    pub secret_base32: String,
    pub uri: String,
    pub qr_svg: String,
}

pub fn enrollment(secret: &[u8], account: &str) -> AppResult<Enrollment> {
    let totp = build(secret, account)?;
    let uri = totp
        .to_url()
        .map_err(|e| AppError::internal(format!("totp url: {e:?}")))?;
    let code = QrCode::new(uri.as_bytes()).map_err(AppError::internal)?;
    let qr_svg = code
        .render::<svg::Color<'_>>()
        .min_dimensions(200, 200)
        .quiet_zone(true)
        .build();
    Ok(Enrollment {
        secret_base32: Secret::from(secret).to_base32(),
        uri,
        qr_svg,
    })
}

/// Checks a code; returns the matched time step if valid and newer than
/// `last_used_step` (each step is accepted at most once).
pub fn verify(totp: &Totp, code: &str, now_unix: u64, last_used_step: i64) -> Option<i64> {
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let step = totp.check(&code, now_unix)?;
    let step = i64::try_from(step).ok()?;
    (step > last_used_step).then_some(step)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_and_rejects_replay() {
        let secret = [42u8; 20];
        let totp = build(&secret, "user@example.com").expect("totp");
        let now = 1_700_000_000u64;
        let code = totp.generate(now).to_string();
        let step = verify(&totp, &code, now, 0).expect("valid");
        assert_eq!(step, i64::try_from(now / 30).expect("fits"));
        assert!(
            verify(&totp, &code, now, step).is_none(),
            "replay must fail"
        );
        assert!(verify(&totp, "000000x", now, 0).is_none());
        // One step of clock skew is tolerated.
        assert!(verify(&totp, &code, now + 30, 0).is_some());
        assert!(verify(&totp, &code, now + 120, 0).is_none());
    }

    #[test]
    fn enrollment_contains_uri_and_svg() {
        let e = enrollment(&[1u8; 20], "a@example.com").expect("enrollment");
        assert!(e.uri.starts_with("otpauth://totp/"));
        assert!(e.uri.contains("issuer=RasterVeil"));
        assert!(e.qr_svg.contains("<svg"));
        assert_eq!(e.secret_base32.len(), 32);
    }
}
