use super::{Gateway, gateway::Caller};
use crate::{integration_command::IntegrationMutation, integration_settings::Listener};
use interprocess_communication::integrations::HomeActivity;
use std::sync::Arc;
use std::{
    collections::BTreeMap,
    io,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};

type Counts = BTreeMap<String, usize>;

#[derive(Clone)]
pub(super) struct Homes {
    active: watch::Sender<Counts>,
    sockets: Arc<Semaphore>,
}

impl Default for Homes {
    fn default() -> Self {
        // Leave capacity for pairing and reconnects even when every home is online.
        let capacity = domain::integrations::MAX_HOME_ASSISTANTS + 8;
        Self {
            active: watch::Sender::default(),
            sockets: Arc::new(Semaphore::new(capacity)),
        }
    }
}

pub(super) struct Subscription {
    homes: Homes,
    id: String,
}

impl Homes {
    pub(super) fn acquire(&self) -> Option<OwnedSemaphorePermit> {
        self.sockets.clone().try_acquire_owned().ok()
    }

    pub(super) fn subscribe(&self) -> watch::Receiver<Counts> {
        self.active.subscribe()
    }

    pub(super) fn activity(&self, listener: &Listener) -> BTreeMap<String, HomeActivity> {
        let active = self.active.borrow();
        listener
            .tokens
            .iter()
            .map(|token| {
                let id = &token.connection.id;
                let status = HomeActivity {
                    connected: listener.enabled && active.contains_key(id),
                    last_connected: token.last_connected,
                };
                (id.clone(), status)
            })
            .collect()
    }

    fn track(&self, id: String) -> Subscription {
        self.active
            .send_modify(|active| *active.entry(id.clone()).or_default() += 1);
        Subscription {
            homes: self.clone(),
            id,
        }
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.homes.active.send_modify(|active| {
            if let Some(count) = active.get_mut(&self.id) {
                *count -= 1;
                if *count == 0 {
                    active.remove(&self.id);
                }
            }
        });
    }
}

impl Gateway {
    fn home_id(&self, caller: &Caller) -> io::Result<String> {
        let Caller::HomeAssistant { digest, .. } = caller else {
            return Err(io::Error::other("expected a paired home"));
        };
        let id = self
            .settings
            .borrow()
            .home_assistant
            .authenticated(digest)
            .ok_or_else(|| io::Error::other("home disconnected"))?
            .connection
            .id
            .clone();
        Ok(id)
    }

    pub(super) async fn home_subscription(
        &self,
        caller: &Caller,
        source: String,
    ) -> io::Result<Subscription> {
        let id = self.home_id(caller)?;
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let subscription = self.homes.track(id.clone());
        let _ = self
            .change(IntegrationMutation::HomeAssistantConnected { id, at, source })
            .await;
        Ok(subscription)
    }
}
