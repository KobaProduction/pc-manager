use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use domain::controls::{Control, Outcome};

pub const RETENTION: Duration = Duration::from_mins(2);

/// Uncertain outcomes must retain their idempotency reservation until reconciliation.
#[must_use]
pub fn can_expire(outcome: Outcome) -> bool {
    matches!(
        outcome,
        Outcome::Confirmed
            | Outcome::Denied
            | Outcome::Invalid
            | Outcome::Unsupported
            | Outcome::Incompatible
    )
}
const MAX_ENTRIES: usize = 1024;
const MAX_PER_CREDENTIAL: usize = 256;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Scope {
    pub credential: String,
    pub namespace: String,
}

pub type Completion = Option<(Instant, Outcome)>;

struct Entry<R> {
    command: Control,
    result: R,
}

pub struct Requests<R>(Mutex<HashMap<RequestKey, Entry<R>>>);

impl<R> Default for Requests<R> {
    fn default() -> Self {
        Self(Mutex::new(HashMap::new()))
    }
}

pub struct Admission<R, C> {
    pub result: R,
    pub complete: Option<C>,
}

impl<R> Requests<R> {
    /// # Errors
    /// Returns unavailable if a panic poisoned the registry.
    pub fn retain_credentials(
        &self,
        mut authorized: impl FnMut(&str) -> bool,
        mut safe_to_discard: impl FnMut(&R) -> bool,
    ) -> Result<(), Outcome> {
        let mut entries = self.0.lock().map_err(|_| Outcome::Unavailable)?;
        // Revocation removes access, not an uncertain idempotency reservation.
        entries.retain(|key, entry| {
            authorized(&key.scope.credential) || !safe_to_discard(&entry.result)
        });
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct RequestKey {
    scope: Scope,
    id: String,
}

impl Scope {
    /// # Errors
    /// Rejects empty IDs or identifiers outside the admission limits.
    pub fn request(self, id: String) -> Result<RequestKey, Outcome> {
        if id.is_empty()
            || id.len() > 128
            || self.namespace.len() > 256
            || self.credential.len() > 256
        {
            return Err(Outcome::Invalid);
        }
        Ok(RequestKey { scope: self, id })
    }
}

impl<R: Clone> Entry<R> {
    fn replay<C>(&self, command: &Control) -> Result<Admission<R, C>, Outcome> {
        if self.command != *command {
            return Err(Outcome::Invalid);
        }
        Ok(Admission {
            result: self.result.clone(),
            complete: None,
        })
    }
}

fn at_capacity<R>(entries: &HashMap<RequestKey, Entry<R>>, credential: &str) -> bool {
    entries.len() >= MAX_ENTRIES
        || entries
            .keys()
            .filter(|key| key.scope.credential == credential)
            .count()
            >= MAX_PER_CREDENTIAL
}

impl<R: Clone> Requests<R> {
    /// # Errors
    /// Rejects conflicting IDs, exhausted quotas and an unavailable request registry.
    pub fn admit<C>(
        &self,
        key: RequestKey,
        command: &Control,
        is_expired: impl Fn(&R) -> bool,
        create: impl FnOnce() -> (C, R),
    ) -> Result<Admission<R, C>, Outcome> {
        let mut entries = self.0.lock().map_err(|_| Outcome::Unavailable)?;
        // Uncertain requests stay reserved so hardware actions cannot be replayed.
        entries.retain(|_, entry| !is_expired(&entry.result));
        if let Some(entry) = entries.get(&key) {
            return entry.replay(command);
        }
        if at_capacity(&entries, &key.scope.credential) {
            return Err(Outcome::Busy);
        }
        Ok(Self::reserve(&mut entries, key, command, create()))
    }

    fn reserve<C>(
        entries: &mut HashMap<RequestKey, Entry<R>>,
        key: RequestKey,
        command: &Control,
        pair: (C, R),
    ) -> Admission<R, C> {
        let (complete, result) = pair;
        let entry = Entry {
            command: command.clone(),
            result: result.clone(),
        };
        entries.insert(key, entry);
        Admission {
            result,
            complete: Some(complete),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> Scope {
        Scope {
            credential: "revoked".into(),
            namespace: "mcp:test".into(),
        }
    }

    fn reserve(requests: &Requests<Outcome>, id: &str, result: Outcome) -> bool {
        requests
            .admit(
                scope().request(id.into()).unwrap(),
                &Control::PreviewOsd,
                |_| false,
                || ((), result),
            )
            .unwrap()
            .complete
            .is_some()
    }

    #[test]
    fn revoking_credentials_keeps_uncertain_reservations() {
        let requests = Requests::default();
        assert!(reserve(&requests, "id", Outcome::Unknown));
        assert!(reserve(&requests, "done", Outcome::Confirmed));
        requests
            .retain_credentials(|_| false, |result| can_expire(*result))
            .unwrap();
        assert!(!reserve(&requests, "id", Outcome::Confirmed));
        assert!(reserve(&requests, "done", Outcome::Confirmed));
    }

    #[test]
    fn a_reused_id_cannot_start_a_different_command() {
        let requests = Requests::default();
        assert!(reserve(&requests, "id", Outcome::Unknown));
        let result = requests.admit(
            scope().request("id".into()).unwrap(),
            &Control::Lock,
            |_| false,
            || -> ((), Outcome) { panic!("duplicate was dispatched") },
        );
        assert!(matches!(result, Err(Outcome::Invalid)));
    }

    #[test]
    fn identifiers_are_bounded_before_admission() {
        assert_eq!(scope().request(String::new()), Err(Outcome::Invalid));
        assert!(scope().request("a".repeat(128)).is_ok());
        assert_eq!(scope().request("a".repeat(129)), Err(Outcome::Invalid));
    }
}
