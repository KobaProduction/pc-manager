use super::integration_settings::{self as config, EntropySource};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const SESSION_IDLE: Duration = Duration::from_hours(1);
const MAX_SESSIONS: usize = 64;

#[derive(Default)]
pub struct Sessions(HashMap<String, Session>);

struct Session {
    digest: String,
    last_seen: Instant,
}

impl Sessions {
    pub fn open(
        &mut self,
        digest: &str,
        entropy: &impl EntropySource,
        now: Instant,
    ) -> Option<String> {
        self.0
            .retain(|_, session| now.saturating_duration_since(session.last_seen) < SESSION_IDLE);
        if self.0.len() >= MAX_SESSIONS {
            return None;
        }
        let id = config::credential(entropy).ok()?;
        if self.0.contains_key(&id) {
            return None;
        }
        self.0.insert(
            id.clone(),
            Session {
                digest: digest.to_owned(),
                last_seen: now,
            },
        );
        Some(id)
    }

    pub fn resume(&mut self, digest: &str, id: &str, now: Instant) -> bool {
        let Some(session) = self.0.get_mut(id) else {
            return false;
        };
        if now.saturating_duration_since(session.last_seen) >= SESSION_IDLE
            || !config::equal_digest(&session.digest, digest)
        {
            return false;
        }
        session.last_seen = now;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Source;
    impl EntropySource for Source {
        fn fill(&self, bytes: &mut [u8]) -> std::io::Result<()> {
            bytes.fill(9);
            Ok(())
        }
    }

    #[test]
    fn only_a_matching_credential_extends_idle_time() {
        let mut sessions = Sessions::default();
        let now = Instant::now();
        let digest = "a".repeat(64);
        let id = sessions.open(&digest, &Source, now).unwrap();
        let later = now + Duration::from_mins(50);
        assert!(sessions.resume(&digest, &id, later));
        assert!(!sessions.resume(&"b".repeat(64), &id, later + Duration::from_mins(5)));
        assert!(!sessions.resume(&digest, &id, later + SESSION_IDLE));
    }
}
