use std::time::{Duration, Instant};

const COALESCE: Duration = Duration::from_millis(250);
const SAVE_RETRY: Duration = Duration::from_secs(10);

pub struct SavePolicy {
    durable_revision: u64,
    next_attempt: Option<Instant>,
}

impl SavePolicy {
    #[must_use]
    pub fn new(revision: u64) -> Self {
        Self {
            durable_revision: revision,
            next_attempt: None,
        }
    }

    #[must_use]
    pub fn due(&self, saving: bool) -> Option<Instant> {
        if saving { None } else { self.next_attempt }
    }

    pub fn changed(&mut self, now: Instant) {
        self.next_attempt.get_or_insert(now + COALESCE);
    }

    pub fn started(&mut self) {
        self.next_attempt = None;
    }

    pub fn completed(&mut self, revision: u64, succeeded: bool, now: Instant) {
        if succeeded {
            self.durable_revision = revision;
        } else {
            self.next_attempt = Some(now + SAVE_RETRY);
        }
    }

    #[must_use]
    pub fn durable_revision(&self) -> u64 {
        self.durable_revision
    }

    #[must_use]
    pub fn needs_flush(&self, current_revision: u64) -> bool {
        current_revision != self.durable_revision
    }
}
