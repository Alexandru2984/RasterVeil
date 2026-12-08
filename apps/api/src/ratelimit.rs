//! In-process rate limiting (single API instance; no external store needed).
//! Limits are keyed by client IP and, for credential endpoints, by account.

use governor::clock::{Clock, DefaultClock};
use governor::state::keyed::DefaultKeyedStateStore;
use governor::{Quota, RateLimiter};
use std::num::NonZeroU32;
use std::sync::Arc;

use crate::error::{AppError, AppResult};

type Keyed = RateLimiter<String, DefaultKeyedStateStore<String>, DefaultClock>;

#[derive(Clone, Copy, Debug)]
pub enum Bucket {
    /// Password logins per IP.
    LoginIp,
    /// Password logins per account (slows targeted guessing from many IPs).
    LoginAccount,
    /// TOTP / recovery code attempts per pending session or account.
    SecondFactor,
    Register,
    /// Password reset and verification emails per IP.
    EmailIp,
    /// Emails per destination address.
    EmailAccount,
    /// Re-authentication with the password for sensitive changes.
    Sensitive,
    Upload,
    /// Everything else under /api.
    General,
}

#[derive(Clone)]
pub struct Limits {
    inner: Arc<Vec<(Bucket, Keyed)>>,
}

fn quota(per_hour: u32, burst: u32) -> Quota {
    let per = NonZeroU32::new(per_hour.max(1)).unwrap_or(NonZeroU32::MIN);
    let burst = NonZeroU32::new(burst.max(1)).unwrap_or(NonZeroU32::MIN);
    Quota::per_hour(per).allow_burst(burst)
}

impl Default for Limits {
    fn default() -> Self {
        let mk = |b, q| (b, RateLimiter::keyed(q));
        Self {
            inner: Arc::new(vec![
                mk(Bucket::LoginIp, quota(60, 10)),
                mk(Bucket::LoginAccount, quota(20, 5)),
                mk(Bucket::SecondFactor, quota(30, 5)),
                mk(Bucket::Register, quota(10, 3)),
                mk(Bucket::EmailIp, quota(10, 3)),
                mk(Bucket::EmailAccount, quota(4, 2)),
                mk(Bucket::Sensitive, quota(30, 5)),
                mk(Bucket::Upload, quota(120, 20)),
                mk(Bucket::General, quota(3600, 120)),
            ]),
        }
    }
}

impl Limits {
    fn limiter(&self, bucket: Bucket) -> Option<&Keyed> {
        self.inner
            .iter()
            .find(|(b, _)| std::mem::discriminant(b) == std::mem::discriminant(&bucket))
            .map(|(_, l)| l)
    }

    pub fn check(&self, bucket: Bucket, key: &str) -> AppResult<()> {
        let Some(l) = self.limiter(bucket) else {
            return Ok(());
        };
        match l.check_key(&key.to_owned()) {
            Ok(()) => Ok(()),
            Err(not_until) => {
                let wait = not_until.wait_time_from(DefaultClock::default().now());
                Err(AppError::rate_limited(wait.as_secs().saturating_add(1)))
            }
        }
    }

    /// Drops idle keys to bound memory.
    pub fn sweep(&self) {
        for (_, l) in self.inner.iter() {
            l.retain_recent();
            l.shrink_to_fit();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_trip_and_are_per_key() {
        let l = Limits::default();
        for _ in 0..3 {
            l.check(Bucket::Register, "1.2.3.4").expect("within burst");
        }
        let err = l.check(Bucket::Register, "1.2.3.4").expect_err("limited");
        assert_eq!(err.code, "rate_limited");
        assert!(err.retry_after.unwrap_or(0) >= 1);
        l.check(Bucket::Register, "5.6.7.8")
            .expect("other key unaffected");
    }
}
