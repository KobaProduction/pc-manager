use super::integration_settings::{EntropySource, credential, equal_digest, token_digest};
use std::time::{Duration, Instant};

pub trait PairingRepository {
    fn home_assistant_enabled(&self) -> bool;
    fn persist_digest(
        &mut self,
        digest: String,
    ) -> impl std::future::Future<Output = Result<(), &'static str>> + Send;
}

pub struct CommitPairing;

impl CommitPairing {
    /// # Errors
    /// Rejects closed pairing and propagates failures to save the credential.
    pub async fn execute(
        repository: &mut impl PairingRepository,
        digest: String,
        allowed: bool,
    ) -> Result<(), &'static str> {
        if !allowed || !repository.home_assistant_enabled() {
            return Err("pairing-closed");
        }
        repository.persist_digest(digest).await
    }
}

#[derive(Default)]
pub struct PairingWindow {
    fingerprint: Option<String>,
    pending: Option<PendingCode>,
}

struct PendingCode {
    digest: String,
    expires: Instant,
    ticket: u64,
}

impl PairingWindow {
    pub fn set_fingerprint(&mut self, fingerprint: Option<String>) {
        if self.fingerprint != fingerprint {
            self.pending = None;
            self.fingerprint = fingerprint;
        }
    }

    /// # Errors
    /// Requires an active TLS identity and a working OS entropy source.
    pub fn issue(
        &mut self,
        ticket: u64,
        entropy: &impl EntropySource,
        now: Instant,
    ) -> Result<(String, String), &'static str> {
        let fingerprint = self.fingerprint.clone().ok_or("tls-unavailable")?;
        let secret = credential(entropy).map_err(|_| "random-source-unavailable")?;
        let digest = token_digest(&secret).ok_or("random-source-unavailable")?;
        self.pending = Some(PendingCode {
            digest,
            ticket,
            expires: now + Duration::from_mins(5),
        });
        Ok((secret, fingerprint))
    }

    #[must_use]
    pub fn consume(&mut self, ticket: u64, secret: &str, now: Instant) -> bool {
        let Some(digest) = token_digest(secret) else {
            return false;
        };
        let granted = self.pending.as_ref().is_some_and(|code| {
            code.ticket == ticket && code.expires > now && equal_digest(&code.digest, &digest)
        });
        if granted {
            self.pending = None;
        }
        granted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fixture;

    impl EntropySource for Fixture {
        fn fill(&self, bytes: &mut [u8]) -> std::io::Result<()> {
            bytes.fill(1);
            Ok(())
        }
    }

    #[test]
    fn certificates_gate_and_expiry_bound_the_single_use_code() {
        let mut window = PairingWindow::default();
        let now = Instant::now();
        assert!(window.issue(1, &Fixture, now).is_err());
        window.set_fingerprint(Some("first".into()));
        let (secret, _) = window.issue(1, &Fixture, now).unwrap();
        assert!(!window.consume(2, &secret, now));
        assert!(!window.consume(1, &secret, now + Duration::from_mins(5)));
        window.set_fingerprint(Some("second".into()));
        assert!(!window.consume(1, &secret, now));
        let (current, _) = window.issue(2, &Fixture, now).unwrap();
        window.set_fingerprint(Some("second".into()));
        assert!(window.consume(2, &current, now));
        assert!(!window.consume(2, &current, now));
    }
}
