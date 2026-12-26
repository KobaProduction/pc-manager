use domain::integrations::Change;
use tokio::sync::oneshot;

pub enum IntegrationMutation {
    Change(Change),
    HomeAssistantConnected {
        id: String,
        at: u64,
        source: String,
    },
    HomeAssistantToken {
        digest: String,
        gate: interprocess_communication::integrations::PairingGate,
        ticket: u64,
    },
}

pub struct IntegrationUpdate {
    pub mutation: IntegrationMutation,
    pub completed: oneshot::Sender<Result<Option<String>, &'static str>>,
}

use crate::integration_settings::Settings;
use std::{future, sync::Arc};
use tokio::sync::{mpsc, watch};

pub struct IntegrationChannel {
    receiver: mpsc::Receiver<IntegrationUpdate>,
    publisher: watch::Sender<Arc<Settings>>,
}

pub struct IntegrationClient {
    pub settings: watch::Receiver<Arc<Settings>>,
    pub sender: mpsc::Sender<IntegrationUpdate>,
}

impl IntegrationChannel {
    pub fn new(initial: Settings) -> (Self, IntegrationClient) {
        let (publisher, settings) = watch::channel(Arc::new(initial));
        let (sender, receiver) = mpsc::channel(8);
        (
            Self {
                receiver,
                publisher,
            },
            IntegrationClient { settings, sender },
        )
    }

    pub fn publish(&self, settings: Settings) {
        self.publisher.send_replace(Arc::new(settings));
    }
}

pub async fn await_update(channel: Option<&mut IntegrationChannel>) -> Option<IntegrationUpdate> {
    match channel {
        Some(channel) => channel.receiver.recv().await,
        None => future::pending().await,
    }
}
